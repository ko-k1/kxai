use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use koteli_shared::id::AgentId;
use koteli_shared::message::Message;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::usage::UsageTally;

const MAILBOX_CAPACITY: usize = 64;

pub struct Mailbox {
    pub agent_id: AgentId,
    tx: mpsc::Sender<Message>,
    rx: Option<mpsc::Receiver<Message>>,
    wait_clock: WaitClock,
    usage: UsageTally,
    questions: crate::human_question::QuestionTally,
    /// Set by the runtime when it dispatches a task's attempt.
    assumptions: Option<crate::assumption::AssumptionTally>,
}

impl Mailbox {
    pub fn new(agent_id: AgentId) -> Self {
        let (tx, rx) = mpsc::channel(MAILBOX_CAPACITY);
        Self {
            agent_id,
            tx,
            rx: Some(rx),
            wait_clock: WaitClock::default(),
            usage: UsageTally::default(),
            questions: crate::human_question::QuestionTally::default(),
            assumptions: None,
        }
    }

    /// The clock an agent stops while it waits for a human.
    pub fn wait_clock(&self) -> WaitClock {
        self.wait_clock.clone()
    }

    /// The sum the agent adds its model calls to, which the runtime records
    /// as the attempt's usage.
    pub fn usage(&self) -> UsageTally {
        self.usage.clone()
    }

    /// The questions the agent asked its delegating human, which the
    /// runtime records with the attempt.
    pub fn questions(&self) -> crate::human_question::QuestionTally {
        self.questions.clone()
    }

    /// The assumptions the agent states (I-077), which the runtime records
    /// with the attempt; `None` outside a dispatched task's attempt.
    pub fn assumptions(&self) -> Option<crate::assumption::AssumptionTally> {
        self.assumptions.clone()
    }

    /// Give the agent the tally its attempt's assumptions go to.
    pub fn set_assumptions(&mut self, tally: crate::assumption::AssumptionTally) {
        self.assumptions = Some(tally);
    }

    pub fn sender(&self) -> mpsc::Sender<Message> {
        self.tx.clone()
    }

    pub fn receiver(&mut self) -> Option<mpsc::Receiver<Message>> {
        self.rx.take()
    }

    pub async fn send(&self, msg: Message) -> Result<(), mpsc::error::SendError<Message>> {
        self.tx.send(msg).await
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct WaitState {
    /// Finished waits, summed.
    total: Duration,
    /// When the wait in progress began.
    since: Option<Instant>,
}

/// Time a task spends waiting on something that is not its work: a human
/// steering its agent or answering the completion gate, or a validation
/// slot another task holds. It does not count against the task's deadline:
/// a steered worker may wait as long as its own bound allows without the
/// runtime timing it out.
#[derive(Debug, Clone)]
pub struct WaitClock {
    state: Arc<watch::Sender<WaitState>>,
}

/// The old name, from when only human waits were marked.
#[deprecated(note = "renamed to WaitClock; removed in a later release")]
pub type HumanWaitClock = WaitClock;

/// The old name of [`WaitGuard`].
#[deprecated(note = "renamed to WaitGuard; removed in a later release")]
pub type HumanWait = WaitGuard;

impl Default for WaitClock {
    fn default() -> Self {
        Self {
            state: Arc::new(watch::Sender::new(WaitState::default())),
        }
    }
}

/// A wait in progress; dropping it ends the wait.
#[must_use = "the wait ends when this guard drops"]
pub struct WaitGuard {
    clock: WaitClock,
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        self.clock.end();
    }
}

impl WaitClock {
    /// Starts a wait; a wait already in progress keeps its start.
    pub fn begin(&self) {
        self.state.send_if_modified(|state| {
            if state.since.is_some() {
                return false;
            }
            state.since = Some(Instant::now());
            true
        });
    }

    /// Ends the wait in progress, if any.
    pub fn end(&self) {
        self.state
            .send_if_modified(|state| match state.since.take() {
                Some(since) => {
                    state.total += since.elapsed();
                    true
                }
                None => false,
            });
    }

    pub fn is_waiting(&self) -> bool {
        self.state.borrow().since.is_some()
    }

    /// Starts a wait that ends when the returned guard drops, so a waiting
    /// future that is cancelled still ends its wait.
    pub fn waiting(&self) -> WaitGuard {
        self.begin();
        WaitGuard {
            clock: self.clone(),
        }
    }

    /// Every wait so far, including the one in progress.
    pub fn waited(&self) -> Duration {
        let state = *self.state.borrow();
        state.total + state.since.map(|since| since.elapsed()).unwrap_or_default()
    }

    /// Runs `future` until `deadline` plus the time spent waiting for a
    /// human; while a wait is in progress the deadline never passes.
    /// Returns `None` when the deadline passed first.
    pub async fn run_until<F: Future>(&self, deadline: Instant, future: F) -> Option<F::Output> {
        tokio::pin!(future);
        let mut changes = self.state.subscribe();
        loop {
            let waiting = self.is_waiting();
            let effective = deadline + self.waited();
            tokio::select! {
                output = &mut future => return Some(output),
                // The sender lives in `self`, so this only fires on a change.
                Ok(()) = changes.changed() => {}
                () = tokio::time::sleep_until(effective), if !waiting => {
                    if !self.is_waiting() && Instant::now() >= deadline + self.waited() {
                        return None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEADLINE: Duration = Duration::from_millis(80);

    #[tokio::test]
    async fn a_future_past_its_deadline_times_out() {
        let clock = WaitClock::default();
        let outcome = clock
            .run_until(Instant::now() + DEADLINE, tokio::time::sleep(DEADLINE * 4))
            .await;
        assert!(outcome.is_none());
    }

    #[tokio::test]
    async fn waiting_for_a_human_does_not_use_up_the_deadline() {
        let clock = WaitClock::default();
        let waiter = clock.clone();
        let work = async move {
            waiter.begin();
            // Waits three deadlines for a human, then works briefly.
            tokio::time::sleep(DEADLINE * 3).await;
            waiter.end();
            tokio::time::sleep(DEADLINE / 4).await;
            "done"
        };
        let outcome = clock.run_until(Instant::now() + DEADLINE, work).await;
        assert_eq!(outcome, Some("done"));
        assert!(clock.waited() >= DEADLINE * 3);
        assert!(!clock.is_waiting());
    }

    #[tokio::test]
    async fn work_after_a_wait_still_has_only_the_rest_of_the_deadline() {
        let clock = WaitClock::default();
        let waiter = clock.clone();
        let work = async move {
            waiter.begin();
            tokio::time::sleep(DEADLINE).await;
            waiter.end();
            tokio::time::sleep(DEADLINE * 4).await;
        };
        let outcome = clock.run_until(Instant::now() + DEADLINE, work).await;
        assert!(outcome.is_none());
    }

    #[test]
    fn begin_and_end_are_idempotent() {
        let clock = WaitClock::default();
        clock.end();
        assert_eq!(clock.waited(), Duration::ZERO);
        clock.begin();
        clock.begin();
        assert!(clock.is_waiting());
        clock.end();
        clock.end();
        assert!(!clock.is_waiting());
    }
}
