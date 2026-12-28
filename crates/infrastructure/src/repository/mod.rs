//! Repository adapters.
//!
//! Repository ports and workspace invariants are owned by `koteli-core`; this
//! module exposes only concrete infrastructure implementations and their store
//! configuration.

mod capability;
mod config;
mod filesystem;
mod memory;
mod snapshots;
pub mod store;
mod transaction;
mod working_tree;

pub use capability::CapabilityEnforcer;
pub use config::RepositoryStoreConfig;
pub use filesystem::{FilesystemRepository, RecoveredTransaction, RecoveryOutcome};
pub use memory::InMemoryRepository;
pub use snapshots::{
    ProjectSnapshots, SNAPSHOT_NEW_FILE_BYTES, SNAPSHOT_PRUNE_AGE, SnapshotChange, SnapshotError,
    SnapshotTree,
};
pub use working_tree::{WorkingTreeRepository, in_git_repository};

/// Create `path` holding `contents`, flushed to disk before returning.
///
/// WHY: every caller renames this file over a real one next. Renamed while
/// still unsynced, a crash can leave the final name pointing at an empty or
/// partial file: a corrupt content-addressed blob, or a user's source file
/// replaced by nothing, with no transaction left behind to detect it.
pub(crate) async fn write_durable(
    path: impl AsRef<std::path::Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut file = tokio::fs::File::create(path).await?;
    file.write_all(contents.as_ref()).await?;
    file.sync_all().await
}

/// A filesystem failure during `operation` on `path`, as a repository error.
pub(crate) fn io_error(
    operation: &str,
    path: &std::path::Path,
    error: std::io::Error,
) -> koteli_shared::error::RepoError {
    koteli_shared::error::RepoError::Io {
        operation: operation.into(),
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

/// Map a poisoned lock named `lock` to [`RepoError::LockPoisoned`].
///
/// WHY: repositories run inside the daemon event loop; a lock poisoned by a
/// panic elsewhere must surface as a typed error, never a second panic.
///
/// [`RepoError::LockPoisoned`]: koteli_shared::error::RepoError::LockPoisoned
pub(crate) fn poisoned<E: std::fmt::Display>(
    lock: &'static str,
) -> impl FnOnce(E) -> koteli_shared::error::RepoError {
    move |error| {
        koteli_shared::error::RepoError::LockPoisoned(format!("{lock} lock poisoned: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::write_durable;

    #[tokio::test]
    async fn durable_write_replaces_contents_and_reports_missing_parents() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("stage-0");
        write_durable(&path, b"first, longer contents")
            .await
            .unwrap();
        write_durable(&path, b"second").await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");

        let missing = root.path().join("no-such-dir").join("stage-1");
        assert!(write_durable(&missing, b"lost").await.is_err());
        assert!(!missing.exists());
    }
}
