//! A file-backed journal of chat `/undo` records: one JSON file per
//! undoable turn under `~/.koteli/runtime/<project-hash>/undo/`, so a daemon
//! restart keeps what takes a turn back.
//!
//! Like checkpoints, the files hold the earlier contents of the project's
//! files; they stay under the user's koteli home.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use koteli_shared::event::{ChangeType, FileChange};
use serde::{Deserialize, Serialize};

use crate::execution_store::{project_runtime_dir, sync_dir};

/// The directory inside a project's runtime directory that holds its undo
/// records.
pub const UNDO_DIR: &str = "undo";

/// The format version this build writes and reads.
const VERSION: u32 = 1;

const SUFFIX: &str = ".json";

/// One turn's undo record.
#[derive(Debug, Clone)]
pub struct UndoEntry {
    /// Its place in write order across the project; names its file.
    pub sequence: u64,
    pub conversation_id: String,
    pub turn_id: String,
    /// The project root the inverse applies to.
    pub root: PathBuf,
    /// The turn ran `run_coding_task`, whose merged change `/undo` keeps.
    pub delegated: bool,
    /// The changes that take the turn back.
    pub inverse: Vec<FileChange>,
    /// What `/undo` cannot take back, each said once (ADR-0025 Decision 3,
    /// I-098 S7).
    pub notes: Vec<String>,
    /// The date each file the inverse writes had, by its path there (T-511).
    pub dates: BTreeMap<String, SystemTime>,
    /// The directories the turn made, each before the one it lies in.
    pub made_dirs: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct StoredEntry {
    version: u32,
    conversation_id: String,
    turn_id: String,
    root: PathBuf,
    delegated: bool,
    inverse: Vec<StoredChange>,
    /// WHY optional within version 1: an older daemon ignores the field, and
    /// a record without it loads with none (I-098 S7, the user's choice).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
    /// Nanoseconds since 1970 by path, optional as `notes` is (T-511).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dates: BTreeMap<String, i64>,
    /// Optional as `notes` is (T-511).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    made_dirs: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct StoredChange {
    path: String,
    #[serde(default)]
    old_hash: Option<String>,
    change_type: ChangeType,
    /// The content the change writes, base64.
    content: String,
}

/// Undo records stored as files in one directory.
pub struct FileUndoJournal {
    root: PathBuf,
}

impl FileUndoJournal {
    /// A journal keeping its files directly in `root`, created on first save.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The journal for `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(UNDO_DIR))
    }

    /// Where this journal keeps its files.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, sequence: u64) -> PathBuf {
        self.root.join(file_name(sequence))
    }

    /// Writes `entry`, replacing any record with its sequence.
    pub async fn save(&self, entry: &UndoEntry) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&encode(entry)).map_err(std::io::Error::other)?;
        tokio::fs::create_dir_all(&self.root).await?;
        // INVARIANT: the final name only ever points at a complete, synced
        // file, so a crash mid-save leaves no half record to load.
        let temporary = self.root.join(format!(".{}.tmp", entry.sequence));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        if let Err(error) = tokio::fs::rename(&temporary, self.path(entry.sequence)).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        sync_dir(&self.root).await
    }

    /// Deletes the record `sequence`; a missing one is already gone.
    pub async fn remove(&self, sequence: u64) -> std::io::Result<()> {
        match tokio::fs::remove_file(self.path(sequence)).await {
            Ok(()) => sync_dir(&self.root).await,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Every readable record, oldest first.
    ///
    /// WHY skip rather than fail: a record that does not parse, or that a
    /// newer koteli wrote, must not stop the daemon or the other records;
    /// it is left in place, untouched, with a warning.
    pub async fn load(&self) -> Vec<UndoEntry> {
        let mut entries = Vec::new();
        let mut listing = match tokio::fs::read_dir(&self.root).await {
            Ok(listing) => listing,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return entries,
            Err(error) => {
                tracing::warn!(path = %self.root.display(), %error, "cannot list undo records");
                return entries;
            }
        };
        loop {
            let entry = match listing.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(error) => {
                    tracing::warn!(path = %self.root.display(), %error, "cannot list undo records");
                    break;
                }
            };
            // WHY: temporaries start with '.' and are never records.
            let Some(sequence) = parse_file_name(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            let path = entry.path();
            let decoded = match tokio::fs::read(&path).await {
                Ok(bytes) => decode(sequence, &bytes),
                Err(error) => Err(error.to_string()),
            };
            match decoded {
                Ok(record) => entries.push(record),
                Err(reason) => {
                    tracing::warn!(path = %path.display(), %reason, "skipping an undo record");
                }
            }
        }
        entries.sort_by_key(|entry| entry.sequence);
        entries
    }
}

fn encode(entry: &UndoEntry) -> StoredEntry {
    StoredEntry {
        version: VERSION,
        conversation_id: entry.conversation_id.clone(),
        turn_id: entry.turn_id.clone(),
        root: entry.root.clone(),
        delegated: entry.delegated,
        inverse: entry
            .inverse
            .iter()
            .map(|change| StoredChange {
                path: change.path.clone(),
                old_hash: change.old_hash.clone(),
                change_type: change.change_type,
                content: STANDARD.encode(&change.new_content),
            })
            .collect(),
        notes: entry.notes.clone(),
        dates: entry
            .dates
            .iter()
            .filter_map(|(path, date)| Some((path.clone(), to_nanos(*date)?)))
            .collect(),
        made_dirs: entry
            .made_dirs
            .iter()
            .map(|dir| dir.to_string_lossy().replace('\\', "/"))
            .collect(),
    }
}

/// `date` as nanoseconds since 1970; `None` beyond the years 1677 to 2262.
fn to_nanos(date: SystemTime) -> Option<i64> {
    match date.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_nanos()).ok(),
        Err(earlier) => i64::try_from(earlier.duration().as_nanos())
            .ok()
            .map(|nanos| -nanos),
    }
}

fn from_nanos(nanos: i64) -> Option<SystemTime> {
    let span = Duration::from_nanos(nanos.unsigned_abs());
    if nanos < 0 {
        UNIX_EPOCH.checked_sub(span)
    } else {
        UNIX_EPOCH.checked_add(span)
    }
}

fn decode(sequence: u64, bytes: &[u8]) -> Result<UndoEntry, String> {
    let stored: StoredEntry = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if stored.version != VERSION {
        return Err(format!(
            "format version {} is not {VERSION}",
            stored.version
        ));
    }
    let inverse = stored
        .inverse
        .into_iter()
        .map(|change| {
            Ok(FileChange {
                new_content: STANDARD
                    .decode(&change.content)
                    .map_err(|error| format!("{}: {error}", change.path))?,
                path: change.path,
                old_hash: change.old_hash,
                change_type: change.change_type,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(UndoEntry {
        sequence,
        conversation_id: stored.conversation_id,
        turn_id: stored.turn_id,
        root: stored.root,
        delegated: stored.delegated,
        inverse,
        notes: stored.notes,
        dates: stored
            .dates
            .into_iter()
            .filter_map(|(path, nanos)| Some((path, from_nanos(nanos)?)))
            .collect(),
        made_dirs: stored.made_dirs.into_iter().map(PathBuf::from).collect(),
    })
}

/// Zero-padded, so names sort in write order.
fn file_name(sequence: u64) -> String {
    format!("{sequence:020}{SUFFIX}")
}

fn parse_file_name(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(SUFFIX)?;
    if stem.len() != 20 || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry as comparable data: its sequence and stored form.
    fn seen(entries: &[UndoEntry]) -> Vec<(u64, serde_json::Value)> {
        entries
            .iter()
            .map(|entry| (entry.sequence, serde_json::to_value(encode(entry)).unwrap()))
            .collect()
    }

    fn entry(sequence: u64, turn: &str) -> UndoEntry {
        UndoEntry {
            sequence,
            conversation_id: "c".into(),
            turn_id: turn.into(),
            root: PathBuf::from("/project"),
            delegated: sequence.is_multiple_of(2),
            inverse: vec![
                FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: Some("abc".into()),
                    new_content: vec![0, 159, 146, 150, b'\n'],
                    change_type: ChangeType::Modify,
                },
                FileChange {
                    path: "made.md".into(),
                    old_hash: Some("def".into()),
                    new_content: Vec::new(),
                    change_type: ChangeType::Delete,
                },
            ],
            notes: Vec::new(),
            dates: BTreeMap::new(),
            made_dirs: Vec::new(),
        }
    }

    #[tokio::test]
    async fn records_round_trip_in_write_order_and_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        let journal = FileUndoJournal::new(directory.path().join("undo"));
        assert!(journal.load().await.is_empty(), "no directory yet");
        for (sequence, turn) in [(10, "t10"), (2, "t2"), (9, "t9")] {
            journal.save(&entry(sequence, turn)).await.unwrap();
        }

        let loaded = journal.load().await;
        assert_eq!(
            seen(&loaded),
            seen(&[entry(2, "t2"), entry(9, "t9"), entry(10, "t10")])
        );

        journal.remove(9).await.unwrap();
        journal.remove(9).await.unwrap();
        let left: Vec<u64> = journal.load().await.iter().map(|e| e.sequence).collect();
        assert_eq!(left, [2, 10]);
        let mut names: Vec<String> = std::fs::read_dir(journal.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["00000000000000000002.json", "00000000000000000010.json"]
        );
    }

    #[tokio::test]
    async fn a_record_that_does_not_parse_or_is_newer_is_skipped_and_kept() {
        let directory = tempfile::tempdir().unwrap();
        let journal = FileUndoJournal::new(directory.path());
        journal.save(&entry(1, "t1")).await.unwrap();
        let corrupt = directory.path().join(file_name(2));
        std::fs::write(&corrupt, b"{not json").unwrap();
        let mut newer = serde_json::to_value(encode(&entry(3, "t3"))).unwrap();
        newer["version"] = 2.into();
        let newer_path = directory.path().join(file_name(3));
        std::fs::write(&newer_path, serde_json::to_vec(&newer).unwrap()).unwrap();
        std::fs::write(directory.path().join(".4.tmp"), b"half").unwrap();
        std::fs::write(directory.path().join("notes.json"), b"{}").unwrap();

        assert_eq!(seen(&journal.load().await), seen(&[entry(1, "t1")]));
        assert!(corrupt.exists() && newer_path.exists());
    }

    /// I-098 S7: a record's notes round-trip as an optional field, and a
    /// record written before them loads with none.
    #[tokio::test]
    async fn notes_are_kept_and_a_record_without_them_loads() {
        let directory = tempfile::tempdir().unwrap();
        let journal = FileUndoJournal::new(directory.path());
        let mut noted = entry(1, "t1");
        noted.notes = vec!["what a command changed: git was not on the PATH".into()];
        journal.save(&noted).await.unwrap();
        let mut older = serde_json::to_value(encode(&entry(2, "t2"))).unwrap();
        assert!(older.get("notes").is_none(), "no field when there are none");
        older.as_object_mut().unwrap().remove("notes");
        std::fs::write(
            directory.path().join(file_name(2)),
            serde_json::to_vec(&older).unwrap(),
        )
        .unwrap();

        let loaded = journal.load().await;
        assert_eq!(loaded[0].notes, noted.notes);
        assert!(loaded[1].notes.is_empty());
        let wire = serde_json::to_value(encode(&noted)).unwrap();
        assert_eq!(wire["version"], 1, "still format version 1");
        assert_eq!(
            wire["notes"],
            serde_json::json!(["what a command changed: git was not on the PATH"])
        );
    }

    /// T-511: dates and made directories round-trip as optional fields of
    /// version 1, to the nanosecond; a record without them has none (the
    /// pinned form below).
    #[tokio::test]
    async fn dates_and_made_directories_are_kept_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let journal = FileUndoJournal::new(directory.path());
        let mut dated = entry(1, "t1");
        dated.dates = BTreeMap::from([
            (
                "new.txt".into(),
                UNIX_EPOCH + Duration::new(1_700_000_000, 5),
            ),
            ("old.txt".into(), UNIX_EPOCH - Duration::from_secs(1)),
        ]);
        dated.made_dirs = vec!["2026/may".into(), "2026".into()];
        journal.save(&dated).await.unwrap();
        journal.save(&entry(2, "t2")).await.unwrap();

        let loaded = journal.load().await;
        assert_eq!(loaded[0].dates, dated.dates);
        assert_eq!(loaded[0].made_dirs, dated.made_dirs);
        assert!(loaded[1].dates.is_empty() && loaded[1].made_dirs.is_empty());
        let wire = serde_json::to_value(encode(&dated)).unwrap();
        assert_eq!(wire["version"], 1, "still format version 1");
        assert_eq!(
            wire["dates"],
            serde_json::json!({"new.txt": 1_700_000_000_000_000_005_i64, "old.txt": -1_000_000_000})
        );
        assert_eq!(wire["made_dirs"], serde_json::json!(["2026/may", "2026"]));
        let beyond = UNIX_EPOCH + Duration::from_secs(u64::from(u32::MAX) * 4);
        assert_eq!(to_nanos(beyond), None);
    }

    #[test]
    fn the_stored_form_pins_its_field_names() {
        let wire = serde_json::to_value(encode(&entry(1, "t1"))).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "version": 1,
                "conversation_id": "c",
                "turn_id": "t1",
                "root": "/project",
                "delegated": false,
                "inverse": [
                    {"path": "src/lib.rs", "old_hash": "abc", "change_type": "Modify", "content": "AJ+Slgo="},
                    {"path": "made.md", "old_hash": "def", "change_type": "Delete", "content": ""}
                ]
            })
        );
    }
}
