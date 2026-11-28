//! A file-backed [`CheckpointStore`]: one JSON file per interrupted worker
//! (ADR-0014, S7b), under `~/.koteli/runtime/<project-hash>/checkpoints/`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::execution::{
    CheckpointStore, CheckpointStoreError, ControlRequest, WorkerCheckpoint,
};
use koteli_shared::id::{SnapshotId, TaskId};

use crate::execution_store::{project_runtime_dir, sync_dir};

/// The directory inside a project's runtime directory that holds its
/// checkpoints.
pub const CHECKPOINTS_DIR: &str = "checkpoints";

const SUFFIX: &str = ".json";

/// Worker checkpoints stored as files in one directory.
pub struct FileCheckpointStore {
    root: PathBuf,
}

impl FileCheckpointStore {
    /// A store keeping its files directly in `root`, created on first save.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The store for `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(CHECKPOINTS_DIR))
    }

    /// Where this store keeps its files.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, task_id: TaskId) -> PathBuf {
        self.root.join(file_name(task_id))
    }
}

#[async_trait]
impl CheckpointStore for FileCheckpointStore {
    async fn save(&self, checkpoint: &WorkerCheckpoint) -> Result<(), CheckpointStoreError> {
        let key = file_name(checkpoint.task_id);
        let bytes = checkpoint
            .encode()
            .map_err(|source| CheckpointStoreError::Unreadable {
                key: key.clone(),
                source,
            })?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| io("creating the store directory", &self.root, error))?;
        // INVARIANT: the final name only ever points at a complete, synced
        // file, so a crash mid-save leaves the previous checkpoint readable.
        let temporary = self.root.join(format!(".{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            remove_temporary(&temporary).await;
            return Err(io("writing a checkpoint", &temporary, error));
        }
        let path = self.path(checkpoint.task_id);
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            remove_temporary(&temporary).await;
            return Err(io("installing a checkpoint", &path, error));
        }
        sync_dir(&self.root)
            .await
            .map_err(|error| io("syncing the store directory", &self.root, error))
    }

    async fn load(
        &self,
        task_id: TaskId,
    ) -> Result<Option<WorkerCheckpoint>, CheckpointStoreError> {
        let key = file_name(task_id);
        let path = self.path(task_id);
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io("reading a checkpoint", &path, error)),
        };
        let checkpoint = WorkerCheckpoint::decode(&bytes).map_err(|source| {
            CheckpointStoreError::Unreadable {
                key: key.clone(),
                source,
            }
        })?;
        if checkpoint.task_id != task_id {
            return Err(CheckpointStoreError::Misplaced {
                key,
                found: checkpoint.task_id,
            });
        }
        Ok(Some(checkpoint))
    }

    async fn task_ids(&self) -> Result<Vec<TaskId>, CheckpointStoreError> {
        let mut ids = Vec::new();
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(ids),
            Err(error) => return Err(io("listing checkpoints", &self.root, error)),
        };
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| io("listing checkpoints", &self.root, error))?
        {
            // WHY: temporaries start with '.' and are never checkpoints.
            if let Some(task_id) = parse_file_name(&entry.file_name().to_string_lossy()) {
                ids.push(task_id);
            }
        }
        ids.sort_by_key(|task_id| task_id.0);
        Ok(ids)
    }

    async fn remove(&self, task_id: TaskId) -> Result<(), CheckpointStoreError> {
        self.set_control(task_id, None).await?;
        let asks = self.asks_path(task_id);
        match tokio::fs::remove_file(&asks).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io("removing kept asks", &asks, error)),
        }
        let path = self.path(task_id);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => sync_dir(&self.root)
                .await
                .map_err(|error| io("syncing the store directory", &self.root, error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io("removing a checkpoint", &path, error)),
        }
    }

    async fn append_ask(&self, task_id: TaskId, text: &str) -> Result<(), CheckpointStoreError> {
        use tokio::io::AsyncWriteExt;
        let path = self.asks_path(task_id);
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| io("creating the store directory", &self.root, error))?;
        let mut line = serde_json::to_vec(text)
            .map_err(|error| io("encoding an ask", &path, std::io::Error::other(error)))?;
        line.push(b'\n');
        let mut options = tokio::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&path)
            .await
            .map_err(|error| io("opening kept asks", &path, error))?;
        file.write_all(&line)
            .await
            .map_err(|error| io("keeping an ask", &path, error))?;
        // INVARIANT: synced before the ask reaches the mailbox, so an ask a
        // worker may have seen is never one a restart forgets.
        file.sync_data()
            .await
            .map_err(|error| io("syncing kept asks", &path, error))
    }

    async fn set_control(
        &self,
        task_id: TaskId,
        control: Option<ControlRequest>,
    ) -> Result<(), CheckpointStoreError> {
        let path = self.control_path(task_id);
        let Some(control) = control else {
            return match tokio::fs::remove_file(&path).await {
                Ok(()) => sync_dir(&self.root)
                    .await
                    .map_err(|error| io("syncing the store directory", &self.root, error)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(io("removing a kept control request", &path, error)),
            };
        };
        let bytes = serde_json::to_vec(&KeptControl {
            format: CONTROL_FORMAT,
            control,
        })
        .map_err(|error| {
            io(
                "encoding a control request",
                &path,
                std::io::Error::other(error),
            )
        })?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| io("creating the store directory", &self.root, error))?;
        // INVARIANT: kept before the request reaches the worker, and the
        // final name only ever points at a complete, synced file.
        let temporary = self.root.join(format!(".{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            remove_temporary(&temporary).await;
            return Err(io("writing a control request", &temporary, error));
        }
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            remove_temporary(&temporary).await;
            return Err(io("installing a control request", &path, error));
        }
        sync_dir(&self.root)
            .await
            .map_err(|error| io("syncing the store directory", &self.root, error))
    }

    async fn control(
        &self,
        task_id: TaskId,
    ) -> Result<Option<ControlRequest>, CheckpointStoreError> {
        let path = self.control_path(task_id);
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io("reading a kept control request", &path, error)),
        };
        // WHY ignored, not failed: the worker then runs alone, as before this
        // file existed; a newer build's request is not this build's to read.
        match serde_json::from_slice::<KeptControl>(&bytes) {
            Ok(kept) if kept.format == CONTROL_FORMAT => Ok(Some(kept.control)),
            Ok(kept) => {
                tracing::warn!(path = %path.display(), format = kept.format, "a kept control request has another format and is ignored");
                Ok(None)
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "a kept control request is unreadable and is ignored");
                Ok(None)
            }
        }
    }

    async fn asks(&self, task_id: TaskId) -> Result<Vec<String>, CheckpointStoreError> {
        let path = self.asks_path(task_id);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io("reading kept asks", &path, error)),
        };
        let mut asks = Vec::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<String>(line) {
                Ok(ask) => asks.push(ask),
                // WHY skipped, not failed: only a crash mid-append tears a
                // line, and it is the last; the asks before it still count.
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "a kept ask was unreadable and is dropped")
                }
            }
        }
        Ok(asks)
    }
}

impl FileCheckpointStore {
    fn asks_path(&self, task_id: TaskId) -> PathBuf {
        self.root.join(format!("{task_id}.asks.jsonl"))
    }

    fn control_path(&self, task_id: TaskId) -> PathBuf {
        self.root.join(format!("{task_id}.control.json"))
    }
}

/// The format of `<task>.control.json` this build writes and reads.
pub const CONTROL_FORMAT: u32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct KeptControl {
    format: u32,
    control: ControlRequest,
}

fn file_name(task_id: TaskId) -> String {
    format!("{task_id}{SUFFIX}")
}

fn parse_file_name(name: &str) -> Option<TaskId> {
    let stem = name.strip_suffix(SUFFIX)?;
    if !stem.starts_with("task-") {
        return None;
    }
    let task_id: TaskId = stem.parse().ok()?;
    // WHY: refuse names that only parse loosely, so one file maps to one id.
    (file_name(task_id) == name).then_some(task_id)
}

async fn remove_temporary(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "could not remove a temporary checkpoint");
    }
}

fn io(operation: &str, path: &Path, error: std::io::Error) -> CheckpointStoreError {
    CheckpointStoreError::Io {
        operation: format!("{operation} at {}", path.display()),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use chrono::Utc;
    use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointFile};
    use koteli_core::model::Message;

    use super::*;

    fn checkpoint(task_id: TaskId) -> WorkerCheckpoint {
        WorkerCheckpoint {
            checkpoint_version: CHECKPOINT_VERSION,
            asks_taken: 0,
            task_id,
            saved_at: Utc::now(),
            turns: 2,
            tokens_spent: 900,
            messages: vec![Message::user("fix the parser")],
            files: vec![CheckpointFile {
                path: "src/lib.rs".into(),
                old_hash: None,
                content: "pub fn value() -> u8 { 2 }\n".into(),
            }],
            handed_off: Vec::new(),
            disputes: None,
        }
    }

    #[tokio::test]
    async fn a_control_request_is_kept_replaced_cleared_and_goes_with_the_checkpoint() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = FileCheckpointStore::new(directory.path().join("checkpoints"));
        let task_id = TaskId::new();
        assert_eq!(store.control(task_id).await.unwrap(), None);

        store
            .set_control(task_id, Some(ControlRequest::Interrupt))
            .await
            .unwrap();
        assert_eq!(
            store.control(task_id).await.unwrap(),
            Some(ControlRequest::Interrupt)
        );
        assert_eq!(
            std::fs::read_to_string(store.control_path(task_id)).unwrap(),
            r#"{"format":1,"control":"interrupt"}"#
        );
        store
            .set_control(task_id, Some(ControlRequest::TakeControl))
            .await
            .unwrap();
        assert_eq!(
            store.control(task_id).await.unwrap(),
            Some(ControlRequest::TakeControl)
        );
        store.save(&checkpoint(task_id)).await.unwrap();
        assert_eq!(
            store.task_ids().await.unwrap(),
            [task_id],
            "not listed as a checkpoint"
        );

        store.set_control(task_id, None).await.unwrap();
        assert_eq!(
            store.control(task_id).await.unwrap(),
            None,
            "release forgets it"
        );
        store.set_control(task_id, None).await.unwrap();

        store
            .set_control(task_id, Some(ControlRequest::Interrupt))
            .await
            .unwrap();
        store.remove(task_id).await.unwrap();
        assert!(
            !store.control_path(task_id).exists(),
            "it goes when the task settles"
        );

        std::fs::create_dir_all(&store.root).unwrap();
        std::fs::write(
            store.control_path(task_id),
            r#"{"format":2,"control":"interrupt"}"#,
        )
        .unwrap();
        assert_eq!(
            store.control(task_id).await.unwrap(),
            None,
            "another format is ignored"
        );
        std::fs::write(store.control_path(task_id), "{torn").unwrap();
        assert_eq!(
            store.control(task_id).await.unwrap(),
            None,
            "an unreadable one too"
        );
    }

    #[tokio::test]
    async fn asks_are_kept_in_order_survive_a_torn_line_and_go_with_the_checkpoint() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = FileCheckpointStore::new(directory.path().join("checkpoints"));
        let task_id = TaskId::new();
        store.save(&checkpoint(task_id)).await.unwrap();
        store.append_ask(task_id, "first").await.unwrap();
        store.append_ask(task_id, "second\nline").await.unwrap();
        let path = store.asks_path(task_id);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"\"torn")
            .unwrap();

        assert_eq!(
            store.asks(task_id).await.unwrap(),
            ["first", "second\nline"]
        );
        assert_eq!(
            store.task_ids().await.unwrap(),
            [task_id],
            "the asks file is no checkpoint"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        store.remove(task_id).await.unwrap();
        assert!(store.asks(task_id).await.unwrap().is_empty());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_saved_checkpoint_loads_back_and_is_listed() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileCheckpointStore::new(directory.path().join("checkpoints"));
        let saved = checkpoint(TaskId::new());
        store.save(&saved).await.unwrap();
        std::fs::write(store.root().join(".partial.tmp"), b"x").unwrap();

        assert_eq!(
            store.load(saved.task_id).await.unwrap(),
            Some(saved.clone())
        );
        assert_eq!(store.task_ids().await.unwrap(), [saved.task_id]);
        assert_eq!(store.load(TaskId::new()).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_torn_or_misplaced_checkpoint_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileCheckpointStore::new(directory.path());
        let (torn, misplaced) = (TaskId::new(), TaskId::new());
        std::fs::write(
            directory.path().join(file_name(torn)),
            b"{\"checkpoint_version\": 1,",
        )
        .unwrap();
        std::fs::write(
            directory.path().join(file_name(misplaced)),
            checkpoint(TaskId::new()).encode().unwrap(),
        )
        .unwrap();

        assert!(matches!(
            store.load(torn).await,
            Err(CheckpointStoreError::Unreadable { .. })
        ));
        assert!(matches!(
            store.load(misplaced).await,
            Err(CheckpointStoreError::Misplaced { .. })
        ));
        assert_eq!(
            store.task_ids().await.unwrap().len(),
            2,
            "listed even when unreadable"
        );
    }

    #[tokio::test]
    async fn removing_forgets_a_checkpoint_and_tolerates_a_missing_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileCheckpointStore::for_project(directory.path(), Path::new("/src/project"));
        let task_id = TaskId::new();
        store.save(&checkpoint(task_id)).await.unwrap();

        store.remove(task_id).await.unwrap();
        store.remove(task_id).await.unwrap();

        assert!(store.task_ids().await.unwrap().is_empty());
        assert!(store.root().ends_with("checkpoints"));
    }
}
