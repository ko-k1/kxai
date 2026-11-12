//! Filesystem steps shared by the transactional writers: commit, rollback,
//! and snapshot apply. Each stages new bytes, moves originals to backups,
//! installs, and on failure restores the backups in reverse order.

use std::path::{Path, PathBuf};

use koteli_shared::id::SnapshotId;

/// Where a commit, rollback, or snapshot apply stages its work, relative to
/// the repository root.
///
/// WHY inside the project: staged files are installed by `rename`, which is
/// atomic only within one filesystem, so staging cannot follow the store's
/// objects out of the project.
pub(crate) const TRANSACTIONS_DIR: &str = ".koteli/store/transactions";
/// The directories of [`TRANSACTIONS_DIR`]: those staging creates and may
/// remove again once they are empty.
const STAGING_DEPTH: usize = 3;
/// Attempts at creating a staging directory.
const CREATE_ATTEMPTS: usize = 4;

/// Create a fresh staging directory under `base_path` and return it.
pub(crate) async fn create_staging_dir(base_path: &Path) -> std::io::Result<PathBuf> {
    let directory = base_path
        .join(TRANSACTIONS_DIR)
        .join(SnapshotId::new().to_string());
    let mut attempt = 1;
    loop {
        match tokio::fs::create_dir_all(&directory).await {
            Ok(()) => return Ok(directory),
            // WHY retried: another repository on the same root may finish
            // and prune the empty parents between this call creating them
            // and creating `directory`.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && attempt < CREATE_ATTEMPTS =>
            {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Remove a finished staging directory, then the staging parents it leaves
/// empty.
pub(crate) async fn remove_staging_dir(
    base_path: &Path,
    transaction_dir: &Path,
) -> std::io::Result<()> {
    tokio::fs::remove_dir_all(transaction_dir).await?;
    prune_empty_staging_parents(base_path).await;
    Ok(())
}

/// Remove `transactions`, `store`, and `.koteli` under `base_path`, each
/// only when it is empty.
///
/// WHY: with the store's objects kept outside the project, an empty staging
/// chain would be the one trace a commit leaves beside the files it changed.
/// `remove_dir` refuses a directory that holds anything, so a project's
/// configuration, an older store, and another transaction in flight are
/// never removed.
pub(crate) async fn prune_empty_staging_parents(base_path: &Path) {
    let mut directory = base_path.join(TRANSACTIONS_DIR);
    for _ in 0..STAGING_DEPTH {
        if tokio::fs::remove_dir(&directory).await.is_err() {
            return;
        }
        let Some(parent) = directory.parent() else {
            return;
        };
        directory = parent.to_path_buf();
    }
}

/// Remove a file or directory tree at `path`; a missing path is success.
///
/// WHY `symlink_metadata`: a symlink is removed itself, never followed.
pub(crate) async fn remove_path_if_present(path: &Path) -> std::io::Result<()> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Move each `(original, backup)` pair back, newest first. Pairs whose backup
/// no longer exists were never moved and are skipped.
pub(crate) async fn restore_backups(backups: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    for (original, backup) in backups.iter().rev() {
        if tokio::fs::symlink_metadata(backup).await.is_err() {
            continue;
        }
        remove_path_if_present(original).await?;
        if let Some(parent) = original.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::rename(backup, original).await?;
    }
    Ok(())
}
