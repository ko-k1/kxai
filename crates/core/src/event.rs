use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use kxai_shared::error::SystemError;
use kxai_shared::event::{Event, EventRecord};
use kxai_shared::id::{AgentId, EventId};
use tokio::sync::broadcast;
use tracing::warn;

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

        if let Err(e) = self.tx.send(event) {
            warn!("event bus send failed (no active receivers): {e}");
            return Err(SystemError::Internal("event bus send failed".into()));
        }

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
            .filter(|r| {
                let event_task = match &r.event {
                    Event::TaskCreated(id)
                    | Event::TaskStarted(id)
                    | Event::TaskCompleted(id, _)
                    | Event::TaskFailed(id, _)
                    | Event::TaskBlocked(id, _) => *id,
                    Event::AIThinkStarted { task_id, .. }
                    | Event::AIThinkCompleted { task_id, .. }
                    | Event::AIThinkToken { task_id, .. }
                    | Event::AgentNodeSpawned { task_id, .. } => *task_id,
                    _ => return false,
                };
                event_task == task_id
            })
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
                matches!(
                    &r.event,
                    Event::AgentSpawned(id)
                        | Event::AgentReady(id)
                        | Event::AgentCompleted(id)
                        | Event::AgentFailed(id, _)
                        | Event::AgentNodeSpawned { id, .. }
                        | Event::AgentNodeThinking { id, .. }
                        | Event::AgentNodeToolCall { id, .. }
                        | Event::AgentNodeOutput { id, .. }
                    if *id == agent_id
                )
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
            EventPattern::TaskRelated(expected_id) => match event {
                Event::TaskCreated(id) => id == expected_id,
                Event::TaskStarted(id) => id == expected_id,
                Event::TaskCompleted(id, _) => id == expected_id,
                Event::TaskFailed(id, _) => id == expected_id,
                Event::TaskBlocked(id, _) => id == expected_id,
                Event::AIThinkToken { task_id, .. } => task_id == expected_id,
                _ => false,
            },
            EventPattern::AgentRelated(id) => match event {
                Event::AgentSpawned(a)
                | Event::AgentReady(a)
                | Event::AgentCompleted(a)
                | Event::AgentNodeSpawned { id: a, .. }
                | Event::AgentNodeThinking { id: a, .. }
                | Event::AgentNodeToolCall { id: a, .. }
                | Event::AgentNodeOutput { id: a, .. } => *a == *id,
                Event::AgentFailed(a, _) => *a == *id,
                _ => false,
            },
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
