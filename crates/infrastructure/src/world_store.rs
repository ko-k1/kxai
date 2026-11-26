//! The Semantic World on disk (I-055 S2): `world.jsonl`, one version per
//! line, and `entities.json`, the entity table, under the project's runtime
//! directory.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::world::{
    EntityTable, WORLD_FORMAT_VERSION, WORLD_VERSIONS_KEPT, WorldError, WorldStore, WorldVersion,
};
use koteli_shared::id::SnapshotId;
use tokio::sync::Mutex;
use tracing::warn;

use crate::execution_store::project_runtime_dir;

/// The version log's name in a project's runtime directory.
pub const WORLD_FILE: &str = "world.jsonl";
/// The entity table's name in a project's runtime directory.
pub const ENTITIES_FILE: &str = "entities.json";

/// The world as two files, each rewritten whole and durably.
///
/// WHY rewritten whole: both are bounded ([`WORLD_VERSIONS_KEPT`] lines, one
/// table), and a rewrite through a synced temporary file never leaves a
/// half-written line or table.
pub struct FileWorldStore {
    directory: PathBuf,
    writing: Mutex<()>,
}

impl FileWorldStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            writing: Mutex::new(()),
        }
    }

    /// The world of `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root))
    }

    /// Every readable version, oldest first; a line of another format or
    /// unreadable is skipped and logged.
    async fn versions(&self) -> Result<Vec<WorldVersion>, WorldError> {
        let path = self.directory.join(WORLD_FILE);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(WorldError::Read(format!("{}: {error}", path.display()))),
        };
        let mut versions = Vec::new();
        for (number, line) in text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            match serde_json::from_str::<WorldVersion>(line) {
                Ok(version) if version.format == WORLD_FORMAT_VERSION => versions.push(version),
                Ok(version) => warn!(
                    line = number + 1,
                    format = version.format,
                    "a world version of another format was skipped"
                ),
                Err(error) => {
                    warn!(line = number + 1, %error, "an unreadable world version was skipped")
                }
            }
        }
        Ok(versions)
    }

    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), WorldError> {
        let failed = |error: std::io::Error, what: &str| {
            WorldError::Write(format!("{what} {name}: {error}"))
        };
        tokio::fs::create_dir_all(&self.directory)
            .await
            .map_err(|error| failed(error, "creating the directory of"))?;
        let temporary = self
            .directory
            .join(format!(".{name}-{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, bytes).await {
            remove_temporary(&temporary).await;
            return Err(failed(error, "writing"));
        }
        let path = self.directory.join(name);
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            remove_temporary(&temporary).await;
            return Err(failed(error, "installing"));
        }
        // WHY: the rename is durable only once the directory entry is.
        let directory = self.directory.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(&directory)?.sync_all())
            .await
            .map_err(|error| WorldError::Write(format!("syncing the runtime directory: {error}")))?
            .map_err(|error| failed(error, "syncing the directory of"))
    }
}

/// Remove a temporary file a failed write left; a failure is logged, since
/// the write's own error is the one to report.
async fn remove_temporary(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        warn!(path = %path.display(), %error, "a temporary world file was left behind");
    }
}

#[async_trait]
impl WorldStore for FileWorldStore {
    async fn last(&self) -> Result<Option<WorldVersion>, WorldError> {
        Ok(self.versions().await?.pop())
    }

    async fn latest(&self, count: usize) -> Result<Vec<WorldVersion>, WorldError> {
        let mut versions = self.versions().await?;
        versions.reverse();
        versions.truncate(count);
        Ok(versions)
    }

    async fn entities(&self) -> Result<EntityTable, WorldError> {
        let path = self.directory.join(ENTITIES_FILE);
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(EntityTable {
                    format: WORLD_FORMAT_VERSION,
                    ..EntityTable::default()
                });
            }
            Err(error) => return Err(WorldError::Read(format!("{}: {error}", path.display()))),
        };
        let table: EntityTable = serde_json::from_slice(&bytes)
            .map_err(|error| WorldError::Read(format!("{}: {error}", path.display())))?;
        if table.format != WORLD_FORMAT_VERSION {
            return Err(WorldError::Read(format!(
                "{} is format {}, this build reads {WORLD_FORMAT_VERSION}",
                path.display(),
                table.format
            )));
        }
        Ok(table)
    }

    async fn record(&self, version: WorldVersion, table: &EntityTable) -> Result<(), WorldError> {
        let _writing = self.writing.lock().await;
        let mut versions = self.versions().await?;
        versions.push(version);
        let excess = versions.len().saturating_sub(WORLD_VERSIONS_KEPT);
        let mut lines = Vec::new();
        for version in &versions[excess..] {
            serde_json::to_writer(&mut lines, version)
                .map_err(|error| WorldError::Write(error.to_string()))?;
            lines.push(b'\n');
        }
        // WHY the log first: a crash between the two leaves a table one
        // version behind, which the next commit's files correct; a table
        // ahead of its log would name versions nothing records.
        self.write(WORLD_FILE, &lines).await?;
        let mut table = table.clone();
        table.format = WORLD_FORMAT_VERSION;
        let bytes =
            serde_json::to_vec(&table).map_err(|error| WorldError::Write(error.to_string()))?;
        self.write(ENTITIES_FILE, &bytes).await
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::world::{EntityKind, EntityRecord};

    use super::*;

    fn version(number: u64) -> WorldVersion {
        WorldVersion {
            format: WORLD_FORMAT_VERSION,
            world_version: number,
            at: Utc::now(),
            commit: format!("commit-{number}"),
            session: None,
            files: vec!["src/lib.rs".into()],
            entities: vec!["file:src/lib.rs".into()],
        }
    }

    fn table(version: u64) -> EntityTable {
        let mut table = EntityTable::default();
        table.entities.insert(
            "file:src/lib.rs".into(),
            EntityRecord {
                kind: EntityKind::File,
                path: "src/lib.rs".into(),
                span: None,
                hash: "h".into(),
                version,
            },
        );
        table
    }

    #[tokio::test]
    async fn versions_and_the_table_round_trip_and_survive_a_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileWorldStore::new(directory.path().join("runtime"));
        assert_eq!(store.last().await.unwrap(), None);
        assert!(store.entities().await.unwrap().entities.is_empty());

        store.record(version(1), &table(1)).await.unwrap();
        store.record(version(2), &table(2)).await.unwrap();

        let reopened = FileWorldStore::new(directory.path().join("runtime"));
        assert_eq!(reopened.last().await.unwrap().unwrap().world_version, 2);
        let latest: Vec<u64> = reopened
            .latest(5)
            .await
            .unwrap()
            .iter()
            .map(|v| v.world_version)
            .collect();
        assert_eq!(latest, [2, 1], "newest first");
        assert_eq!(
            reopened.entities().await.unwrap().entities["file:src/lib.rs"].version,
            2
        );
    }

    #[tokio::test]
    async fn only_the_newest_versions_are_kept_and_another_format_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(WORLD_FILE);
        let lines: String = (1..=WORLD_VERSIONS_KEPT as u64)
            .map(|number| serde_json::to_string(&version(number)).unwrap() + "\n")
            .collect();
        std::fs::write(&path, lines).unwrap();
        let store = FileWorldStore::new(directory.path());

        store
            .record(version(WORLD_VERSIONS_KEPT as u64 + 1), &table(1))
            .await
            .unwrap();

        let all = store.latest(usize::MAX).await.unwrap();
        assert_eq!(all.len(), WORLD_VERSIONS_KEPT);
        assert_eq!(all.last().unwrap().world_version, 2, "the oldest went");
        std::fs::write(
            directory.path().join(ENTITIES_FILE),
            r#"{"format":2,"entities":{}}"#,
        )
        .unwrap();
        assert!(store.entities().await.is_err());
    }
}
