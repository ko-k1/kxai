use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kxai_shared::event::EventRecord;
use kxai_shared::protocol::SubscribeFilter;
use tokio::sync::{RwLock, mpsc};

const SUBSCRIBER_CHANNEL_CAPACITY: usize = 1024;

/// Holds all active event subscriptions.
/// Currently a stub — all subscribed clients receive every event.
/// Future: filter evaluation, backpressure, reconnect replay.
pub struct SubscriberRegistry {
    subs: Arc<RwLock<Vec<Subscriber>>>,
    next_id: AtomicU64,
}

pub struct Subscriber {
    pub id: u64,
    pub _sender: mpsc::Sender<EventRecord>,
    pub _filter: SubscribeFilter,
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
    ) -> (u64, mpsc::Receiver<EventRecord>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(SUBSCRIBER_CHANNEL_CAPACITY);
        let sub = Subscriber {
            id,
            _sender: tx,
            _filter: filter,
        };
        self.subs.write().await.push(sub);
        (id, rx)
    }

    pub async fn unregister(&self, id: u64) {
        self.subs.write().await.retain(|s| s.id != id);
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
