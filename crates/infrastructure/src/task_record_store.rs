//! A file-backed [`TaskRecordStore`]: one JSON file per unfinished task
//! (ADR-0014, S7a), under `~/.koteli/runtime/<project-hash>/tasks/`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::execution::{
    StoredTaskRecords, TaskRecord, TaskRecordStore, TaskRecordStoreError,
};
use koteli_shared::id::{SnapshotId, TaskId};

use crate::execution_store::{project_runtime_dir, sync_dir};

/// The directory inside a project's runtime directory that holds its
/// records.
pub const TASKS_DIR: &str = "tasks";

const SUFFIX: &str = ".json";

/// Task records stored as files in one directory.
pub struct FileTaskRecordStore {
    root: PathBuf,
}

impl FileTaskRecordStore {
    /// A store keeping its files directly in `root`, created on first save.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The store for `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(TASKS_DIR))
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
impl TaskRecordStore for FileTaskRecordStore {
    async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
        let key = file_name(record.task.id);
        let bytes = record
            .encode()
            .map_err(|source| TaskRecordStoreError::Unreadable {
                key: key.clone(),
                source,
            })?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| io("creating the store directory", &self.root, error))?;
        // INVARIANT: the final name only ever points at a complete, synced
        // file, so a crash mid-save leaves the previous record readable.
        let temporary = self.root.join(format!(".{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            remove_temporary(&temporary).await;
            return Err(io("writing a task record", &temporary, error));
        }
        let path = self.path(record.task.id);
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            remove_temporary(&temporary).await;
            return Err(io("installing a task record", &path, error));
        }
        sync_dir(&self.root)
            .await
            .map_err(|error| io("syncing the store directory", &self.root, error))
    }

    async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError> {
        let mut listing = StoredTaskRecords::default();
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(listing),
            Err(error) => return Err(io("listing task records", &self.root, error)),
        };
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| io("listing task records", &self.root, error))?
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            // WHY: temporaries start with '.' and are never records.
            let Some(task_id) = parse_file_name(&name) else {
                continue;
            };
            let bytes = match tokio::fs::read(entry.path()).await {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io("reading a task record", &entry.path(), error)),
            };
            match TaskRecord::decode(&bytes) {
                Ok(record) if record.task.id != task_id => {
                    listing.unreadable.push(TaskRecordStoreError::Misplaced {
                        key: name,
                        found: record.task.id,
                    });
                }
                Ok(record) => listing.records.push(record),
                Err(source) => listing
                    .unreadable
                    .push(TaskRecordStoreError::Unreadable { key: name, source }),
            }
        }
        listing
            .records
            .sort_by_key(|record| (record.task.created_at, record.task.id.0));
        Ok(listing)
    }

    async fn remove(&self, task_id: TaskId) -> Result<(), TaskRecordStoreError> {
        let path = self.path(task_id);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => sync_dir(&self.root)
                .await
                .map_err(|error| io("syncing the store directory", &self.root, error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io("removing a task record", &path, error)),
        }
    }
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
        tracing::warn!(path = %path.display(), %error, "could not remove a temporary task record");
    }
}

fn io(operation: &str, path: &Path, error: std::io::Error) -> TaskRecordStoreError {
    TaskRecordStoreError::Io {
        operation: format!("{operation} at {}", path.display()),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::execution::TaskRecordDecodeError;
    use koteli_shared::task::{Task, TaskBudget, TaskState};

    use super::*;

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "fix the parser".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: Vec::new(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[tokio::test]
    async fn a_saved_record_lists_back_and_a_later_save_replaces_it() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileTaskRecordStore::new(directory.path().join("tasks"));
        let mut task = task();
        task.state = TaskState::Queued;
        store.save(&TaskRecord::new(task.clone())).await.unwrap();
        task.state = TaskState::Running;
        store.save(&TaskRecord::new(task.clone())).await.unwrap();

        let listing = store.list().await.unwrap();
        assert!(listing.unreadable.is_empty());
        assert_eq!(listing.records.len(), 1);
        assert_eq!(listing.records[0].task.id, task.id);
        assert_eq!(listing.records[0].task.state, TaskState::Running);
    }

    #[tokio::test]
    async fn unreadable_and_misplaced_files_are_reported_beside_good_ones() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileTaskRecordStore::new(directory.path());
        let good = task();
        store.save(&TaskRecord::new(good.clone())).await.unwrap();
        let torn = TaskId::new();
        std::fs::write(
            directory.path().join(file_name(torn)),
            b"{\"record_version\": 1,",
        )
        .unwrap();
        let elsewhere = TaskId::new();
        std::fs::write(
            directory.path().join(file_name(elsewhere)),
            TaskRecord::new(task()).encode().unwrap(),
        )
        .unwrap();
        std::fs::write(directory.path().join(".leftover.tmp"), b"partial").unwrap();

        let listing = store.list().await.unwrap();

        assert_eq!(listing.records.len(), 1);
        assert_eq!(listing.records[0].task.id, good.id);
        assert_eq!(listing.unreadable.len(), 2, "{:?}", listing.unreadable);
        assert!(listing.unreadable.iter().any(|error| matches!(
            error,
            TaskRecordStoreError::Unreadable {
                source: TaskRecordDecodeError::Malformed(_),
                ..
            }
        )));
        assert!(
            listing
                .unreadable
                .iter()
                .any(|error| matches!(error, TaskRecordStoreError::Misplaced { .. }))
        );
    }

    #[tokio::test]
    async fn removing_forgets_a_record_and_tolerates_a_missing_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileTaskRecordStore::new(directory.path());
        let task = task();
        store.save(&TaskRecord::new(task.clone())).await.unwrap();

        store.remove(task.id).await.unwrap();
        store.remove(task.id).await.unwrap();

        assert!(store.list().await.unwrap().records.is_empty());
        assert!(
            FileTaskRecordStore::new(directory.path().join("absent"))
                .list()
                .await
                .unwrap()
                .records
                .is_empty()
        );
    }

    #[test]
    fn records_live_beside_the_projects_snapshots() {
        let home = Path::new("/home/someone/.koteli");
        let store = FileTaskRecordStore::for_project(home, Path::new("/src/project"));
        assert_eq!(
            store.root(),
            project_runtime_dir(home, Path::new("/src/project")).join("tasks")
        );
        let id = TaskId::new();
        assert_eq!(parse_file_name(&file_name(id)), Some(id));
        assert_eq!(parse_file_name("agent-1.json"), None);
        assert_eq!(parse_file_name(".x.tmp"), None);
    }
}
