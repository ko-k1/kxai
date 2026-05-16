use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kxai_core::event::EventBus;
use kxai_shared::event::EventRecord;
use kxai_shared::protocol::SubscribeFilter;
use tokio::sync::{RwLock, mpsc};
use tracing::warn;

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
    pub sender: mpsc::Sender<EventRecord>,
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
    ) -> (u64, mpsc::Receiver<EventRecord>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(SUBSCRIBER_CHANNEL_CAPACITY);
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

    pub async fn subscriber_count(&self) -> usize {
        self.subs.read().await.len()
    }

    /// Spawn a background task that reads EventRecords from EventBus and
    /// fans them out to all registered TCP subscribers.
    pub fn spawn_fan_out(self: &Arc<Self>, event_bus: &Arc<EventBus>) {
        let subs = self.clone();
        let mut rx = event_bus.subscribe_records();
        tokio::spawn(async move {
            while let Ok(record) = rx.recv().await {
                let subscribers = subs.subs.read().await;
                for sub in subscribers.iter() {
                    if !sub.filter.matches(&record) {
                        continue;
                    }
                    if let Err(e) = sub.sender.try_send(record.clone()) {
                        warn!("subscriber {} send failed: {}", sub.id, e);
                    }
                }
            }
        });
    }
}

impl Default for SubscriberRegistry {
    fn default() -> Self {
        Self::new()
    }
}
