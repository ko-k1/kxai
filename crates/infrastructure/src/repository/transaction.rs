//! Filesystem steps shared by the transactional writers: commit, rollback,
//! and snapshot apply. Each stages new bytes, moves originals to backups,
//! installs, and on failure restores the backups in reverse order.

use std::path::{Path, PathBuf};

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
