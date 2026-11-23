//! What a prompt does while no client can answer it (ADR-0015 Decision 4).
//!
//! WHY one place: a turn's tool confirmations are parked by the turn loop,
//! while the merge gate and a worker's question are asked by the coding-task
//! approvals. Both read each running conversation's mode from here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use koteli_protocol::UnattendedMode;
use serde::Deserialize;
use tokio::sync::watch;
use tokio::time::Instant;

/// `[conversations] automate_merge`: what the merge gate does in `automate`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutomateMerge {
    /// Refuse the merge; the change waits for a human (the default).
    #[default]
    Refuse,
    /// Merge a change that passed its checks.
    Merge,
}

/// The default `[conversations] unattended_wait`, in seconds: 24 hours.
pub const DEFAULT_UNATTENDED_WAIT_SECS: u64 = 24 * 60 * 60;

/// What a worker's question is answered in `automate` mode.
pub const AUTOMATED_QUESTION_REPLY: &str =
    "no human is available; continue with your best judgment and say what you assumed";

/// Who the merge gate names as approver when automation merges.
pub const AUTOMATION_APPROVER: &str = "unattended automation";

/// The resolved `[conversations]` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversationSettings {
    /// The mode of a conversation that never chose one.
    pub unattended: UnattendedMode,
    /// How long a prompt waits while no client is attached, in `wait` mode.
    pub unattended_wait: Duration,
    pub automate_merge: AutomateMerge,
}

impl Default for ConversationSettings {
    fn default() -> Self {
        Self {
            unattended: UnattendedMode::Wait,
            unattended_wait: Duration::from_secs(DEFAULT_UNATTENDED_WAIT_SECS),
            automate_merge: AutomateMerge::Refuse,
        }
    }
}

/// The settings, and the mode of each conversation whose turn is running.
#[derive(Clone, Default)]
pub struct Unattended {
    settings: ConversationSettings,
    running: Arc<Mutex<HashMap<String, UnattendedMode>>>,
}

impl Unattended {
    pub fn new(settings: ConversationSettings) -> Self {
        Self {
            settings,
            running: Arc::default(),
        }
    }

    pub fn settings(&self) -> ConversationSettings {
        self.settings
    }

    /// The mode a turn runs in: the conversation's own, else the default.
    pub fn effective(&self, chosen: Option<UnattendedMode>) -> UnattendedMode {
        chosen.unwrap_or(self.settings.unattended)
    }

    /// Hold `mode` for `conversation` until the returned guard drops.
    pub fn register(&self, conversation: &str, mode: UnattendedMode) -> RunningMode {
        self.lock().insert(conversation.to_owned(), mode);
        RunningMode {
            unattended: self.clone(),
            conversation: conversation.to_owned(),
        }
    }

    /// Whether `conversation`'s running turn answers its prompts by policy.
    pub fn automates(&self, conversation: &str) -> bool {
        self.lock().get(conversation) == Some(&UnattendedMode::Automate)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, UnattendedMode>> {
        // WHY recover: the map holds plain values, consistent after any
        // panic, and a poisoned lock must not deny every later prompt.
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Forgets a turn's mode when the turn ends.
pub struct RunningMode {
    unattended: Unattended,
    conversation: String,
}

impl Drop for RunningMode {
    fn drop(&mut self) {
        self.unattended.lock().remove(&self.conversation);
    }
}

/// How long a parked prompt waits, by whether a client is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PromptTimings {
    /// From the moment a client is attached (ADR-0005's 300 s).
    pub(super) attached: Duration,
    /// From the moment the prompt was parked, while no client is attached.
    pub(super) unattended: Duration,
}

/// When a prompt parked at `parked` expires.
///
/// WHY from the attachment, not the prompt: a client that attaches after an
/// hour sees the prompt from replay and gets its whole answer time then.
fn prompt_deadline(
    parked: Instant,
    attached_since: Option<Instant>,
    timings: PromptTimings,
) -> Instant {
    match attached_since {
        Some(since) => since + timings.attached,
        None => parked + timings.unattended,
    }
}

/// Wait until a prompt parked now expires, following `attached`, the number
/// of clients attached to the turn.
pub(super) async fn prompt_expiry(mut attached: watch::Receiver<usize>, timings: PromptTimings) {
    let parked = Instant::now();
    let mut attached_since = (*attached.borrow_and_update() > 0).then_some(parked);
    loop {
        let deadline = prompt_deadline(parked, attached_since, timings);
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return,
            changed = attached.changed() => {
                if changed.is_err() {
                    // The session is gone; the deadline still bounds the wait.
                    tokio::time::sleep_until(deadline).await;
                    return;
                }
                let now_attached = *attached.borrow_and_update() > 0;
                attached_since = match (attached_since, now_attached) {
                    (Some(since), true) => Some(since),
                    (None, true) => Some(Instant::now()),
                    (_, false) => None,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMINGS: PromptTimings = PromptTimings {
        attached: Duration::from_secs(300),
        unattended: Duration::from_secs(3_600),
    };

    /// Whether the expiry has fired after `elapsed` of paused time.
    async fn fired_after(expiry: &mut tokio::task::JoinHandle<()>, elapsed: Duration) -> bool {
        tokio::time::sleep(elapsed).await;
        tokio::task::yield_now().await;
        expiry.is_finished()
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_client_a_prompt_waits_the_unattended_wait() {
        let (_attached, watch) = watch::channel(0);
        let mut expiry = tokio::spawn(prompt_expiry(watch, TIMINGS));

        assert!(
            !fired_after(&mut expiry, Duration::from_secs(301)).await,
            "past 300 s"
        );
        assert!(fired_after(&mut expiry, Duration::from_secs(3_300)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn an_attached_client_has_300_s_from_when_it_attached() {
        let (attached, watch) = watch::channel(0);
        let mut expiry = tokio::spawn(prompt_expiry(watch, TIMINGS));

        assert!(!fired_after(&mut expiry, Duration::from_secs(1_000)).await);
        attached.send_replace(1);
        assert!(!fired_after(&mut expiry, Duration::from_secs(299)).await);
        assert!(fired_after(&mut expiry, Duration::from_secs(2)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_already_attached_keeps_the_300_s_timeout() {
        let (_attached, watch) = watch::channel(1);
        let mut expiry = tokio::spawn(prompt_expiry(watch, TIMINGS));

        assert!(fired_after(&mut expiry, Duration::from_secs(301)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_leaves_returns_the_prompt_to_the_unattended_wait() {
        let (attached, watch) = watch::channel(1);
        let mut expiry = tokio::spawn(prompt_expiry(watch, TIMINGS));

        assert!(!fired_after(&mut expiry, Duration::from_secs(100)).await);
        attached.send_replace(0);
        assert!(
            !fired_after(&mut expiry, Duration::from_secs(400)).await,
            "no 300 s"
        );
        assert!(fired_after(&mut expiry, Duration::from_secs(3_200)).await);
    }

    #[test]
    fn a_conversation_runs_in_its_own_mode_else_the_default() {
        let unattended = Unattended::new(ConversationSettings {
            unattended: UnattendedMode::Automate,
            ..ConversationSettings::default()
        });
        assert_eq!(unattended.effective(None), UnattendedMode::Automate);
        assert_eq!(
            unattended.effective(Some(UnattendedMode::Wait)),
            UnattendedMode::Wait
        );

        let guard = unattended.register("c1", UnattendedMode::Automate);
        assert!(unattended.automates("c1"));
        assert!(!unattended.automates("c2"));
        drop(guard);
        assert!(!unattended.automates("c1"), "forgotten when the turn ends");
    }
}
