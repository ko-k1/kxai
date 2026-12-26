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
        message.starts_with(&format!(
            "another daemon (pid {}) already serves this project",
            std::process::id()
        )),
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

/// A record about `task` and `agent` in a segment before their creation, so a
/// lookup that returns it read a segment it did not need.
async fn plant_an_earlier_segment(root: &Path, task: TaskId, agent: AgentId) {
    let journal = FileEventJournal::open(root, EventJournalSettings::default()).unwrap();
    let mut planted = record(Event::TaskStarted(task));
    planted.agent_id = Some(agent);
    journal.append(planted).await.unwrap();
    journal.close();
}

#[tokio::test]
async fn a_task_whose_creation_left_the_cache_is_read_from_its_creation_segment_on() {
    let root = tempfile::tempdir().unwrap();
    let task = TaskId::new();
    let agent = AgentId::new();
    plant_an_earlier_segment(root.path(), task, agent).await;

    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    let kept = vec![
        record(Event::TaskCreated(task)),
        record(Event::AgentSpawned(agent)),
        record(Event::TaskStarted(task)),
    ];
    let ids: Vec<EventId> = kept.iter().map(|r| r.id).collect();
    append_all(&journal, kept).await;
    append_all(&journal, ticks(CACHE_RECORDS)).await;

    let history: Vec<EventId> = journal
        .events_for_task(task)
        .await
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(
        history,
        vec![ids[0], ids[2]],
        "only the segments from the creation on are read"
    );
    let agent_history: Vec<EventId> = journal
        .events_for_agent(agent)
        .await
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(
        agent_history,
        vec![ids[1]],
        "only the segments from the spawn on are read"
    );
}

#[tokio::test]
async fn a_task_from_before_a_restart_is_still_found_in_every_segment() {
    let root = tempfile::tempdir().unwrap();
    let task = TaskId::new();
    let agent = AgentId::new();
    {
        let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
        append_all(
            &journal,
            vec![
                record(Event::TaskCreated(task)),
                record(Event::AgentSpawned(agent)),
                record(Event::TaskStarted(task)),
            ],
        )
        .await;
        journal.close();
    }

    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    append_all(&journal, ticks(CACHE_RECORDS)).await;
    assert_eq!(journal.events_for_task(task).await.len(), 2);
    assert_eq!(journal.events_for_agent(agent).await.len(), 1);
    assert!(
        journal.events_for_task(TaskId::new()).await.is_empty(),
        "an unknown task has no records"
    );
}

#[tokio::test]
async fn starts_in_segments_retention_deleted_are_forgotten() {
    let root = tempfile::tempdir().unwrap();
    let settings = EventJournalSettings {
        max_bytes: 1,
        ..EventJournalSettings::default()
    };
    let journal = FileEventJournal::open(root.path(), settings).unwrap();
    let (old_task, old_agent) = (TaskId::new(), AgentId::new());
    append_all(
        &journal,
        vec![
            record(Event::TaskCreated(old_task)),
            record(Event::AgentSpawned(old_agent)),
        ],
    )
    .await;
    let chunk = "x".repeat(64 * 1024);
    let filler = (0..(SEGMENT_BYTES as usize / chunk.len() + 1)).map(|_| {
        record(Event::AIThinkToken {
            agent_id: old_agent,
            task_id: old_task,
            token: chunk.clone(),
        })
    });
    append_all(&journal, filler.collect()).await;
    let (new_task, new_agent) = (TaskId::new(), AgentId::new());
    append_all(
        &journal,
        vec![
            record(Event::TaskCreated(new_task)),
            record(Event::AgentSpawned(new_agent)),
        ],
    )
    .await;
    assert_eq!(
        segments(root.path()).len(),
        1,
        "the full segment was deleted"
    );

    let state = lock(&journal.state);
    assert!(!state.task_starts.contains_key(&old_task));
    assert!(!state.agent_starts.contains_key(&old_agent));
    assert!(state.task_starts.contains_key(&new_task));
    assert!(state.agent_starts.contains_key(&new_agent));
}

/// Appends one synthetic task's records: its creation, its agent, then 40
/// rounds of two reasoning chunks and one 1.5 KB message.
async fn append_synthetic_task(journal: &FileEventJournal, task: TaskId, agent: AgentId) {
    use koteli_shared::event::AgentMessageRole;
    append_all(
        journal,
        vec![
            record(Event::TaskCreated(task)),
            record(Event::AgentSpawned(agent)),
            record(Event::TaskStarted(task)),
        ],
    )
    .await;
    for _ in 0..40 {
        for _ in 0..2 {
            let chunk = record(Event::AIThinkToken {
                agent_id: agent,
                task_id: task,
                token: "a reasoning delta chunk".into(),
            });
            journal.append(chunk).await.unwrap();
        }
        let mut message = record(Event::AgentNodeMessage {
            id: agent,
            task_id: task,
            role: AgentMessageRole::Assistant,
            content: "x".repeat(1500),
        });
        message.agent_id = Some(agent);
        journal.append(message).await.unwrap();
    }
}

fn journal_bytes(dir: &Path) -> u64 {
    list_segments(dir)
        .unwrap()
        .iter()
        .map(|(_, path)| std::fs::metadata(path).map_or(0, |meta| meta.len()))
        .sum()
}

/// The measurement behind the
/// [design](../../../../docs/core/event-system.md#task-lookups-without-a-scan-design):
/// run with `cargo test -p koteli-infrastructure --release --lib
/// measure_lookups_on_a_full_journal -- --ignored --nocapture`; set
/// `MEASURE_DIR` to measure on a disk other than the temp directory's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "writes a 250 MiB journal and prints timings; run in release"]
async fn measure_lookups_on_a_full_journal() {
    use std::time::Instant;

    const FULL: u64 = 250 * 1024 * 1024;
    let base = std::env::var_os("MEASURE_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let root = tempfile::tempdir_in(base).unwrap();
    let journal = FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap();
    let oldest = (TaskId::new(), AgentId::new());
    append_synthetic_task(&journal, oldest.0, oldest.1).await;
    let target_at = FULL - 3 * SEGMENT_BYTES;
    while journal_bytes(root.path()) < target_at {
        append_synthetic_task(&journal, TaskId::new(), AgentId::new()).await;
    }
    let target = (TaskId::new(), AgentId::new());
    append_synthetic_task(&journal, target.0, target.1).await;
    while journal_bytes(root.path()) < FULL {
        append_synthetic_task(&journal, TaskId::new(), AgentId::new()).await;
    }
    let newest = (TaskId::new(), AgentId::new());
    append_synthetic_task(&journal, newest.0, newest.1).await;
    journal.sync().unwrap();
    println!(
        "journal: {} records, {} MiB, {} segments",
        journal.event_count().await,
        journal_bytes(root.path()) / 1024 / 1024,
        segments(root.path()).len()
    );

    for (name, task) in [
        ("created three segments before the newest", target.0),
        ("created first (every segment since)", oldest.0),
        ("in the cache", newest.0),
    ] {
        let started = Instant::now();
        let found = journal.events_for_task(task).await.len();
        println!(
            "events_for_task, {name}: {found} records in {:?}",
            started.elapsed()
        );
        assert_eq!(found, 122, "every record of the task");
    }
    let started = Instant::now();
    let found = journal.events_for_agent(target.1).await.len();
    println!(
        "events_for_agent, spawned three segments before the newest: {found} records in {:?}",
        started.elapsed()
    );
    assert_eq!(
        found, 121,
        "the spawn and every chunk and message of the agent"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_segment_read_leaves_the_async_thread_free() {
    // WHY a large segment: its read outlasts the timer below by far, so on
    // the runtime's only thread the timer could fire only after the read
    // ended. (Not a FIFO: making one needs a child process, whose fork holds
    // other tests' journal locks for a moment.)
    const LINES: u64 = 200_000;
    let root = tempfile::tempdir().unwrap();
    let mut segment = Vec::new();
    for cursor in 0..LINES {
        serde_json::to_writer(
            &mut segment,
            &LineOut {
                v: LINE_VERSION,
                cursor,
                record: &record(Event::Tick),
            },
        )
        .unwrap();
        segment.push(b'\n');
    }
    std::fs::write(root.path().join(segment_name(0)), segment).unwrap();
    let journal =
        Arc::new(FileEventJournal::open(root.path(), EventJournalSettings::default()).unwrap());
    append_all(&journal, ticks(CACHE_RECORDS)).await;

    let reader = journal.clone();
    let lookup = tokio::spawn(async move { reader.events_for_task(TaskId::new()).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        !lookup.is_finished(),
        "the timer fired only after the segment read ended"
    );
    assert!(lookup.await.unwrap().is_empty());
}

#[test]
fn a_lock_this_process_still_holds_through_a_fork_s_descriptor_is_taken_once_released() {
    let root = tempfile::tempdir().unwrap();
    let held = take_lock(root.path()).unwrap();
    // WHY a duplicate: it stands for the descriptor a forked child inherits
    // until its `exec` closes it, which keeps the `flock` held.
    let inherited = held.try_clone().unwrap();
    drop(held);
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(inherited);
    });

    let taken = take_lock(root.path());

    release.join().unwrap();
    assert!(taken.is_ok(), "{:?}", taken.err());
}

#[test]
fn a_lock_another_process_holds_fails_at_once() {
    let root = tempfile::tempdir().unwrap();
    let held = take_lock(root.path()).unwrap();
    // Another process's lock: the file names another pid.
    std::fs::write(root.path().join(LOCK_FILE), "999999999").unwrap();

    let started = std::time::Instant::now();
    let taken = take_lock(root.path());

    assert!(
        matches!(&taken, Err(FileEventJournalError::Locked { holder, .. }) if holder == "pid 999999999"),
        "{:?}",
        taken.as_ref().err()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    drop(held);
}
