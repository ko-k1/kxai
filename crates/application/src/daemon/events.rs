use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use koteli_core::event::{
    EventBus, EventCursor, EventJournalError, EventNotification, EventReplay,
};
use koteli_protocol::{EventGap, EventGapReason, SubscribeFilter};
use koteli_shared::error::SystemError;
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, TaskId};
use tokio::sync::broadcast;

use super::DaemonApplicationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventStreamFilter {
    All,
    Task(TaskId),
    Agent(AgentId),
}

impl EventStreamFilter {
    fn matches(self, record: &EventRecord) -> bool {
        match self {
            Self::All => true,
            Self::Task(task_id) => record.event.task_id() == Some(task_id),
            Self::Agent(agent_id) => {
                record.agent_id == Some(agent_id) || record.event.agent_id() == Some(agent_id)
            }
        }
    }
}

impl TryFrom<SubscribeFilter> for EventStreamFilter {
    type Error = DaemonApplicationError;

    fn try_from(filter: SubscribeFilter) -> Result<Self, Self::Error> {
        match filter.kind.as_str() {
            "all" => Ok(Self::All),
            "task" => serde_json::from_value(filter.value)
                .map(Self::Task)
                .map_err(|error| {
                    DaemonApplicationError::InvalidInput(format!(
                        "invalid task subscription filter: {error}"
                    ))
                }),
            "agent" => serde_json::from_value(filter.value)
                .map(Self::Agent)
                .map_err(|error| {
                    DaemonApplicationError::InvalidInput(format!(
                        "invalid agent subscription filter: {error}"
                    ))
                }),
            kind => Err(DaemonApplicationError::InvalidInput(format!(
                "unknown subscription filter kind: {kind}"
            ))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CursorEvent {
    pub cursor: u64,
    pub record: EventRecord,
}

#[derive(Debug, thiserror::Error)]
pub enum EventServiceError {
    #[error("event stream requires snapshot resynchronization")]
    Gap(EventGap),
    #[error("event stream failed: {0}")]
    Internal(String),
}

#[derive(Clone)]
pub struct EventService {
    event_bus: Arc<EventBus>,
    active_subscribers: Arc<AtomicUsize>,
}

impl EventService {
    pub fn new(event_bus: Arc<EventBus>) -> Self {
        Self {
            event_bus,
            active_subscribers: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// The daemon's event bus, for a decision point that records through a
    /// [`koteli_core::audit::DecisionRecorder`].
    pub(crate) fn bus(&self) -> Arc<EventBus> {
        self.event_bus.clone()
    }

    pub fn active_subscriber_count(&self) -> usize {
        self.active_subscribers.load(Ordering::Acquire)
    }

    /// Publish `event` on behalf of a daemon service rather than an agent.
    pub async fn publish(&self, event: Event) -> Result<(), SystemError> {
        self.event_bus.publish(event, None, None, None).await
    }

    /// Up to `limit` retained records from `cursor`, and the cursor after
    /// the last one returned (I-059 S3).
    pub async fn records_from(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<(Vec<koteli_shared::event::EventRecord>, u64), EventServiceError> {
        let replay = self
            .event_bus
            .replay(koteli_core::event::EventCursor::new(cursor))
            .await
            .map_err(|error| EventServiceError::Internal(error.to_string()))?;
        let total = replay.records.len();
        let taken: Vec<_> = replay.records.into_iter().take(limit).collect();
        // WHY from the oldest retained: records before it were pruned, so a
        // cursor older than it starts there.
        let next = if taken.len() == total {
            replay.next_cursor.value()
        } else {
            cursor.max(self.event_bus.oldest_cursor().await.value()) + taken.len() as u64
        };
        Ok((taken, next))
    }

    pub async fn next_cursor(&self) -> u64 {
        self.event_bus.next_cursor().await.value()
    }

    /// Every retained record about `task_id`, oldest first.
    ///
    /// WHY: an observer that learns a task's outcome from the runtime
    /// snapshot reads the task's story afterwards instead of holding a live
    /// subscription for the whole run. Retention is bounded, so a very long
    /// run may have lost its earliest records; the latest survive longest.
    pub async fn task_history(&self, task_id: TaskId) -> Vec<EventRecord> {
        self.event_bus.events_for_task(task_id).await
    }

    pub async fn subscribe(
        &self,
        filter: EventStreamFilter,
        requested_cursor: Option<u64>,
    ) -> Result<EventStream, EventServiceError> {
        let mut stream = self.open(filter, requested_cursor).await?;
        self.active_subscribers.fetch_add(1, Ordering::AcqRel);
        stream.active_subscribers = Some(self.active_subscribers.clone());
        Ok(stream)
    }

    /// A stream for the daemon's own use, left out of the subscriber count
    /// that status reports to clients.
    pub(crate) async fn subscribe_internal(
        &self,
        filter: EventStreamFilter,
        requested_cursor: Option<u64>,
    ) -> Result<EventStream, EventServiceError> {
        self.open(filter, requested_cursor).await
    }

    async fn open(
        &self,
        filter: EventStreamFilter,
        requested_cursor: Option<u64>,
    ) -> Result<EventStream, EventServiceError> {
        // Subscribe before reading/replaying the journal. Events racing with
        // replay are retained in the receiver and de-duplicated by cursor.
        let receiver = self.event_bus.subscribe_notifications();
        let start_cursor = match requested_cursor {
            Some(cursor) => EventCursor::new(cursor),
            None => self.event_bus.next_cursor().await,
        };
        let replay = match self.event_bus.replay(start_cursor).await {
            Ok(replay) => replay,
            Err(error) => {
                return Err(map_journal_error(
                    &self.event_bus,
                    start_cursor,
                    start_cursor.value().checked_sub(1),
                    error,
                )
                .await);
            }
        };
        let pending = replay_notifications(start_cursor, replay);

        Ok(EventStream {
            event_bus: self.event_bus.clone(),
            receiver,
            filter,
            pending,
            start_cursor,
            next_cursor: start_cursor,
            last_delivered_cursor: start_cursor.value().checked_sub(1),
            active_subscribers: None,
        })
    }
}

pub struct EventStream {
    event_bus: Arc<EventBus>,
    receiver: broadcast::Receiver<EventNotification>,
    filter: EventStreamFilter,
    pending: VecDeque<EventNotification>,
    start_cursor: EventCursor,
    next_cursor: EventCursor,
    last_delivered_cursor: Option<u64>,
    /// The count this stream is in, if it is a client's.
    active_subscribers: Option<Arc<AtomicUsize>>,
}

impl EventStream {
    pub fn start_cursor(&self) -> u64 {
        self.start_cursor.value()
    }

    pub async fn recv(&mut self) -> Result<Option<CursorEvent>, EventServiceError> {
        loop {
            if let Some(notification) = self.pending.pop_front() {
                if let Some(event) = self.consume(notification) {
                    return Ok(Some(event));
                }
                continue;
            }
            // WHY: a durable journal replays its history in chunks; a stream
            // still behind the journal, with nothing live buffered, reads the
            // next chunk instead of waiting for a live event that may never
            // come. Buffered notifications come first: the journal may
            // already have dropped what they carry.
            if self.receiver.is_empty() && self.next_cursor < self.event_bus.next_cursor().await {
                self.recover_from_journal().await?;
                if !self.pending.is_empty() {
                    continue;
                }
            }

            match self.receiver.recv().await {
                Ok(notification) if notification.cursor < self.next_cursor => continue,
                Ok(notification) if notification.cursor == self.next_cursor => {
                    if let Some(event) = self.consume(notification) {
                        return Ok(Some(event));
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    self.recover_from_journal().await?;
                }
                Err(broadcast::error::RecvError::Closed) => {
                    self.recover_from_journal().await?;
                    if self.pending.is_empty() {
                        return Ok(None);
                    }
                }
            }
        }
    }

    fn consume(&mut self, notification: EventNotification) -> Option<CursorEvent> {
        debug_assert_eq!(notification.cursor, self.next_cursor);
        self.next_cursor = EventCursor::new(notification.cursor.value().saturating_add(1));
        self.filter.matches(&notification.record).then(|| {
            self.last_delivered_cursor = Some(notification.cursor.value());
            CursorEvent {
                cursor: notification.cursor.value(),
                record: notification.record,
            }
        })
    }

    async fn recover_from_journal(&mut self) -> Result<(), EventServiceError> {
        let cursor = self.next_cursor;
        let replay = match self.event_bus.replay(cursor).await {
            Ok(replay) => replay,
            Err(error) => {
                return Err(map_journal_error(
                    &self.event_bus,
                    cursor,
                    self.last_delivered_cursor,
                    error,
                )
                .await);
            }
        };
        self.pending.extend(replay_notifications(cursor, replay));
        Ok(())
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        if let Some(active_subscribers) = &self.active_subscribers {
            active_subscribers.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn replay_notifications(start: EventCursor, replay: EventReplay) -> VecDeque<EventNotification> {
    replay
        .records
        .into_iter()
        .enumerate()
        .map(|(offset, record)| EventNotification {
            cursor: EventCursor::new(
                start
                    .value()
                    .saturating_add(u64::try_from(offset).unwrap_or(u64::MAX)),
            ),
            record,
        })
        .collect()
}

async fn map_journal_error(
    event_bus: &EventBus,
    requested: EventCursor,
    last_delivered_cursor: Option<u64>,
    error: EventJournalError,
) -> EventServiceError {
    match error {
        EventJournalError::HistoryGap {
            oldest_available, ..
        } => EventServiceError::Gap(
            gap(
                event_bus,
                requested,
                last_delivered_cursor,
                EventGapReason::HistoryUnavailable,
                oldest_available,
            )
            .await,
        ),
        EventJournalError::CursorAhead { .. } => {
            let oldest = event_bus.oldest_cursor().await.value();
            EventServiceError::Gap(
                gap(
                    event_bus,
                    requested,
                    last_delivered_cursor,
                    EventGapReason::CursorAhead,
                    oldest,
                )
                .await,
            )
        }
        EventJournalError::Storage(message) => EventServiceError::Internal(message),
    }
}

async fn gap(
    event_bus: &EventBus,
    requested: EventCursor,
    last_delivered_cursor: Option<u64>,
    reason: EventGapReason,
    oldest_available_cursor: u64,
) -> EventGap {
    EventGap {
        reason,
        requested_cursor: requested.value(),
        last_delivered_cursor,
        oldest_available_cursor,
        next_cursor: event_bus.next_cursor().await.value(),
        resync_required: true,
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::SubscribeFilter;
    use koteli_shared::event::Event;

    use super::*;

    async fn publish(bus: &EventBus, task_id: TaskId) {
        bus.publish(Event::TaskCreated(task_id), None, None, None)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn subscription_replays_then_continues_with_monotonic_cursors() {
        let bus = Arc::new(EventBus::with_retention(16));
        let first = TaskId::new();
        publish(&bus, first).await;
        let service = EventService::new(bus.clone());
        let mut stream = service
            .subscribe(EventStreamFilter::All, Some(0))
            .await
            .unwrap();
        let second = TaskId::new();
        publish(&bus, second).await;

        let first_event = stream.recv().await.unwrap().unwrap();
        let second_event = stream.recv().await.unwrap().unwrap();

        assert_eq!(first_event.cursor, 0);
        assert_eq!(first_event.record.event.task_id(), Some(first));
        assert_eq!(second_event.cursor, 1);
        assert_eq!(second_event.record.event.task_id(), Some(second));
    }

    /// A journal that replays one record at a time, as a durable journal
    /// replays long histories in chunks.
    struct OneAtATime(koteli_core::event::InMemoryEventJournal);

    #[async_trait::async_trait]
    impl koteli_core::event::EventJournal for OneAtATime {
        async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError> {
            self.0.append(record).await
        }
        async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError> {
            let mut replay = self.0.replay(cursor).await?;
            replay.records.truncate(1);
            replay.next_cursor = EventCursor::new(cursor.value() + replay.records.len() as u64);
            Ok(replay)
        }
        async fn oldest_cursor(&self) -> EventCursor {
            self.0.oldest_cursor().await
        }
        async fn event_count(&self) -> u64 {
            self.0.event_count().await
        }
        async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord> {
            self.0.events_for_task(task_id).await
        }
        async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
            self.0.events_for_agent(agent_id).await
        }
    }

    #[tokio::test]
    async fn a_stream_reads_a_chunked_history_to_the_end_without_live_events() {
        let bus = Arc::new(EventBus::with_journal(Arc::new(OneAtATime(
            koteli_core::event::InMemoryEventJournal::new(16),
        ))));
        let tasks: Vec<TaskId> = (0..3).map(|_| TaskId::new()).collect();
        for task in &tasks {
            publish(&bus, *task).await;
        }
        let service = EventService::new(bus.clone());
        let mut stream = service
            .subscribe(EventStreamFilter::All, Some(0))
            .await
            .unwrap();

        let mut seen = Vec::new();
        for _ in 0..3 {
            let event = tokio::time::timeout(std::time::Duration::from_secs(2), stream.recv())
                .await
                .expect("the next chunk is read without a live event")
                .unwrap()
                .unwrap();
            seen.push((event.cursor, event.record.event.task_id().unwrap()));
        }

        assert_eq!(seen, vec![(0, tasks[0]), (1, tasks[1]), (2, tasks[2])]);
    }

    #[tokio::test]
    async fn lagged_broadcast_recovers_from_retained_journal() {
        let bus = Arc::new(EventBus::with_retention(512));
        let service = EventService::new(bus.clone());
        let mut stream = service
            .subscribe(EventStreamFilter::All, None)
            .await
            .unwrap();
        for _ in 0..300 {
            publish(&bus, TaskId::new()).await;
        }

        for expected in 0..300 {
            let event = stream.recv().await.unwrap().unwrap();
            assert_eq!(event.cursor, expected);
        }
    }

    #[tokio::test]
    async fn unavailable_history_returns_explicit_resync_gap() {
        let bus = Arc::new(EventBus::with_retention(2));
        for _ in 0..3 {
            publish(&bus, TaskId::new()).await;
        }
        let service = EventService::new(bus);

        let error = match service.subscribe(EventStreamFilter::All, Some(0)).await {
            Ok(_) => panic!("expired cursor unexpectedly created a subscription"),
            Err(error) => error,
        };

        let EventServiceError::Gap(gap) = error else {
            panic!("expected explicit history gap");
        };
        assert_eq!(gap.reason, EventGapReason::HistoryUnavailable);
        assert_eq!(gap.requested_cursor, 0);
        assert_eq!(gap.oldest_available_cursor, 1);
        assert_eq!(gap.next_cursor, 3);
        assert!(gap.resync_required);
    }

    #[tokio::test]
    async fn filtered_stream_advances_cursor_across_unmatched_records() {
        let bus = Arc::new(EventBus::with_retention(16));
        let selected = TaskId::new();
        publish(&bus, TaskId::new()).await;
        publish(&bus, selected).await;
        let service = EventService::new(bus);
        let mut stream = service
            .subscribe(EventStreamFilter::Task(selected), Some(0))
            .await
            .unwrap();

        let event = stream.recv().await.unwrap().unwrap();

        assert_eq!(event.cursor, 1);
        assert_eq!(event.record.event.task_id(), Some(selected));
    }

    #[tokio::test]
    async fn lag_beyond_retention_emits_terminal_resynchronization_gap() {
        let bus = Arc::new(EventBus::with_retention(2));
        let service = EventService::new(bus.clone());
        let mut stream = service
            .subscribe(EventStreamFilter::All, None)
            .await
            .unwrap();
        for _ in 0..300 {
            publish(&bus, TaskId::new()).await;
        }

        let error = stream.recv().await.unwrap_err();

        let EventServiceError::Gap(gap) = error else {
            panic!("expected terminal retention gap");
        };
        assert_eq!(gap.requested_cursor, 0);
        assert_eq!(gap.last_delivered_cursor, None);
        assert_eq!(gap.oldest_available_cursor, 298);
        assert_eq!(gap.next_cursor, 300);
        assert!(gap.resync_required);
    }

    #[tokio::test]
    async fn filtered_gap_reports_last_frame_delivered_not_last_scanned_cursor() {
        let bus = Arc::new(EventBus::with_retention(2));
        let selected = TaskId::new();
        let service = EventService::new(bus.clone());
        let mut stream = service
            .subscribe(EventStreamFilter::Task(selected), None)
            .await
            .unwrap();
        publish(&bus, selected).await;
        assert_eq!(stream.recv().await.unwrap().unwrap().cursor, 0);

        for _ in 0..300 {
            publish(&bus, TaskId::new()).await;
        }
        let error = stream.recv().await.unwrap_err();

        let EventServiceError::Gap(gap) = error else {
            panic!("expected terminal retention gap");
        };
        assert_eq!(gap.requested_cursor, 1);
        assert_eq!(gap.last_delivered_cursor, Some(0));
        assert_eq!(gap.oldest_available_cursor, 299);
    }

    #[tokio::test]
    async fn task_history_holds_only_that_tasks_retained_records_in_order() {
        let bus = Arc::new(EventBus::with_retention(16));
        let (selected, other) = (TaskId::new(), TaskId::new());
        publish(&bus, selected).await;
        publish(&bus, other).await;
        bus.publish(Event::TaskStarted(selected), None, None, None)
            .await
            .unwrap();
        let service = EventService::new(bus);

        let history = service.task_history(selected).await;

        let events: Vec<_> = history
            .iter()
            .map(|record| record.event.format_readable())
            .collect();
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(matches!(history[0].event, Event::TaskCreated(id) if id == selected));
        assert!(matches!(history[1].event, Event::TaskStarted(id) if id == selected));
        assert!(service.task_history(TaskId::new()).await.is_empty());
    }

    #[tokio::test]
    async fn active_subscriber_count_tracks_stream_lifetime() {
        let service = EventService::new(Arc::new(EventBus::new()));
        let stream = service
            .subscribe(EventStreamFilter::All, None)
            .await
            .unwrap();
        assert_eq!(service.active_subscriber_count(), 1);

        drop(stream);

        assert_eq!(service.active_subscriber_count(), 0);
    }

    #[test]
    fn protocol_filters_convert_once_at_the_application_boundary() {
        let task_id = TaskId::new();
        assert_eq!(
            EventStreamFilter::try_from(SubscribeFilter::task(task_id)).unwrap(),
            EventStreamFilter::Task(task_id)
        );

        let error = EventStreamFilter::try_from(SubscribeFilter {
            kind: "unknown".into(),
            value: serde_json::Value::Null,
        })
        .unwrap_err();
        assert!(matches!(error, DaemonApplicationError::InvalidInput(_)));
    }
}
