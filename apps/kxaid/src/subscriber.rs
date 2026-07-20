use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kxai_core::event::EventBus;
use kxai_shared::event::EventRecord;
use kxai_shared::protocol::SubscribeFilter;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{RwLock, broadcast, mpsc};
use tracing::warn;

#[cfg(not(test))]
const SUBSCRIBER_CHANNEL_CAPACITY: usize = 1024;
#[cfg(test)]
const SUBSCRIBER_CHANNEL_CAPACITY: usize = 2;

/// Holds all active event subscriptions.
/// Fans EventBus records out to TCP subscribers after applying their filters.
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

    pub async fn register(&self, filter: SubscribeFilter) -> (u64, mpsc::Receiver<EventRecord>) {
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
            loop {
                let record = match rx.recv().await {
                    Ok(record) => record,
                    Err(broadcast::error::RecvError::Lagged(count)) => {
                        warn!("subscriber fan-out lagged; dropped {count} event records");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };

                let mut subscribers = subs.subs.write().await;
                subscribers.retain(|sub| {
                    if sub.sender.is_closed() {
                        return false;
                    }
                    if !sub.filter.matches(&record) {
                        return true;
                    }
                    match sub.sender.try_send(record.clone()) {
                        Ok(()) => true,
                        Err(TrySendError::Full(_)) => {
                            warn!("subscriber {} is lagging; dropping subscriber", sub.id);
                            false
                        }
                        Err(TrySendError::Closed(_)) => false,
                    }
                });
            }
        });
    }
}

impl Default for SubscriberRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kxai_core::event::EventBus;
    use kxai_shared::event::Event;
    use kxai_shared::protocol::SubscribeFilter;

    use super::SubscriberRegistry;

    #[tokio::test]
    async fn drops_subscriber_when_its_bounded_queue_is_full() {
        let bus = Arc::new(EventBus::new());
        let registry = Arc::new(SubscriberRegistry::new());
        registry.spawn_fan_out(&bus);
        let (_id, _unread_receiver) = registry.register(SubscribeFilter::all()).await;

        for _ in 0..3 {
            bus.publish(Event::Tick, None, None, None).await.unwrap();
            tokio::task::yield_now().await;
        }

        for _ in 0..20 {
            if registry.subscriber_count().await == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(registry.subscriber_count().await, 0);
    }

    #[tokio::test]
    async fn unregisters_subscriber_after_receiver_disconnects() {
        let bus = Arc::new(EventBus::new());
        let registry = Arc::new(SubscriberRegistry::new());
        registry.spawn_fan_out(&bus);
        let (_id, receiver) = registry.register(SubscribeFilter::all()).await;
        drop(receiver);

        bus.publish(Event::Tick, None, None, None).await.unwrap();
        for _ in 0..20 {
            if registry.subscriber_count().await == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(registry.subscriber_count().await, 0);
    }
}
