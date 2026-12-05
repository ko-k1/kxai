//! A file-backed [`UsageLog`]: one JSON line per finished task, appended to
//! `~/.koteli/runtime/<project-hash>/usage.jsonl`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::execution::{
    LoggedUsage, USAGE_RECORD_VERSION, UsageLog, UsageLogError, UsageRecord,
};
use tokio::io::AsyncWriteExt;

use crate::execution_store::project_runtime_dir;

/// The log's file name inside a project's runtime directory.
pub const USAGE_LOG_FILE: &str = "usage.jsonl";

/// Usage records appended to one file.
pub struct JsonlUsageLog {
    path: PathBuf,
}

impl JsonlUsageLog {
    /// A log kept in the file at `path`, created on first append.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The log for `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(USAGE_LOG_FILE))
    }

    /// Where the log is kept.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[async_trait]
impl UsageLog for JsonlUsageLog {
    async fn append(&self, record: &UsageRecord) -> Result<(), UsageLogError> {
        let mut line = serde_json::to_vec(record).map_err(|error| UsageLogError {
            operation: "encoding a record".into(),
            reason: error.to_string(),
        })?;
        line.push(b'\n');
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| io("creating its directory", parent, error))?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .map_err(|error| io("opening", &self.path, error))?;
        // WHY one write of the whole line: the daemon is the only writer, so
        // a crash can leave at most a torn last line, which reading skips.
        file.write_all(&line)
            .await
            .map_err(|error| io("appending", &self.path, error))?;
        file.sync_data()
            .await
            .map_err(|error| io("syncing", &self.path, error))
    }

    async fn read(&self) -> Result<LoggedUsage, UsageLogError> {
        let contents = match tokio::fs::read_to_string(&self.path).await {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoggedUsage::default());
            }
            Err(error) => return Err(io("reading", &self.path, error)),
        };
        let mut logged = LoggedUsage::default();
        for line in contents.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<UsageRecord>(line) {
                Ok(record) if record.usage_version == USAGE_RECORD_VERSION => {
                    logged.records.push(record);
                }
                _ => logged.unreadable += 1,
            }
        }
        Ok(logged)
    }
}

fn io(operation: &str, path: &Path, error: std::io::Error) -> UsageLogError {
    UsageLogError {
        operation: format!("{operation} {}", path.display()),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::TaskState;

    use super::*;

    fn record(state: TaskState) -> UsageRecord {
        UsageRecord {
            usage_version: USAGE_RECORD_VERSION,
            task_id: TaskId::new(),
            parent: None,
            session: Some("conversation-1".into()),
            kind: "implement".into(),
            state,
            created_at: Utc::now(),
            finished_at: Utc::now(),
            domain: None,
            attempts: Vec::new(),
        }
    }

    #[tokio::test]
    async fn records_append_in_order_and_unreadable_lines_are_counted() {
        let home = tempfile::tempdir().unwrap();
        let log = JsonlUsageLog::for_project(home.path(), Path::new("/work/project"));
        assert_eq!(log.read().await.unwrap().records.len(), 0, "no file yet");

        let (merged, failed) = (record(TaskState::Merged), record(TaskState::Failed));
        log.append(&merged).await.unwrap();
        log.append(&failed).await.unwrap();
        let mut newer = serde_json::to_value(record(TaskState::Merged)).unwrap();
        newer["usage_version"] = 2.into();
        let torn = format!("{newer}\n{{\"usage_version\":1,\"task_");
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(log.path())
            .await
            .unwrap();
        file.write_all(torn.as_bytes()).await.unwrap();
        // WHY flush: a tokio `File` write returns once a blocking task holds
        // the bytes, so without it `read` can run before they reach the file.
        file.flush().await.unwrap();

        let logged = log.read().await.unwrap();

        assert_eq!(logged.records, vec![merged, failed]);
        assert_eq!(logged.unreadable, 2, "a newer schema and a torn line");
        assert!(log.path().ends_with(USAGE_LOG_FILE));
    }
}
