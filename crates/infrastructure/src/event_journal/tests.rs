use std::time::Duration;

use koteli_shared::event::Event;
use koteli_shared::id::{AgentId, EventId, TaskId};

use super::*;

fn record(event: Event) -> EventRecord {
    EventRecord {
        id: EventId::new(),
        timestamp: Utc::now(),
        agent_id: None,
        event,
        reasoning: None,
        parent_id: None,
    }
}

fn ticks(count: usize) -> Vec<EventRecord> {
    (0..count).map(|_| record(Event::Tick)).collect()
}

async fn append_all(journal: &FileEventJournal, records: Vec<EventRecord>) {
    for record in records {
        journal.append(record).await.unwrap();
    }
}

fn segments(dir: &Path) -> Vec<String> {
    list_segments(dir)
        .unwrap()
        .into_iter()
        .map(|(_, path)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[tokio::test]
async fn records_survive_reopening_and_cursors_continue() {
    let root = tempfile::tempdir().unwrap();
    let task = TaskId::new();
    let first: Vec<EventRecord> = vec![
        record(Event::TaskCreated(task)),
        record(Event::TaskStarted(task)),
    ];
    let ids: Vec<EventId> = first.iter().map(|record| record.id).collect();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, first).await;
        assert_eq!(journal.event_count().await, 2);
    }

    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    assert_eq!(journal.event_count().await, 2, "the cursor continues");
    assert_eq!(journal.oldest_cursor().await, EventCursor::START);
    let cursor = journal.append(record(Event::Tick)).await.unwrap();
    assert_eq!(cursor.value(), 2);

    let replayed = journal.replay(EventCursor::START).await.unwrap();
    let replayed_ids: Vec<EventId> = replayed
        .records
        .iter()
        .take(2)
        .map(|record| record.id)
        .collect();
    assert_eq!(replayed_ids, ids);
    assert_eq!(replayed.records.len(), 3, "file records, then the cache");
    let history = journal.events_for_task(task).await;
    assert_eq!(
        history.len(),
        2,
        "a task from before the restart: {history:?}"
    );
    assert_eq!(segments(root.path()).len(), 2, "each open starts a segment");
}

#[tokio::test]
async fn a_torn_last_line_is_dropped_at_open() {
    let root = tempfile::tempdir().unwrap();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, ticks(2)).await;
    }
    let (_, path) = list_segments(root.path()).unwrap().pop().unwrap();
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(br#"{"v":1,"cursor":2,"record":{"id""#)
        .unwrap();
    drop(file);

    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();

    assert_eq!(journal.event_count().await, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.ends_with('\n') && text.lines().count() == 2, "{text}");
    assert_eq!(
        journal
            .replay(EventCursor::START)
            .await
            .unwrap()
            .records
            .len(),
        2
    );
}

#[tokio::test]
async fn replay_from_the_segments_comes_in_contiguous_chunks() {
    let root = tempfile::tempdir().unwrap();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, ticks(REPLAY_CHUNK + 10)).await;
    }
    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();

    let first = journal.replay(EventCursor::new(5)).await.unwrap();
    assert_eq!(first.records.len(), REPLAY_CHUNK);
    assert_eq!(first.next_cursor.value(), 5 + REPLAY_CHUNK as u64);
    let rest = journal.replay(first.next_cursor).await.unwrap();
    assert_eq!(rest.records.len(), 5);
    assert_eq!(rest.next_cursor.value(), REPLAY_CHUNK as u64 + 10);
    assert!(matches!(
        journal
            .replay(EventCursor::new(REPLAY_CHUNK as u64 + 11))
            .await,
        Err(EventJournalError::CursorAhead { .. })
    ));
}

#[tokio::test]
async fn an_event_this_daemon_cannot_decode_replays_as_a_tick() {
    let root = tempfile::tempdir().unwrap();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, ticks(1)).await;
    }
    let (_, path) = list_segments(root.path()).unwrap().pop().unwrap();
    let id = EventId::new();
    let line = format!(
        "{{\"v\":1,\"cursor\":1,\"record\":{{\"id\":\"{}\",\"timestamp\":\"2026-11-10T00:00:00Z\",\"agent_id\":null,\"event\":{{\"FutureEvent\":{{}}}},\"reasoning\":null,\"parent_id\":null}}}}\n",
        id.0
    );
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();

    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    append_all(&journal, ticks(1)).await;
    let cache_front = journal.replay(EventCursor::new(2)).await.unwrap();
    assert_eq!(cache_front.records.len(), 1);
    let replayed = journal.replay(EventCursor::START).await.unwrap().records;

    assert_eq!(replayed.len(), 3);
    assert_eq!(replayed[1].id, id);
    assert!(matches!(replayed[1].event, Event::Tick));
}

#[tokio::test]
async fn a_second_daemon_cannot_open_a_locked_journal() {
    let root = tempfile::tempdir().unwrap();
    let _held = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();

    let error = FileEventJournal::open(root.path(), EventJournalSettings::default())
        .err()
        .expect("the lock is held");

    let message = error.to_string();
    assert!(
        message.contains("locked by another daemon")
            && message.contains(&format!("pid {}", std::process::id())),
        "{message}"
    );
}

#[tokio::test]
async fn retention_deletes_the_oldest_segments_past_the_size_limit() {
    let root = tempfile::tempdir().unwrap();
    let settings = EventJournalSettings {
        max_age: Duration::from_secs(3600),
        max_bytes: 1,
    };
    for _ in 0..3 {
        let journal = FileEventJournal::open(root.path(), settings).unwrap();
        append_all(&journal, ticks(2)).await;
    }
    assert_eq!(
        segments(root.path()).len(),
        1,
        "only the newest is kept at the next start"
    );

    let journal = FileEventJournal::open(root.path(), settings).unwrap();
    assert_eq!(journal.event_count().await, 6, "cursors still continue");
    assert_eq!(journal.oldest_cursor().await.value(), 4);
    assert!(matches!(
        journal.replay(EventCursor::new(1)).await,
        Err(EventJournalError::HistoryGap {
            oldest_available: 4,
            ..
        })
    ));
}

#[tokio::test]
async fn retention_deletes_segments_older_than_the_age_limit() {
    let root = tempfile::tempdir().unwrap();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, ticks(1)).await;
    }
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(&journal, ticks(1)).await;
    }
    let settings = EventJournalSettings {
        max_age: Duration::ZERO,
        max_bytes: u64::MAX,
    };
    std::thread::sleep(Duration::from_millis(20));

    let _journal = FileEventJournal::open(root.path(), settings).unwrap();

    assert_eq!(segments(root.path()), vec![segment_name(1)]);
}

#[tokio::test]
async fn a_task_wholly_in_the_cache_is_read_from_memory() {
    let root = tempfile::tempdir().unwrap();
    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    let task = TaskId::new();
    let agent = AgentId::new();
    append_all(
        &journal,
        vec![
            record(Event::TaskCreated(task)),
            record(Event::AgentSpawned(agent)),
            record(Event::TaskStarted(task)),
            record(Event::Tick),
        ],
    )
    .await;

    assert_eq!(journal.events_for_task(task).await.len(), 2);
    assert_eq!(journal.events_for_agent(agent).await.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn the_journal_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("events");
    let journal = FileEventJournal::open(&dir, EventJournalSettings::default()).unwrap();
    append_all(&journal, ticks(1)).await;

    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let (_, segment) = list_segments(&dir).unwrap().pop().unwrap();
    assert_eq!(mode(&segment), 0o600);
    assert_eq!(mode(&dir.join(LOCK_FILE)), 0o600);
}

#[tokio::test]
async fn buffered_lines_reach_the_file_within_the_flush_window() {
    let root = tempfile::tempdir().unwrap();
    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    append_all(&journal, ticks(1)).await;
    let (_, path) = list_segments(root.path()).unwrap().pop().unwrap();

    tokio::time::sleep(FLUSH_EVERY * 3).await;

    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn closing_releases_the_lock_and_refuses_later_appends() {
    let root = tempfile::tempdir().unwrap();
    let first = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    append_all(&first, ticks(1)).await;

    first.close();

    let second = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    assert_eq!(second.event_count().await, 1);
    assert!(matches!(
        first.append(record(Event::Tick)).await,
        Err(EventJournalError::Storage(_))
    ));
}

#[tokio::test]
async fn a_failed_append_is_counted_and_the_next_one_retries() {
    let root = tempfile::tempdir().unwrap();
    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    assert_eq!(journal.failed_appends(), 0);
    // WHY a directory: segment files are created new, so one in the way of
    // the first segment makes starting it fail, as a full or read-only
    // disk would.
    let blocker = root.path().join(segment_name(0));
    std::fs::create_dir(&blocker).unwrap();

    assert!(journal.append(record(Event::Tick)).await.is_err());
    assert!(journal.append(record(Event::Tick)).await.is_err());
    assert_eq!(journal.failed_appends(), 2);
    assert_eq!(journal.event_count().await, 0, "no cursor was consumed");

    std::fs::remove_dir(&blocker).unwrap();
    let cursor = journal.append(record(Event::Tick)).await.unwrap();
    assert_eq!(cursor.value(), 0);
    assert_eq!(journal.failed_appends(), 2, "a success adds nothing");
}
