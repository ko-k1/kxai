use std::collections::VecDeque;
use std::mem::{Discriminant, discriminant};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use koteli_shared::error::SystemError;
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, EventId, TaskId};
use tokio::sync::broadcast;

const CHANNEL_CAPACITY: usize = 256;
const DEFAULT_JOURNAL_RETENTION: usize = 4096;

/// A change applied to every record before it is journaled or broadcast,
/// such as masking secrets.
pub type RecordMask = Arc<dyn Fn(&mut EventRecord) + Send + Sync>;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
    notification_tx: broadcast::Sender<EventNotification>,
    journal: Arc<dyn EventJournal>,
    mask: Option<RecordMask>,
}

#[derive(Debug, Clone)]
pub enum EventFilter {
    All,
    Any(Vec<EventFilter>),
    Exact(Discriminant<Event>),
    TaskRelated(TaskId),
    AgentRelated(AgentId),
    FailureEvents,
}

impl EventFilter {
    pub fn exact(event: &Event) -> Self {
        Self::Exact(discriminant(event))
    }

    fn matches(&self, event: &Event) -> bool {
        match self {
            Self::All => true,
            Self::Any(filters) => filters.iter().any(|filter| filter.matches(event)),
            Self::Exact(expected) => *expected == discriminant(event),
            Self::TaskRelated(expected_id) => event.task_id() == Some(*expected_id),
            Self::AgentRelated(id) => event.agent_id() == Some(*id),
            Self::FailureEvents => {
                matches!(
                    event,
                    Event::TaskFailed(_, _)
                        | Event::AgentFailed(_, _)
                        | Event::BuildFailed(_, _)
                        | Event::CommitRejected { .. }
                )
            }
        }
    }
}

pub struct EventSubscription {
    receiver: broadcast::Receiver<Event>,
    filter: EventFilter,
}

impl EventSubscription {
    pub async fn recv(&mut self) -> Result<Event, broadcast::error::RecvError> {
        loop {
            let event = self.receiver.recv().await?;
            if self.filter.matches(&event) {
                return Ok(event);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EventCursor(u64);

impl EventCursor {
    pub const START: Self = Self(0);

    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone)]
pub struct EventReplay {
    pub records: Vec<EventRecord>,
    pub next_cursor: EventCursor,
}

/// Cursor-bound observation published after an event is appended to the
/// configured journal.
#[derive(Debug, Clone)]
pub struct EventNotification {
    pub cursor: EventCursor,
    pub record: EventRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EventJournalError {
    #[error(
        "event history gap: requested cursor {requested}, oldest available cursor is {oldest_available}"
    )]
    HistoryGap {
        requested: u64,
        oldest_available: u64,
    },
    #[error("event cursor {requested} is ahead of next cursor {next_cursor}")]
    CursorAhead { requested: u64, next_cursor: u64 },
    #[error("event journal failed: {0}")]
    Storage(String),
}

#[async_trait]
pub trait EventJournal: Send + Sync {
    async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError>;
    async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError>;
    async fn oldest_cursor(&self) -> EventCursor;
    async fn event_count(&self) -> u64;
    async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord>;
    async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord>;
}

struct JournalEntry {
    cursor: EventCursor,
    record: EventRecord,
}

struct JournalState {
    entries: VecDeque<JournalEntry>,
    next_cursor: u64,
}

pub struct InMemoryEventJournal {
    retention: usize,
    state: tokio::sync::Mutex<JournalState>,
}

impl InMemoryEventJournal {
    pub fn new(retention: usize) -> Self {
        Self {
            retention,
            state: tokio::sync::Mutex::new(JournalState {
                entries: VecDeque::with_capacity(retention),
                next_cursor: 0,
            }),
        }
    }
}

#[async_trait]
impl EventJournal for InMemoryEventJournal {
    async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError> {
        let mut state = self.state.lock().await;
        let cursor = EventCursor(state.next_cursor);
        state.next_cursor = state.next_cursor.saturating_add(1);
        if self.retention > 0 {
            state.entries.push_back(JournalEntry { cursor, record });
            while state.entries.len() > self.retention {
                state.entries.pop_front();
            }
        }
        Ok(cursor)
    }

    async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError> {
        let state = self.state.lock().await;
        let oldest_available = state
            .entries
            .front()
            .map(|entry| entry.cursor.0)
            .unwrap_or(state.next_cursor);
        if cursor.0 < oldest_available {
            return Err(EventJournalError::HistoryGap {
                requested: cursor.0,
                oldest_available,
            });
        }
        if cursor.0 > state.next_cursor {
            return Err(EventJournalError::CursorAhead {
                requested: cursor.0,
                next_cursor: state.next_cursor,
            });
        }
        Ok(EventReplay {
            records: state
                .entries
                .iter()
                .filter(|entry| entry.cursor >= cursor)
                .map(|entry| entry.record.clone())
                .collect(),
            next_cursor: EventCursor(state.next_cursor),
        })
    }

    async fn oldest_cursor(&self) -> EventCursor {
        let state = self.state.lock().await;
        state
            .entries
            .front()
            .map(|entry| entry.cursor)
            .unwrap_or(EventCursor(state.next_cursor))
    }

    async fn event_count(&self) -> u64 {
        self.state.lock().await.next_cursor
    }

    async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord> {
        self.state
            .lock()
            .await
            .entries
            .iter()
            .filter(|entry| entry.record.event.task_id() == Some(task_id))
            .map(|entry| entry.record.clone())
            .collect()
    }

    async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
        self.state
            .lock()
            .await
            .entries
            .iter()
            .filter(|entry| {
                entry.record.agent_id == Some(agent_id)
                    || entry.record.event.agent_id() == Some(agent_id)
            })
            .map(|entry| entry.record.clone())
            .collect()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::with_retention(DEFAULT_JOURNAL_RETENTION)
    }

    pub fn with_retention(retention: usize) -> Self {
        Self::with_journal(Arc::new(InMemoryEventJournal::new(retention)))
    }

    pub fn with_journal(journal: Arc<dyn EventJournal>) -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        let (notification_tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            tx,
            notification_tx,
            journal,
            mask: None,
        }
    }

    /// Apply `mask` to every record before it is journaled or broadcast.
    ///
    /// WHY before both: the journal's replay and a live subscriber must see
    /// the same record, or a reconnect would show what the live view hid.
    pub fn with_record_mask(mut self, mask: RecordMask) -> Self {
        self.mask = Some(mask);
        self
    }

    pub fn subscribe_notifications(&self) -> broadcast::Receiver<EventNotification> {
        self.notification_tx.subscribe()
    }

    pub fn subscribe(&self, filter: EventFilter) -> EventSubscription {
        EventSubscription {
            receiver: self.tx.subscribe(),
            filter,
        }
    }

    pub async fn publish(
        &self,
        event: Event,
        agent_id: Option<AgentId>,
        reasoning: Option<String>,
        parent_id: Option<EventId>,
    ) -> Result<(), SystemError> {
        let mut record = EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id,
            event,
            reasoning,
            parent_id,
        };
        if let Some(mask) = &self.mask {
            mask(&mut record);
        }

        let cursor = self
            .journal
            .append(record.clone())
            .await
            .map_err(|error| SystemError::Internal(error.to_string()))?;

        let _ = self.tx.send(record.event.clone());
        let _ = self
            .notification_tx
            .send(EventNotification { cursor, record });

        Ok(())
    }

    pub async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError> {
        self.journal.replay(cursor).await
    }

    pub async fn oldest_cursor(&self) -> EventCursor {
        self.journal.oldest_cursor().await
    }

    pub async fn next_cursor(&self) -> EventCursor {
        EventCursor::new(self.journal.event_count().await)
    }

    pub async fn event_count(&self) -> usize {
        usize::try_from(self.journal.event_count().await).unwrap_or(usize::MAX)
    }

    pub async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord> {
        self.journal.events_for_task(task_id).await
    }

    pub async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
        self.journal.events_for_agent(agent_id).await
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::TaskId;

    use super::*;

    #[tokio::test]
    async fn a_record_mask_applies_to_the_journal_and_every_broadcast() {
        let bus = EventBus::new().with_record_mask(Arc::new(|record: &mut EventRecord| {
            if let Some(reasoning) = &mut record.reasoning {
                *reasoning = reasoning.replace("secret", "[masked]");
            }
            if let Event::AgentNodeOutput { summary, .. } = &mut record.event {
                *summary = summary.replace("secret", "[masked]");
            }
        }));
        let mut events = bus.subscribe(EventFilter::All);
        let mut notifications = bus.subscribe_notifications();
        let task_id = TaskId::new();
        let agent_id = AgentId::new();

        bus.publish(
            Event::AgentNodeOutput {
                id: agent_id,
                task_id,
                summary: "the secret is here".into(),
            },
            None,
            Some("a secret thought".into()),
            None,
        )
        .await
        .unwrap();

        let masked = |event: &Event| match event {
            Event::AgentNodeOutput { summary, .. } => summary.clone(),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(
            masked(&events.recv().await.unwrap()),
            "the [masked] is here"
        );
        let notification = notifications.recv().await.unwrap();
        assert_eq!(
            notification.record.reasoning.as_deref(),
            Some("a [masked] thought")
        );
        let journaled = bus.replay(EventCursor::START).await.unwrap().records;
        assert_eq!(masked(&journaled[0].event), "the [masked] is here");
    }

    #[tokio::test]
    async fn publish_without_event_subscribers_still_sends_notifications() {
        let bus = EventBus::new();
        let mut notifications = bus.subscribe_notifications();
        let task_id = TaskId::new();

        bus.publish(Event::TaskCreated(task_id), None, None, None)
            .await
            .unwrap();

        let notification = notifications.recv().await.unwrap();
        assert_eq!(notification.cursor, EventCursor::START);
        assert_eq!(notification.record.event.task_id(), Some(task_id));
    }

    #[tokio::test]
    async fn subscriptions_deliver_only_matching_events() {
        let bus = EventBus::new();
        let task_id = TaskId::new();
        let mut subscription = bus.subscribe(EventFilter::exact(&Event::TaskCreated(task_id)));

        bus.publish(Event::TaskStarted(task_id), None, None, None)
            .await
            .unwrap();
        bus.publish(Event::TaskCreated(task_id), None, None, None)
            .await
            .unwrap();

        assert!(matches!(
            subscription.recv().await.unwrap(),
            Event::TaskCreated(id) if id == task_id
        ));
    }

    #[tokio::test]
    async fn bounded_journal_reports_history_gaps_and_replays_retained_records() {
        let bus = EventBus::with_retention(2);
        for _ in 0..3 {
            bus.publish(Event::TaskCreated(TaskId::new()), None, None, None)
                .await
                .unwrap();
        }

        assert_eq!(bus.event_count().await, 3);
        assert_eq!(bus.oldest_cursor().await, EventCursor::new(1));
        assert_eq!(
            bus.replay(EventCursor::START).await.unwrap_err(),
            EventJournalError::HistoryGap {
                requested: 0,
                oldest_available: 1,
            }
        );

        let replay = bus.replay(bus.oldest_cursor().await).await.unwrap();
        assert_eq!(replay.records.len(), 2);
        assert_eq!(replay.next_cursor, EventCursor::new(3));
    }
}
