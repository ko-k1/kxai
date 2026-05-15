use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kxai_shared::event::EventRecord;
use kxai_shared::protocol::SubscribeFilter;
use tokio::sync::{RwLock, mpsc};

/// Holds all active event subscriptions.
/// Currently a stub — all subscribed clients receive every event.
/// Future: filter evaluation, backpressure, reconnect replay.
pub struct SubscriberRegistry {
    subs: Arc<RwLock<Vec<Subscriber>>>,
    next_id: AtomicU64,
}

pub struct Subscriber {
    pub id: u64,
    pub sender: mpsc::UnboundedSender<EventRecord>,
    pub filter: SubscribeFilter,
}

impl SubscriberRegistry {
    pub fn new() -> Self {
        Self {
            subs: Arc::new(RwLock::new(Vec::new())),
            next_id: AtomicU64::new(1),
        }
    }

    pub async fn register(
        &self,
        filter: SubscribeFilter,
    ) -> (u64, mpsc::UnboundedReceiver<EventRecord>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        let sub = Subscriber {
            id,
            sender: tx,
            filter,
        };
        self.subs.write().await.push(sub);
        (id, rx)
    }

    pub async fn unregister(&self, id: u64) {
        self.subs.write().await.retain(|s| s.id != id);
    }

    /// Fan out an event to all subscribers (filter-aware in future).
    pub async fn fan_out(&self, event: &EventRecord) {
        let subs = self.subs.read().await;
        for sub in subs.iter() {
            // Future: apply sub.filter to decide if this event matches
            let _ = sub.sender.send(event.clone());
        }
    }

    pub async fn subscriber_count(&self) -> usize {
        self.subs.read().await.len()
    }
}

impl Default for SubscriberRegistry {
    fn default() -> Self {
        Self::new()
    }
}
