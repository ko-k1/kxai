//! Requests that carry an idempotency key run once (I-059 S4a): a repeat
//! waits for the first one and gets its answer, also after a restart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use koteli_infrastructure::idempotency_store::{
    IDEMPOTENCY_ENTRIES, IDEMPOTENCY_HOURS, IdempotencyStore, IdempotentAnswer,
};
use tokio::sync::watch;
use tracing::warn;

type Key = (String, String, String);

enum Slot {
    /// The first request runs; its ticket says when it is done.
    Running(watch::Receiver<bool>),
    Answered(serde_json::Value, DateTime<Utc>),
}

/// The keyed requests this daemon ran or runs.
#[derive(Clone, Default)]
pub struct Idempotency {
    slots: Arc<Mutex<HashMap<Key, Slot>>>,
    store: Option<IdempotencyStore>,
}

/// What a keyed request does.
pub enum Begin {
    /// A request with its key was already answered with this result.
    Answered(serde_json::Value),
    /// Run it, and give the ticket its answer.
    Run(Ticket),
}

/// The right to run a keyed request; dropped without an answer, it lets a
/// repeat run.
pub struct Ticket {
    key: Option<Key>,
    slots: Arc<Mutex<HashMap<Key, Slot>>>,
    store: Option<IdempotencyStore>,
    done: watch::Sender<bool>,
}

impl Idempotency {
    /// Keyed answers kept in `store`, loaded from it.
    pub fn with_store(store: IdempotencyStore) -> Self {
        let answers = store.load_and_compact(Utc::now()).unwrap_or_else(|error| {
            // WHY started empty: a repeat then runs again, as it would
            // without a key; the daemon must still start.
            warn!(%error, "idempotency answers could not be read; repeats will run again");
            Vec::new()
        });
        let slots = answers
            .into_iter()
            .map(|answer| {
                (
                    (answer.scope, answer.method, answer.key),
                    Slot::Answered(answer.result, answer.answered_at),
                )
            })
            .collect();
        Self {
            slots: Arc::new(Mutex::new(slots)),
            store: Some(store),
        }
    }

    /// Begin the request `method` with `key` from `scope`.
    pub async fn begin(&self, scope: &str, method: &str, key: &str) -> Begin {
        let id: Key = (scope.to_owned(), method.to_owned(), key.to_owned());
        loop {
            let mut running = {
                let mut slots = self
                    .slots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match slots.get(&id) {
                    Some(Slot::Answered(result, at))
                        if *at > Utc::now() - Duration::hours(IDEMPOTENCY_HOURS) =>
                    {
                        return Begin::Answered(result.clone());
                    }
                    Some(Slot::Running(running)) => running.clone(),
                    _ => {
                        let (done, running) = watch::channel(false);
                        slots.insert(id.clone(), Slot::Running(running));
                        return Begin::Run(Ticket {
                            key: Some(id),
                            slots: self.slots.clone(),
                            store: self.store.clone(),
                            done,
                        });
                    }
                }
            };
            // WHY looped: the first request may fail, and then this one
            // runs, or another repeat claimed it first.
            if running.wait_for(|done| *done).await.is_err() {
                continue;
            }
        }
    }
}

impl Ticket {
    /// The request ran: keep `result` for repeats, or `None` when it failed
    /// (a repeat then runs again).
    pub fn finish(mut self, result: Option<serde_json::Value>) {
        let Some(key) = self.key.take() else { return };
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match result {
            Some(result) => {
                let now = Utc::now();
                if let Some(store) = &self.store {
                    let answer = IdempotentAnswer {
                        scope: key.0.clone(),
                        method: key.1.clone(),
                        key: key.2.clone(),
                        answered_at: now,
                        result: result.clone(),
                    };
                    // WHY kept in memory anyway: a repeat before a restart
                    // still runs once; only one after it would run again.
                    if let Err(error) = store.append(&answer) {
                        warn!(%error, "an idempotency answer was not saved; a repeat after a restart will run again");
                    }
                }
                slots.insert(key, Slot::Answered(result, now));
                bound(&mut slots);
            }
            None => {
                slots.remove(&key);
            }
        }
        drop(slots);
        self.done.send_replace(true);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // WHY: a request cancelled before it answered must not leave its
        // repeats waiting forever.
        if let Some(key) = self.key.take() {
            self.slots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&key);
            self.done.send_replace(true);
        }
    }
}

/// Drop the oldest answers beyond [`IDEMPOTENCY_ENTRIES`].
fn bound(slots: &mut HashMap<Key, Slot>) {
    let mut answered: Vec<(DateTime<Utc>, Key)> = slots
        .iter()
        .filter_map(|(key, slot)| match slot {
            Slot::Answered(_, at) => Some((*at, key.clone())),
            Slot::Running(_) => None,
        })
        .collect();
    let excess = answered.len().saturating_sub(IDEMPOTENCY_ENTRIES);
    answered.sort();
    for (_, key) in answered.into_iter().take(excess) {
        slots.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    async fn run_once(
        idempotency: &Idempotency,
        runs: &AtomicUsize,
        key: &str,
        fail: bool,
    ) -> Option<serde_json::Value> {
        match idempotency.begin("peer-a", "peer.run_task", key).await {
            Begin::Answered(result) => Some(result),
            Begin::Run(ticket) => {
                let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let result = (!fail).then(|| serde_json::json!({ "run": run }));
                ticket.finish(result.clone());
                result
            }
        }
    }

    #[tokio::test]
    async fn concurrent_repeats_run_once_and_get_the_first_answer() {
        let idempotency = Idempotency::default();
        let runs = AtomicUsize::new(0);
        let (first, second) = tokio::join!(
            run_once(&idempotency, &runs, "k1", false),
            run_once(&idempotency, &runs, "k1", false)
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(first, second);
        assert_eq!(
            run_once(&idempotency, &runs, "k2", false).await,
            Some(serde_json::json!({ "run": 2 }))
        );
        match idempotency.begin("peer-b", "peer.run_task", "k1").await {
            Begin::Run(_) => {}
            Begin::Answered(_) => panic!("another scope's key must not be answered"),
        }
    }

    #[tokio::test]
    async fn a_failed_or_dropped_request_lets_a_repeat_run() {
        let idempotency = Idempotency::default();
        let runs = AtomicUsize::new(0);
        assert_eq!(run_once(&idempotency, &runs, "k", true).await, None);
        assert_eq!(
            run_once(&idempotency, &runs, "k", false).await,
            Some(serde_json::json!({ "run": 2 }))
        );
        let Begin::Run(ticket) = idempotency.begin("peer-a", "chat.agent.start", "k").await else {
            panic!()
        };
        drop(ticket);
        assert!(matches!(
            idempotency.begin("peer-a", "chat.agent.start", "k").await,
            Begin::Run(_)
        ));
    }

    #[tokio::test]
    async fn an_answer_is_kept_across_a_restart() {
        let directory = tempfile::TempDir::new().unwrap();
        let runs = AtomicUsize::new(0);
        let before = Idempotency::with_store(IdempotencyStore::in_dir(directory.path()));
        let first = run_once(&before, &runs, "k", false).await;
        drop(before);

        let after = Idempotency::with_store(IdempotencyStore::in_dir(directory.path()));

        assert_eq!(run_once(&after, &runs, "k", false).await, first);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }
}
