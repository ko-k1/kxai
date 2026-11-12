//! A file-backed [`ExecutionStore`]: one JSON file per agent (ADR-0014).
//!
//! Snapshots for a project live under `~/.koteli/runtime/<project-hash>/`,
//! because the daemon writes inside the user's `~/.koteli` and nowhere else.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::execution::{
    ExecutionSnapshot, ExecutionStore, ExecutionStoreError, StoredSnapshots,
};
use koteli_shared::id::{AgentId, SnapshotId};
use tokio::sync::Mutex;

/// The directory inside `~/.koteli` that holds every project's snapshots.
pub const RUNTIME_DIR: &str = koteli_shared::config_dir::RUNTIME_DIR;

const SUFFIX: &str = ".json";

/// Execution snapshots stored as files in one directory.
pub struct FileExecutionStore {
    root: PathBuf,
    // WHY: `save` reads the stored revision and then writes; two saves for
    // one agent racing in between would both pass the revision check.
    writes: Mutex<()>,
}

impl FileExecutionStore {
    /// A store keeping its files directly in `root`, created on first save.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            writes: Mutex::new(()),
        }
    }

    /// The store for `project_root` inside the user's `koteli_home`.
    ///
    /// The caller passes the project root in the canonical form it uses
    /// everywhere else: two spellings of one root get two stores.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root))
    }

    /// Where this store keeps its files.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, agent_id: AgentId) -> PathBuf {
        self.root.join(file_name(agent_id))
    }

    async fn read(
        &self,
        path: &Path,
        key: String,
    ) -> Result<Option<ExecutionSnapshot>, ExecutionStoreError> {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io("reading a snapshot", path, error)),
        };
        ExecutionSnapshot::decode(&bytes)
            .map(Some)
            .map_err(|source| ExecutionStoreError::Unreadable { key, source })
    }
}

#[async_trait]
impl ExecutionStore for FileExecutionStore {
    async fn save(&self, snapshot: &ExecutionSnapshot) -> Result<(), ExecutionStoreError> {
        let _guard = self.writes.lock().await;
        let path = self.path(snapshot.agent_id);
        let expected = match self.read(&path, file_name(snapshot.agent_id)).await? {
            Some(stored) => stored.revision.saturating_add(1),
            None => 0,
        };
        if snapshot.revision != expected {
            return Err(ExecutionStoreError::StaleRevision {
                agent_id: snapshot.agent_id,
                expected,
                offered: snapshot.revision,
            });
        }
        let bytes = snapshot
            .encode()
            .map_err(|source| ExecutionStoreError::Unreadable {
                key: file_name(snapshot.agent_id),
                source,
            })?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| io("creating the store directory", &self.root, error))?;
        // INVARIANT: the final name only ever points at a complete, synced
        // file, so a crash mid-save leaves the previous snapshot readable.
        let temporary = self.root.join(format!(".{}.tmp", SnapshotId::new()));
        if let Err(error) = crate::repository::write_durable(&temporary, &bytes).await {
            remove_temporary(&temporary).await;
            return Err(io("writing a snapshot", &temporary, error));
        }
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            remove_temporary(&temporary).await;
            return Err(io("installing a snapshot", &path, error));
        }
        sync_directory(&self.root).await
    }

    async fn load(
        &self,
        agent_id: AgentId,
    ) -> Result<Option<ExecutionSnapshot>, ExecutionStoreError> {
        let key = file_name(agent_id);
        let snapshot = self.read(&self.path(agent_id), key.clone()).await?;
        match snapshot {
            Some(snapshot) if snapshot.agent_id != agent_id => {
                Err(ExecutionStoreError::Misplaced {
                    key,
                    found: snapshot.agent_id,
                })
            }
            snapshot => Ok(snapshot),
        }
    }

    async fn list(&self) -> Result<StoredSnapshots, ExecutionStoreError> {
        let mut listing = StoredSnapshots::default();
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(listing),
            Err(error) => return Err(io("listing snapshots", &self.root, error)),
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(error) => return Err(io("listing snapshots", &self.root, error)),
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            // WHY: temporaries start with '.' and are never snapshots; a
            // crash can leave one behind.
            let Some(agent_id) = parse_file_name(&name) else {
                continue;
            };
            match self.load(agent_id).await {
                Ok(Some(snapshot)) => listing.snapshots.push(snapshot),
                Ok(None) => {}
                Err(error @ ExecutionStoreError::Io { .. }) => return Err(error),
                Err(error) => listing.unreadable.push(error),
            }
        }
        listing
            .snapshots
            .sort_by_key(|snapshot| (snapshot.created_at, snapshot.agent_id.0));
        Ok(listing)
    }

    async fn remove(&self, agent_id: AgentId) -> Result<(), ExecutionStoreError> {
        let _guard = self.writes.lock().await;
        let path = self.path(agent_id);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => sync_directory(&self.root).await,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io("removing a snapshot", &path, error)),
        }
    }
}

/// Where koteli keeps runtime state for `project_root` inside the user's
/// `koteli_home`: `runtime/<project-hash>`. Snapshots and validation slots
/// live under it.
pub fn project_runtime_dir(koteli_home: &Path, project_root: &Path) -> PathBuf {
    koteli_home
        .join(RUNTIME_DIR)
        .join(project_key(project_root))
}

/// Create `dir`, and the parents it lacks, for the user alone.
///
/// WHY: a store holds copies of project files. Beside the files it had their
/// protection; under the home directory it must not be readable by other
/// users of the machine. On Windows the directory inherits the user
/// profile's permissions.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        // WHY again: an existing directory keeps the mode it was made with.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// A koteli home that exists only while its holder does.
///
/// WHY: a runtime without a user home (a test, `koteli-cli chat`) still
/// needs somewhere outside the project for the state it would otherwise
/// keep under `~/.koteli`. The directory is removed when this is dropped.
#[derive(Debug)]
pub struct TemporaryRuntimeHome(tempfile::TempDir);

impl TemporaryRuntimeHome {
    /// Create the directory under the system's temporary directory.
    pub fn create() -> std::io::Result<Self> {
        tempfile::Builder::new()
            .prefix("koteli-state-")
            .tempdir()
            .map(Self)
    }

    /// The directory to use as the koteli home.
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// The directory name for `project_root`: a short hash of its bytes.
fn project_key(project_root: &Path) -> String {
    let hash = blake3::hash(project_root.as_os_str().as_encoded_bytes());
    hash.to_hex()[..16].to_owned()
}

fn file_name(agent_id: AgentId) -> String {
    format!("{agent_id}{SUFFIX}")
}

fn parse_file_name(name: &str) -> Option<AgentId> {
    let stem = name.strip_suffix(SUFFIX)?;
    if !stem.starts_with("agent-") {
        return None;
    }
    let agent_id: AgentId = stem.parse().ok()?;
    // WHY: refuse names that only parse loosely, so one file maps to one id.
    (file_name(agent_id) == name).then_some(agent_id)
}

async fn remove_temporary(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "could not remove a temporary snapshot");
    }
}

async fn sync_directory(directory: &Path) -> Result<(), ExecutionStoreError> {
    sync_dir(directory)
        .await
        .map_err(|error| io("syncing the store directory", directory, error))
}

/// Make a rename or removal in `directory` survive a crash.
#[cfg(unix)]
pub(crate) async fn sync_dir(directory: &Path) -> std::io::Result<()> {
    tokio::fs::File::open(directory).await?.sync_all().await
}

/// WHY a no-op: Windows cannot open a directory as a file to sync it, and
/// NTFS already journals the rename.
#[cfg(not(unix))]
pub(crate) async fn sync_dir(_: &Path) -> std::io::Result<()> {
    Ok(())
}

fn io(operation: &str, path: &Path, error: std::io::Error) -> ExecutionStoreError {
    ExecutionStoreError::Io {
        operation: format!("{operation} at {}", path.display()),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::execution::{LifecycleState, SnapshotDecodeError};
    use koteli_shared::id::TaskId;
    use tempfile::TempDir;

    fn snapshot(state: LifecycleState) -> ExecutionSnapshot {
        ExecutionSnapshot::new(AgentId::new(), TaskId::new(), state)
    }

    #[tokio::test]
    async fn a_saved_snapshot_loads_back() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path().join("store"));
        let first = snapshot(LifecycleState::Running);
        store.save(&first).await.unwrap();

        let mut next = first.clone();
        next.revision = 1;
        next.lifecycle_state = LifecycleState::Waiting;
        store.save(&next).await.unwrap();

        assert_eq!(store.load(first.agent_id).await.unwrap(), Some(next));
        assert_eq!(store.load(AgentId::new()).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_stale_revision_is_refused_and_nothing_is_written() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path());
        let first = snapshot(LifecycleState::Running);
        store.save(&first).await.unwrap();

        let mut stale = first.clone();
        stale.lifecycle_state = LifecycleState::Failed;
        let error = store.save(&stale).await.unwrap_err();
        assert_eq!(
            error,
            ExecutionStoreError::StaleRevision {
                agent_id: first.agent_id,
                expected: 1,
                offered: 0,
            }
        );
        assert!(!error.is_retriable());
        assert_eq!(store.load(first.agent_id).await.unwrap(), Some(first));

        let mut skipped = snapshot(LifecycleState::Created);
        skipped.revision = 4;
        assert!(matches!(
            store.save(&skipped).await,
            Err(ExecutionStoreError::StaleRevision { expected: 0, .. })
        ));
    }

    #[tokio::test]
    async fn a_listing_reports_unreadable_files_beside_good_ones() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path());
        let good = snapshot(LifecycleState::Suspended);
        store.save(&good).await.unwrap();

        let torn = AgentId::new();
        let bytes = snapshot(LifecycleState::Waiting).encode().unwrap();
        std::fs::write(dir.path().join(file_name(torn)), &bytes[..bytes.len() / 2]).unwrap();
        // A temporary left by a crash and a stray file are not snapshots.
        std::fs::write(dir.path().join(".leftover.tmp"), b"{").unwrap();
        std::fs::write(dir.path().join("notes.json"), b"{}").unwrap();

        let listing = store.list().await.unwrap();
        assert_eq!(listing.snapshots, vec![good]);
        assert_eq!(listing.unreadable.len(), 1);
        assert!(matches!(
            &listing.unreadable[0],
            ExecutionStoreError::Unreadable { key, source: SnapshotDecodeError::Malformed(_) }
                if *key == file_name(torn)
        ));
    }

    #[tokio::test]
    async fn a_snapshot_stored_under_another_agent_is_refused() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path());
        let other = snapshot(LifecycleState::Running);
        let wrong = AgentId::new();
        std::fs::write(dir.path().join(file_name(wrong)), other.encode().unwrap()).unwrap();

        assert_eq!(
            store.load(wrong).await.unwrap_err(),
            ExecutionStoreError::Misplaced {
                key: file_name(wrong),
                found: other.agent_id,
            }
        );
    }

    #[tokio::test]
    async fn removing_forgets_a_snapshot_and_tolerates_a_missing_one() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path());
        let first = snapshot(LifecycleState::Completed);
        store.save(&first).await.unwrap();

        store.remove(first.agent_id).await.unwrap();
        store.remove(first.agent_id).await.unwrap();
        assert_eq!(store.load(first.agent_id).await.unwrap(), None);
        // The agent starts over at revision 0.
        store.save(&first).await.unwrap();
    }

    #[tokio::test]
    async fn a_missing_store_lists_nothing() {
        let dir = TempDir::new().unwrap();
        let store = FileExecutionStore::new(dir.path().join("absent"));
        let listing = store.list().await.unwrap();
        assert!(listing.snapshots.is_empty() && listing.unreadable.is_empty());
    }

    #[test]
    fn each_project_gets_its_own_directory_under_runtime() {
        let home = Path::new("/home/user/.koteli");
        let a = FileExecutionStore::for_project(home, Path::new("/src/a"));
        let b = FileExecutionStore::for_project(home, Path::new("/src/b"));
        assert_ne!(a.root(), b.root());
        assert_eq!(a.root().parent().unwrap(), home.join(RUNTIME_DIR));
        assert_eq!(
            a.root(),
            FileExecutionStore::for_project(home, Path::new("/src/a")).root()
        );
    }

    #[test]
    fn only_exact_snapshot_names_parse() {
        let agent_id = AgentId::new();
        assert_eq!(parse_file_name(&file_name(agent_id)), Some(agent_id));
        assert_eq!(parse_file_name(&format!("{}.json", agent_id.0)), None);
        assert_eq!(parse_file_name(&format!("{agent_id}.json.tmp")), None);
        assert_eq!(parse_file_name("agent-nope.json"), None);
    }
}
