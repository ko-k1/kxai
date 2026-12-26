//! A file-backed [`EventJournal`]: JSON Lines segments under
//! `~/.koteli/runtime/<project-hash>/events/`, with memory as a cache of the
//! newest records ([durable journal](../../../docs/core/event-system.md#durable-journal-design)).
//!
//! Each line is `{"v":1,"cursor":<u64>,"record":<EventRecord>}`. Files are
//! named `events-<first cursor>.jsonl`; a new one starts at open, at 8 MiB,
//! and at local midnight. Writes are buffered and synced at most every
//! 200 ms, so a crash loses at most that window.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use chrono::{DateTime, Local, NaiveDate, Utc};
use koteli_core::event::{EventCursor, EventJournal, EventJournalError, EventReplay};
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, EventId, TaskId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::warn;

use crate::execution_store::project_runtime_dir;

/// The directory inside a project's runtime directory that holds events.
pub const EVENTS_DIR: &str = "events";
/// The lock file that keeps a second daemon from writing the same journal.
pub const LOCK_FILE: &str = "journal.lock";
/// How long a lock this process still holds through a fork is waited for.
const LOCK_RETRY_WINDOW: Duration = Duration::from_secs(2);
/// How often it is tried in that window.
const LOCK_RETRY_EVERY: Duration = Duration::from_millis(50);
/// The version written on every line.
pub const LINE_VERSION: u32 = 1;

const SEGMENT_PREFIX: &str = "events-";
const SEGMENT_SUFFIX: &str = ".jsonl";
/// A segment past this many bytes is closed and a new one started.
const SEGMENT_BYTES: u64 = 8 * 1024 * 1024;
/// How many of the newest records memory keeps.
const CACHE_RECORDS: usize = 4096;
/// The most records one replay from the segments returns.
pub const REPLAY_CHUNK: usize = 4096;
/// How often buffered lines are flushed and synced.
const FLUSH_EVERY: Duration = Duration::from_millis(200);

/// How long and how much the journal keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventJournalSettings {
    /// Segments older than this are deleted.
    pub max_age: Duration,
    /// Past this many bytes in all segments, the oldest are deleted.
    pub max_bytes: u64,
}

impl Default for EventJournalSettings {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(7 * 24 * 60 * 60),
            max_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Why the journal could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum FileEventJournalError {
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("another daemon ({holder}) already serves this project: it holds {path}")]
    Locked { path: PathBuf, holder: String },
}

#[derive(Serialize)]
struct LineOut<'a> {
    v: u32,
    cursor: u64,
    record: &'a EventRecord,
}

#[derive(Deserialize)]
struct LineIn {
    cursor: u64,
    record: Value,
}

struct Segment {
    first: u64,
    path: PathBuf,
    file: BufWriter<File>,
    bytes: u64,
    day: NaiveDate,
    dirty: bool,
}

impl Segment {
    fn sync(&mut self) -> std::io::Result<()> {
        if self.dirty {
            self.file.flush()?;
            self.file.get_ref().sync_data()?;
            self.dirty = false;
        }
        Ok(())
    }
}

struct State {
    writer: Option<Segment>,
    cache: VecDeque<(u64, EventRecord)>,
    next_cursor: u64,
    /// The first cursor any segment still holds.
    oldest_cursor: u64,
    /// The cursor of each task's `TaskCreated` appended since open.
    task_starts: HashMap<TaskId, u64>,
    /// The cursor of each agent's `AgentSpawned` appended since open.
    agent_starts: HashMap<AgentId, u64>,
}

impl State {
    /// The cursor of the oldest record the cache holds.
    fn cache_front(&self) -> u64 {
        self.cache.front().map_or(self.next_cursor, |(c, _)| *c)
    }

    /// Forget the starts retention deleted.
    ///
    /// WHY: a start before the oldest kept segment tells a lookup nothing a
    /// read of every segment would not, and dropping it bounds the maps by
    /// retention.
    fn forget_deleted_starts(&mut self) {
        let oldest = self.oldest_cursor;
        self.task_starts.retain(|_, cursor| *cursor >= oldest);
        self.agent_starts.retain(|_, cursor| *cursor >= oldest);
    }
}

/// Where a lookup's records are.
enum Lookup {
    /// The cache holds every record the lookup returns.
    Cache(Vec<EventRecord>),
    /// The segments from the one holding this cursor on, or every segment.
    Segments(Option<u64>),
}

/// Events kept in segment files, with the newest cached in memory.
pub struct FileEventJournal {
    dir: PathBuf,
    settings: EventJournalSettings,
    state: Arc<Mutex<State>>,
    dropped: AtomicU64,
    flusher: tokio::task::JoinHandle<()>,
    /// Set by [`FileEventJournal::close`]; later appends fail.
    closed: AtomicBool,
    // WHY kept: the lock holds for as long as the file stays open.
    lock_file: Mutex<Option<File>>,
}

impl FileEventJournal {
    /// The journal directory for `project_root` inside `koteli_home`.
    pub fn dir_for_project(koteli_home: &Path, project_root: &Path) -> PathBuf {
        project_runtime_dir(koteli_home, project_root).join(EVENTS_DIR)
    }

    /// Open (or create) the journal in `dir`: take its lock, delete what
    /// retention no longer keeps, drop a torn last line, and continue from
    /// the cursor after the last record. Must run inside a Tokio runtime.
    pub fn open(
        dir: impl Into<PathBuf>,
        settings: EventJournalSettings,
    ) -> Result<Self, FileEventJournalError> {
        let dir = dir.into();
        create_private_dir(&dir)?;
        let lock = take_lock(&dir)?;
        let mut segments = list_segments(&dir)?;
        prune(&mut segments, settings, None);
        let next_cursor = match segments.last() {
            Some(newest) => recover(newest)?,
            None => 0,
        };
        let oldest_cursor = segments.first().map_or(next_cursor, |(first, _)| *first);
        let state = Arc::new(Mutex::new(State {
            writer: None,
            cache: VecDeque::with_capacity(CACHE_RECORDS),
            next_cursor,
            oldest_cursor,
            task_starts: HashMap::new(),
            agent_starts: HashMap::new(),
        }));
        let flusher = tokio::spawn(flush_periodically(Arc::downgrade(&state)));
        Ok(Self {
            dir,
            settings,
            state,
            dropped: AtomicU64::new(0),
            flusher,
            closed: AtomicBool::new(false),
            lock_file: Mutex::new(Some(lock)),
        })
    }

    /// Where the segments are kept.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// How many appends failed to reach the file since open.
    pub fn failed_appends(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Sync what is buffered, stop writing, and release the lock, so the
    /// next daemon on this project can open the journal. Appends after it
    /// fail.
    ///
    /// WHY explicit: tasks still holding the event bus can outlive a
    /// daemon's shutdown inside one process, and must not write to files a
    /// new journal owns.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        {
            let mut state = lock(&self.state);
            if let Some(mut segment) = state.writer.take()
                && let Err(error) = segment.sync()
            {
                warn!(segment = %segment.path.display(), %error, "syncing the event journal at close failed");
            }
        }
        self.flusher.abort();
        self.lock_file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }

    /// Flush and sync what is buffered.
    pub fn sync(&self) -> std::io::Result<()> {
        match &mut lock(&self.state).writer {
            Some(segment) => segment.sync(),
            None => Ok(()),
        }
    }

    fn start_segment(&self, state: &mut State) -> Result<(), String> {
        if let Some(mut old) = state.writer.take()
            && let Err(error) = old.sync()
        {
            warn!(segment = %old.path.display(), %error, "closing an event segment failed to sync");
        }
        let path = self.dir.join(segment_name(state.next_cursor));
        let file = create_private_file(&path).map_err(|error| error.to_string())?;
        state.writer = Some(Segment {
            first: state.next_cursor,
            path,
            file: BufWriter::new(file),
            bytes: 0,
            day: Local::now().date_naive(),
            dirty: false,
        });
        let current = state.writer.as_ref().map(|segment| segment.first);
        match list_segments(&self.dir) {
            Ok(mut segments) => {
                prune(&mut segments, self.settings, current);
                if let Some((first, _)) = segments.first() {
                    state.oldest_cursor = *first;
                }
                state.forget_deleted_starts();
            }
            Err(error) => warn!(%error, "listing event segments for retention failed"),
        }
        Ok(())
    }

    /// Paths of every segment, after flushing what is buffered.
    fn readable_segments(&self) -> Vec<(u64, PathBuf)> {
        if let Err(error) = self.sync() {
            warn!(%error, "flushing the event segment before a read failed");
        }
        list_segments(&self.dir).unwrap_or_else(|error| {
            warn!(%error, "listing event segments failed");
            Vec::new()
        })
    }

    /// Where the records `keep` accepts are, given the cursor `start` finds
    /// their owner started at, when this journal appended it.
    fn locate(
        &self,
        start: impl Fn(&State) -> Option<u64>,
        keep: impl Fn(&EventRecord) -> bool,
    ) -> Lookup {
        let state = lock(&self.state);
        let start = start(&state);
        // WHY the start: cursors only grow, so a cache that holds the
        // owner's first record holds every later record of it.
        let from_cache = match start {
            Some(cursor) => cursor >= state.cache_front(),
            None => Self::cache_covers_all(&state),
        };
        if !from_cache {
            return Lookup::Segments(start);
        }
        Lookup::Cache(
            state
                .cache
                .iter()
                .filter(|(_, record)| keep(record))
                .map(|(_, record)| record.clone())
                .collect(),
        )
    }

    /// Every record that `keep` accepts in the segments from the one holding
    /// `from` on (every segment without it), oldest first.
    ///
    /// WHY a blocking thread: a read at the retention cap takes about a
    /// second ([design](../../../docs/core/event-system.md#task-lookups-without-a-scan-design)),
    /// which must not hold one of the runtime's async workers.
    async fn read_segments(
        &self,
        from: Option<u64>,
        keep: impl Fn(&EventRecord) -> bool + Send + 'static,
    ) -> Vec<EventRecord> {
        let mut segments = self.readable_segments();
        if let Some(from) = from {
            let first = segments
                .iter()
                .rposition(|(segment_first, _)| *segment_first <= from)
                .unwrap_or(0);
            segments.drain(..first);
        }
        let read = tokio::task::spawn_blocking(move || {
            let mut records = Vec::new();
            for (_, path) in segments {
                for_each_line(&path, |_, record| {
                    if keep(&record) {
                        records.push(record);
                    }
                    true
                });
            }
            records
        });
        match read.await {
            Ok(records) => records,
            Err(error) => {
                // WHY no retry: the read only panics on a bug, which a
                // second read would hit again; the lookup is observation.
                warn!(dir = %self.dir.display(), %error, "reading event segments failed");
                Vec::new()
            }
        }
    }

    /// Whether the cache holds every record any segment still keeps.
    fn cache_covers_all(state: &State) -> bool {
        state
            .cache
            .front()
            .is_none_or(|(first, _)| *first <= state.oldest_cursor)
    }
}

impl Drop for FileEventJournal {
    fn drop(&mut self) {
        self.flusher.abort();
        if let Err(error) = self.sync() {
            warn!(%error, "syncing the event journal at shutdown failed");
        }
    }
}

#[async_trait]
impl EventJournal for FileEventJournal {
    async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(EventJournalError::Storage(
                "the event journal is closed".into(),
            ));
        }
        let mut state = lock(&self.state);
        let today = Local::now().date_naive();
        let rotate = state
            .writer
            .as_ref()
            .is_none_or(|segment| segment.bytes >= SEGMENT_BYTES || segment.day != today);
        if rotate && let Err(error) = self.start_segment(&mut state) {
            return Err(self.failed(format!("starting an event segment: {error}")));
        }
        let cursor = state.next_cursor;
        let mut line = serde_json::to_vec(&LineOut {
            v: LINE_VERSION,
            cursor,
            record: &record,
        })
        .map_err(|error| self.failed(format!("encoding an event: {error}")))?;
        line.push(b'\n');
        let Some(segment) = state.writer.as_mut() else {
            return Err(self.failed("no event segment is open".into()));
        };
        if let Err(error) = segment.file.write_all(&line) {
            // WHY drop the writer: a partial write leaves the buffer in an
            // unknown state; the next append starts a fresh segment at the
            // same cursor, which this one did not consume.
            state.writer = None;
            return Err(self.failed(format!("writing an event: {error}")));
        }
        segment.bytes = segment.bytes.saturating_add(line.len() as u64);
        segment.dirty = true;
        state.next_cursor = cursor.saturating_add(1);
        // INVARIANT: set under the same lock as the cursor, so a lookup never
        // sees a start whose record is in neither a segment nor the cache.
        match record.event {
            Event::TaskCreated(task) => {
                state.task_starts.entry(task).or_insert(cursor);
            }
            Event::AgentSpawned(agent) => {
                state.agent_starts.entry(agent).or_insert(cursor);
            }
            _ => {}
        }
        state.cache.push_back((cursor, record));
        while state.cache.len() > CACHE_RECORDS {
            state.cache.pop_front();
        }
        Ok(EventCursor::new(cursor))
    }

    async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError> {
        let requested = cursor.value();
        let (next_cursor, cache_front, oldest) = {
            let state = lock(&self.state);
            if requested > state.next_cursor {
                return Err(EventJournalError::CursorAhead {
                    requested,
                    next_cursor: state.next_cursor,
                });
            }
            let cache_front = state.cache.front().map_or(state.next_cursor, |(c, _)| *c);
            if requested >= cache_front {
                return Ok(EventReplay {
                    records: state
                        .cache
                        .iter()
                        .filter(|(c, _)| *c >= requested)
                        .map(|(_, record)| record.clone())
                        .collect(),
                    next_cursor: EventCursor::new(state.next_cursor),
                });
            }
            (state.next_cursor, cache_front, state.oldest_cursor)
        };
        if requested < oldest {
            return Err(EventJournalError::HistoryGap {
                requested,
                oldest_available: oldest,
            });
        }
        let segments = self.readable_segments();
        let start = segments
            .iter()
            .rposition(|(first, _)| *first <= requested)
            .unwrap_or(0);
        let mut records = Vec::new();
        let mut expected = requested;
        let mut gap_at = None;
        'segments: for (_, path) in &segments[start..] {
            let mut stop = false;
            for_each_line(path, |line_cursor, record| {
                if line_cursor < expected {
                    return true;
                }
                if line_cursor > expected {
                    gap_at = Some(line_cursor);
                    stop = true;
                    return false;
                }
                records.push(record);
                expected += 1;
                if records.len() >= REPLAY_CHUNK || expected >= next_cursor {
                    stop = true;
                    return false;
                }
                true
            });
            if stop {
                break 'segments;
            }
        }
        if records.is_empty() {
            // WHY a gap: the cursor's line never reached the file (a failed
            // write) and memory no longer holds it.
            return Err(EventJournalError::HistoryGap {
                requested,
                oldest_available: gap_at.unwrap_or(cache_front),
            });
        }
        Ok(EventReplay {
            records,
            next_cursor: EventCursor::new(expected),
        })
    }

    async fn oldest_cursor(&self) -> EventCursor {
        let state = lock(&self.state);
        let cache_front = state.cache.front().map_or(state.next_cursor, |(c, _)| *c);
        EventCursor::new(state.oldest_cursor.min(cache_front))
    }

    async fn event_count(&self) -> u64 {
        lock(&self.state).next_cursor
    }

    async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord> {
        let related = move |record: &EventRecord| record.event.task_id() == Some(task_id);
        match self.locate(|state| state.task_starts.get(&task_id).copied(), related) {
            Lookup::Cache(records) => records,
            Lookup::Segments(from) => self.read_segments(from, related).await,
        }
    }

    async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
        let related = move |record: &EventRecord| {
            record.agent_id == Some(agent_id) || record.event.agent_id() == Some(agent_id)
        };
        match self.locate(|state| state.agent_starts.get(&agent_id).copied(), related) {
            Lookup::Cache(records) => records,
            Lookup::Segments(from) => self.read_segments(from, related).await,
        }
    }
}

impl FileEventJournal {
    fn failed(&self, reason: String) -> EventJournalError {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        warn!(dir = %self.dir.display(), %reason, "an event was not journaled");
        EventJournalError::Storage(reason)
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // WHY recover: the state is plain values, and one panicking writer
    // must not stop every later event.
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn flush_periodically(state: Weak<Mutex<State>>) {
    loop {
        tokio::time::sleep(FLUSH_EVERY).await;
        let Some(state) = state.upgrade() else {
            return;
        };
        let mut state = lock(&state);
        if let Some(segment) = &mut state.writer
            && let Err(error) = segment.sync()
        {
            warn!(segment = %segment.path.display(), %error, "syncing the event segment failed");
        }
    }
}

fn segment_name(first: u64) -> String {
    format!("{SEGMENT_PREFIX}{first:020}{SEGMENT_SUFFIX}")
}

/// Every segment in `dir`, by first cursor.
fn list_segments(dir: &Path) -> Result<Vec<(u64, PathBuf)>, FileEventJournalError> {
    let entries = std::fs::read_dir(dir).map_err(|source| FileEventJournalError::Io {
        action: "listing",
        path: dir.to_path_buf(),
        source,
    })?;
    let mut segments: Vec<(u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let first = name
                .strip_prefix(SEGMENT_PREFIX)?
                .strip_suffix(SEGMENT_SUFFIX)?
                .parse()
                .ok()?;
            Some((first, entry.path()))
        })
        .collect();
    segments.sort();
    Ok(segments)
}

/// Delete the oldest segments past `settings`, never `keep` (the one being
/// written) or the newest.
fn prune(segments: &mut Vec<(u64, PathBuf)>, settings: EventJournalSettings, keep: Option<u64>) {
    let now = SystemTime::now();
    let sizes: Vec<u64> = segments
        .iter()
        .map(|(_, path)| std::fs::metadata(path).map_or(0, |meta| meta.len()))
        .collect();
    let mut total: u64 = sizes.iter().sum();
    let mut removed = 0;
    for (index, (first, path)) in segments.iter().enumerate() {
        if index + 1 == segments.len() || Some(*first) == keep {
            break;
        }
        let too_old = std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > settings.max_age);
        if !too_old && total <= settings.max_bytes {
            break;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {
                total = total.saturating_sub(sizes[index]);
                removed += 1;
            }
            Err(error) => {
                warn!(segment = %path.display(), %error, "deleting an old event segment failed");
                break;
            }
        }
    }
    segments.drain(..removed);
}

/// The cursor after the last complete record of `segment`, dropping a torn
/// last line; an empty segment is deleted and gives its first cursor.
fn recover((first, path): &(u64, PathBuf)) -> Result<u64, FileEventJournalError> {
    let io = |action, source| FileEventJournalError::Io {
        action,
        path: path.clone(),
        source,
    };
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|source| io("opening", source))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| io("reading", source))?;
    let complete = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    if complete < bytes.len() {
        warn!(segment = %path.display(), dropped = bytes.len() - complete, "dropping a torn last event line");
        file.set_len(complete as u64)
            .and_then(|()| file.seek(SeekFrom::End(0)).map(|_| ()))
            .map_err(|source| io("truncating", source))?;
    }
    let last = bytes[..complete]
        .split(|byte| *byte == b'\n')
        .rev()
        .find_map(|line| serde_json::from_slice::<LineIn>(line).ok())
        .map(|line| line.cursor);
    match last {
        Some(cursor) => Ok(cursor.saturating_add(1)),
        None => {
            drop(file);
            std::fs::remove_file(path).map_err(|source| io("deleting", source))?;
            Ok(*first)
        }
    }
}

/// Call `visit` with each line's cursor and record until it returns false.
/// A line that does not parse is skipped; a record whose event this daemon
/// cannot decode is given as `Tick` with its id and time, so cursors stay
/// contiguous.
fn for_each_line(path: &Path, mut visit: impl FnMut(u64, EventRecord) -> bool) {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            warn!(segment = %path.display(), %error, "opening an event segment failed");
            return;
        }
    };
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(parsed) = serde_json::from_str::<LineIn>(&line) else {
            continue;
        };
        if !visit(parsed.cursor, decode_record(parsed.record)) {
            return;
        }
    }
}

fn decode_record(value: Value) -> EventRecord {
    if let Ok(record) = serde_json::from_value::<EventRecord>(value.clone()) {
        return record;
    }
    let id = value
        .get("id")
        .cloned()
        .and_then(|id| serde_json::from_value::<EventId>(id).ok())
        .unwrap_or_default();
    let timestamp = value
        .get("timestamp")
        .cloned()
        .and_then(|time| serde_json::from_value::<DateTime<Utc>>(time).ok())
        .unwrap_or_else(Utc::now);
    EventRecord {
        id,
        timestamp,
        agent_id: None,
        event: Event::Tick,
        reasoning: None,
        parent_id: None,
    }
}

fn take_lock(dir: &Path) -> Result<File, FileEventJournalError> {
    let path = dir.join(LOCK_FILE);
    let mut file = private_options()
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|source| FileEventJournalError::Io {
            action: "opening",
            path: path.clone(),
            source,
        })?;
    // WHY retried when the holder is this process: a child forked from it
    // (a check, a test's `git`) holds the inherited descriptor, and so the
    // `flock`, until its `exec` closes it; a journal this process just
    // closed is then still locked for a moment. Another process's lock is
    // refused at once.
    let deadline = std::time::Instant::now() + LOCK_RETRY_WINDOW;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                let mut holder = String::new();
                let _ = file.seek(SeekFrom::Start(0));
                let _ = file.read_to_string(&mut holder);
                let ours = holder.trim() == std::process::id().to_string();
                if ours && std::time::Instant::now() < deadline {
                    std::thread::sleep(LOCK_RETRY_EVERY);
                    continue;
                }
                let holder = match holder.trim() {
                    "" => "unknown process".to_owned(),
                    pid => format!("pid {pid}"),
                };
                return Err(FileEventJournalError::Locked { path, holder });
            }
            Err(std::fs::TryLockError::Error(source)) => {
                return Err(FileEventJournalError::Io {
                    action: "locking",
                    path,
                    source,
                });
            }
        }
    }
    let written = file
        .set_len(0)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .and_then(|()| writeln!(file, "{}", std::process::id()))
        .and_then(|()| file.flush());
    if let Err(error) = written {
        warn!(lock = %path.display(), %error, "writing the journal lock holder failed");
    }
    Ok(file)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn create_private_file(path: &Path) -> std::io::Result<File> {
    let mut options = private_options();
    options.create(false).create_new(true).append(true);
    options.open(path)
}

fn create_private_dir(dir: &Path) -> Result<(), FileEventJournalError> {
    let io = |action, source| FileEventJournalError::Io {
        action,
        path: dir.to_path_buf(),
        source,
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|source| io("creating", source))?;
        // WHY again: an existing directory keeps the mode it was made with.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|source| io("restricting", source))?;
    }
    #[cfg(not(unix))]
    builder
        .create(dir)
        .map_err(|source| io("creating", source))?;
    Ok(())
}

#[cfg(test)]
mod tests;
