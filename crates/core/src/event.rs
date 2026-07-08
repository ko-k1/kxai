use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use kxai_shared::error::SystemError;
use kxai_shared::event::{Event, EventRecord};
use kxai_shared::id::{AgentId, EventId};
use tokio::sync::broadcast;
const CHANNEL_CAPACITY: usize = 256;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
    record_tx: broadcast::Sender<EventRecord>,
    log: Arc<tokio::sync::Mutex<Vec<EventRecord>>>,
    subscriptions: Arc<tokio::sync::RwLock<HashMap<AgentId, Vec<EventPattern>>>>,
}

#[derive(Debug, Clone)]
pub enum EventPattern {
    All,
    Exact(Event),
    TaskRelated(kxai_shared::id::TaskId),
    AgentRelated(kxai_shared::id::AgentId),
    FailureEvents,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        let (record_tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            tx,
            record_tx,
            log: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            subscriptions: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
        }
    }

    pub fn subscribe_records(&self) -> broadcast::Receiver<EventRecord> {
        self.record_tx.subscribe()
    }

    pub fn subscribe(&self, _agent_id: AgentId) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    pub fn add_subscription(&self, agent_id: AgentId, pattern: EventPattern) {
        let mut subs = self.subscriptions.blocking_write();
        subs.entry(agent_id).or_default().push(pattern);
    }

    pub async fn publish(
        &self,
        event: Event,
        agent_id: Option<AgentId>,
        reasoning: Option<String>,
        parent_id: Option<EventId>,
    ) -> Result<(), SystemError> {
        let record = EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id,
            event: event.clone(),
            reasoning,
            parent_id,
        };

        let record_for_broadcast = record.clone();

        {
            let mut log = self.log.lock().await;
            log.push(record);
        }

        let _ = self.tx.send(event);
        let _ = self.record_tx.send(record_for_broadcast);

        Ok(())
    }

    pub async fn replay(&self, from_index: usize) -> Vec<EventRecord> {
        let log = self.log.lock().await;
        if from_index >= log.len() {
            return vec![];
        }
        log[from_index..].to_vec()
    }

    pub async fn event_count(&self) -> usize {
        let log = self.log.lock().await;
        log.len()
    }

    pub async fn events_for_task(&self, task_id: kxai_shared::id::TaskId) -> Vec<EventRecord> {
        let log = self.log.lock().await;
        log.iter()
            .filter(|r| r.event.task_id() == Some(task_id))
            .cloned()
            .collect()
    }

    pub async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
        let log = self.log.lock().await;
        log.iter()
            .filter(|r| {
                if r.agent_id == Some(agent_id) {
                    return true;
                }
                r.event.agent_id() == Some(agent_id)
            })
            .cloned()
            .collect()
    }

    pub fn is_subscribed(&self, agent_id: AgentId, event: &Event) -> bool {
        let subs = self.subscriptions.blocking_read();
        let patterns = match subs.get(&agent_id) {
            Some(p) => p,
            None => return false,
        };
        patterns.iter().any(|p| match p {
            EventPattern::All => true,
            EventPattern::Exact(e) => std::mem::discriminant(e) == std::mem::discriminant(event),
            EventPattern::TaskRelated(expected_id) => event.task_id() == Some(*expected_id),
            EventPattern::AgentRelated(id) => event.agent_id() == Some(*id),
            EventPattern::FailureEvents => {
                matches!(
                    event,
                    Event::TaskFailed(_, _)
                        | Event::AgentFailed(_, _)
                        | Event::BuildFailed(_, _)
                        | Event::CommitRejected { .. }
                )
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use kxai_shared::id::TaskId;

    use super::*;

    #[tokio::test]
    async fn publish_without_event_subscribers_still_sends_records() {
        let bus = EventBus::new();
        let mut records = bus.subscribe_records();
        let task_id = TaskId::new();

        bus.publish(Event::TaskCreated(task_id), None, None, None)
            .await
            .unwrap();

        let record = records.recv().await.unwrap();
        assert_eq!(record.event.task_id(), Some(task_id));
    }
}
