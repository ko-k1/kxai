//! The project memory on disk (I-054 S2): one JSON line per item in
//! `~/.koteli/runtime/<project-hash>/memory.jsonl`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::memory::{
    MEMORY_MAX_ITEMS, MEMORY_VERSION, MemoryError, MemoryItem, MemoryStatus, MemoryStore, is_stale,
    supersede,
};
use koteli_shared::id::SnapshotId;
use tokio::sync::Mutex;
use tracing::warn;

use crate::execution_store::project_runtime_dir;

/// The memory file's name in a project's runtime directory.
pub const MEMORY_FILE: &str = "memory.jsonl";

/// A project's memory as a JSON Lines file, rewritten whole on each record.
///
/// WHY rewritten whole: a record may supersede earlier items, and the file
/// holds at most [`MEMORY_MAX_ITEMS`] lines, so a durable rewrite (temp file,
/// sync, rename) costs little and never leaves a half-written line.
pub struct FileMemoryStore {
    path: PathBuf,
    /// One writer at a time within this daemon.
    writing: Mutex<()>,
}

impl FileMemoryStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            writing: Mutex::new(()),
        }
    }

    /// The memory of `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(MEMORY_FILE))
    }

    /// Where the memory is kept.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every readable item in file order (oldest first); a line of another
    /// version, with unknown fields, or torn is skipped and logged, never
    /// dropped from the file by reading.
    async fn read_all(&self) -> Result<Vec<MemoryItem>, MemoryError> {
        let text = match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(MemoryError::Read(format!(
                    "{}: {error}",
                    self.path.display()
                )));
            }
        };
        let mut items = Vec::new();
        for (number, line) in text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            match serde_json::from_str::<MemoryItem>(line) {
                Ok(item) if item.memory_version == MEMORY_VERSION => items.push(item),
                Ok(item) => warn!(
                    line = number + 1,
                    version = item.memory_version,
                    "a project memory item of another version was skipped"
                ),
                Err(error) => {
                    warn!(line = number + 1, %error, "an unreadable project memory item was skipped")
                }
            }
        }
        Ok(items)
    }

    async fn write_all(&self, items: &[MemoryItem]) -> Result<(), MemoryError> {
        let write =
            |error: std::io::Error, what: &str| MemoryError::Write(format!("{what}: {error}"));
        let directory = self.path.parent().unwrap_or_else(|| Path::new("."));
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|error| write(error, "creating the runtime directory"))?;
        let mut bytes = Vec::new();
        for item in items {
            serde_json::to_writer(&mut bytes, item)
                .map_err(|error| MemoryError::Write(error.to_string()))?;
            bytes.push(b'\n');
        }
        let temporary = directory.join(format!(".memory-{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            remove_temporary(&temporary).await;
            return Err(write(error, "writing the memory"));
        }
        if let Err(error) = tokio::fs::rename(&temporary, &self.path).await {
            remove_temporary(&temporary).await;
            return Err(write(error, "installing the memory"));
        }
        // WHY: the rename is durable only once the directory entry is.
        let synced = directory.to_path_buf();
        tokio::task::spawn_blocking(move || std::fs::File::open(&synced)?.sync_all())
            .await
            .map_err(|error| MemoryError::Write(format!("syncing the runtime directory: {error}")))?
            .map_err(|error| write(error, "syncing the runtime directory"))
    }
}

/// Remove a temporary file a failed write left; a failure is logged, since
/// the write's own error is the one to report.
async fn remove_temporary(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        warn!(path = %path.display(), %error, "a temporary memory file was left behind");
    }
}

/// `items` (oldest first) cut to [`MEMORY_MAX_ITEMS`]: superseded ones go
/// first, then those stale by `now`, then the oldest.
fn compacted(mut items: Vec<MemoryItem>, now: &HashMap<String, Option<String>>) -> Vec<MemoryItem> {
    while items.len() > MEMORY_MAX_ITEMS {
        let drop = items
            .iter()
            .position(|item| item.status == MemoryStatus::Superseded)
            .or_else(|| items.iter().position(|item| is_stale(item, now)))
            .unwrap_or(0);
        items.remove(drop);
    }
    items
}

#[async_trait]
impl MemoryStore for FileMemoryStore {
    async fn record(
        &self,
        items: Vec<MemoryItem>,
        now: &HashMap<String, Option<String>>,
    ) -> Result<Vec<(String, String)>, MemoryError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let _writing = self.writing.lock().await;
        let mut all = self.read_all().await?;
        // WHY: a task's record is saved again (a restart, a re-save), and
        // its items must be recorded once.
        let items: Vec<MemoryItem> = items
            .into_iter()
            .filter(|item| all.iter().all(|known| known.id != item.id))
            .collect();
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let pairs = supersede(&mut all, &items);
        all.extend(items);
        self.write_all(&compacted(all, now)).await?;
        Ok(pairs)
    }

    async fn list(&self) -> Result<Vec<MemoryItem>, MemoryError> {
        let mut items = self.read_all().await?;
        items.reverse();
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::memory::{MemoryFile, MemoryKind};
    use koteli_shared::id::TaskId;

    use super::*;

    fn item(kind: MemoryKind, path: &str, minutes: i64) -> MemoryItem {
        let task = TaskId::new();
        MemoryItem {
            memory_version: MEMORY_VERSION,
            id: format!("{task}-1"),
            kind,
            status: MemoryStatus::Unverified,
            statement: format!("{kind:?} on {path}"),
            provenance: "system".into(),
            files: vec![MemoryFile {
                path: path.into(),
                hash: Some("h".into()),
            }],
            task,
            recorded_at: Utc::now() + chrono::Duration::minutes(minutes),
            entities: Vec::new(),
        }
    }

    #[tokio::test]
    async fn items_round_trip_newest_first_and_a_decision_supersedes() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileMemoryStore::new(directory.path().join("runtime/memory.jsonl"));
        assert!(
            store.list().await.unwrap().is_empty(),
            "no file is an empty memory"
        );

        store
            .record(
                vec![item(MemoryKind::Failure, "src/a.rs", 0)],
                &HashMap::new(),
            )
            .await
            .unwrap();
        let decision = item(MemoryKind::Decision, "src/a.rs", 1);
        let pairs = store
            .record(vec![decision.clone()], &HashMap::new())
            .await
            .unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(
            pairs[0].0, decision.id,
            "the decision supersedes the failure"
        );

        let listed = store.list().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].kind, MemoryKind::Decision, "newest first");
        assert_eq!(listed[1].status, MemoryStatus::Superseded);
        let reopened = FileMemoryStore::new(store.path().to_path_buf());
        assert_eq!(reopened.list().await.unwrap(), listed, "it is durable");
        store
            .record(vec![listed[0].clone()], &HashMap::new())
            .await
            .unwrap();
        assert_eq!(
            store.list().await.unwrap().len(),
            2,
            "an item is recorded once"
        );
    }

    #[tokio::test]
    async fn a_line_this_build_cannot_read_is_skipped_and_kept() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.jsonl");
        let good = serde_json::to_string(&item(MemoryKind::Failure, "src/a.rs", 0)).unwrap();
        let newer = good.replace("\"memory_version\":1", "\"memory_version\":2");
        std::fs::write(&path, format!("{good}\n{newer}\n{{torn\n")).unwrap();
        let store = FileMemoryStore::new(&path);

        assert_eq!(store.list().await.unwrap().len(), 1);
        assert!(
            std::fs::read_to_string(&path).unwrap().contains("torn"),
            "reading drops nothing"
        );
    }

    #[test]
    fn compaction_drops_superseded_items_first_then_stale_ones_then_the_oldest() {
        let mut items: Vec<MemoryItem> = (0..MEMORY_MAX_ITEMS as i64 + 3)
            .map(|minute| item(MemoryKind::Failure, "src/a.rs", minute))
            .collect();
        items[5].status = MemoryStatus::Superseded;
        items[9].files[0].path = "src/moved.rs".into();
        let (oldest, second, superseded, stale) = (
            items[0].id.clone(),
            items[1].id.clone(),
            items[5].id.clone(),
            items[9].id.clone(),
        );
        let now = [("src/moved.rs".to_owned(), Some("other".to_owned()))].into();

        let kept = compacted(items, &now);

        assert_eq!(kept.len(), MEMORY_MAX_ITEMS);
        let gone = |id: &str| kept.iter().all(|item| item.id != id);
        assert!(gone(&superseded) && gone(&stale) && gone(&oldest));
        assert!(!gone(&second), "only as many as needed");
    }
}
