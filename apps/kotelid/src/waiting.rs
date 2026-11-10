//! The TCP connections waiting to authenticate, bounded.
//!
//! WHY: every client starts unauthenticated, and an idle peer may hold its
//! socket until the authentication deadline. Unbounded, a local flood of such
//! peers exhausted the daemon's file descriptors (measured in the security
//! model's throttling design). At the bound the *oldest* waiting connection
//! is closed, not the new one: a real client authenticates within
//! milliseconds of connecting, so it is never the oldest for long, while an
//! idle flood socket is.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use tracing::warn;

/// How many connections may wait to authenticate at once.
pub const DEFAULT_WAITING_CONNECTIONS: usize = 64;

/// The least time between two eviction warnings in the log.
const WARNING_INTERVAL: Duration = Duration::from_secs(60);

/// The connections that have not authenticated yet, oldest first.
pub struct WaitingConnections {
    capacity: usize,
    state: Mutex<State>,
    evicted: AtomicU64,
}

#[derive(Default)]
struct State {
    next: u64,
    /// Admission order to the sender that tells the slot it was evicted.
    slots: BTreeMap<u64, oneshot::Sender<()>>,
    last_warning: Option<Instant>,
}

impl WaitingConnections {
    /// A set of at most `capacity` waiting connections (at least one).
    pub fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            capacity: capacity.max(1),
            state: Mutex::default(),
            evicted: AtomicU64::new(0),
        })
    }

    /// A slot for a new connection, evicting the oldest waiting one when the
    /// set is full.
    pub fn admit(self: &Arc<Self>) -> WaitingSlot {
        let mut state = self.lock();
        if state.slots.len() >= self.capacity
            && let Some((_, oldest)) = state.slots.pop_first()
        {
            // A slot whose connection already ended has dropped its
            // receiver; it still counts as evicted from the set.
            let _ = oldest.send(());
            let evicted = self.evicted.fetch_add(1, Ordering::Relaxed) + 1;
            let now = Instant::now();
            if state
                .last_warning
                .is_none_or(|last| now.duration_since(last) >= WARNING_INTERVAL)
            {
                state.last_warning = Some(now);
                warn!(
                    capacity = self.capacity,
                    evicted_total = evicted,
                    "too many connections waiting to authenticate; closing the oldest"
                );
            }
        }
        let id = state.next;
        state.next += 1;
        let (sender, receiver) = oneshot::channel();
        state.slots.insert(id, sender);
        WaitingSlot {
            set: self.clone(),
            id,
            evicted: Some(receiver),
        }
    }

    /// Connections waiting to authenticate now.
    pub fn waiting(&self) -> usize {
        self.lock().slots.len()
    }

    /// Waiting connections closed to make room, since the daemon started.
    pub fn evicted(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // WHY recover: the state is plain values, and a panic elsewhere
        // must not stop every later connection.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One connection's place in [`WaitingConnections`]; dropping it leaves.
pub struct WaitingSlot {
    set: Arc<WaitingConnections>,
    id: u64,
    evicted: Option<oneshot::Receiver<()>>,
}

impl WaitingSlot {
    /// Resolves when a newer connection evicted this one; never resolves
    /// after [`Self::release`].
    pub async fn evicted(&mut self) {
        if let Some(receiver) = &mut self.evicted
            && receiver.await.is_ok()
        {
            self.evicted = None;
            return;
        }
        self.evicted = None;
        std::future::pending::<()>().await;
    }

    /// Leave the set: the connection authenticated and can no longer be
    /// evicted.
    pub fn release(&mut self) {
        self.set.lock().slots.remove(&self.id);
        self.evicted = None;
    }
}

impl Drop for WaitingSlot {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::task::Poll;

    use super::*;

    /// Whether `slot` was evicted, without waiting.
    async fn was_evicted(slot: &mut WaitingSlot) -> bool {
        let evicted = slot.evicted();
        tokio::pin!(evicted);
        poll_fn(|cx| Poll::Ready(evicted.as_mut().poll(cx).is_ready())).await
    }

    #[tokio::test]
    async fn past_the_capacity_the_oldest_waiting_slot_is_evicted() {
        let set = WaitingConnections::new(2);
        let mut first = set.admit();
        let mut second = set.admit();

        let mut third = set.admit();

        assert!(was_evicted(&mut first).await, "the oldest goes");
        assert!(!was_evicted(&mut second).await);
        assert!(!was_evicted(&mut third).await, "the newest stays");
        assert_eq!((set.waiting(), set.evicted()), (2, 1));
    }

    #[tokio::test]
    async fn a_released_slot_leaves_and_is_never_evicted() {
        let set = WaitingConnections::new(1);
        let mut authenticated = set.admit();
        authenticated.release();

        let mut next = set.admit();
        let _newer = set.admit();

        assert!(
            !was_evicted(&mut authenticated).await,
            "released before the flood"
        );
        assert!(was_evicted(&mut next).await);
        assert_eq!((set.waiting(), set.evicted()), (1, 1));
    }

    #[test]
    fn a_dropped_slot_leaves_the_set() {
        let set = WaitingConnections::new(4);
        let slot = set.admit();
        assert_eq!(set.waiting(), 1);

        drop(slot);

        assert_eq!((set.waiting(), set.evicted()), (0, 0));
    }
}
