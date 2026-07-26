//! Filesystem sandbox for shell command isolation.
//!
//! Provides copy-on-write isolation: commands execute in a temporary directory,
//! and changes are only applied back to the real project on explicit commit.

use std::path::{Path, PathBuf};

use tokio::fs;

use super::ProcessError;

/// A sandboxed execution environment that isolates filesystem mutations.
///
/// Creates a temporary copy of the project root, runs commands inside it,
/// and only applies changes back on `commit()`. On `drop()` without commit,
/// the sandbox is discarded (rollback).
pub struct ShellSandbox {
    real_root: PathBuf,
    temp_dir: Option<tempfile::TempDir>,
    committed: bool,
}

impl ShellSandbox {
    /// Create a new sandbox by copying the project root to a temp directory.
    pub async fn new(real_root: &Path) -> Result<Self, ProcessError> {
        let temp_dir = tempfile::tempdir()
            .map_err(|e| ProcessError::Io(format!("failed to create temp dir: {e}")))?;

        // Copy the project tree into the sandbox (skip .git and .kxai internals)
        Self::copy_tree(real_root, temp_dir.path()).await?;

        Ok(Self {
            real_root: real_root.to_path_buf(),
            temp_dir: Some(temp_dir),
            committed: false,
        })
    }

    /// Path to the sandboxed project root.
    pub fn sandbox_root(&self) -> &Path {
        self.temp_dir
            .as_ref()
            .expect("sandbox used after drop")
            .path()
    }

    /// Resolve a workdir inside the sandbox.
    pub fn resolve_workdir(&self, relative: &Path) -> Result<PathBuf, ProcessError> {
        let sandbox = self.sandbox_root();
        if relative.as_os_str().is_empty() || relative == Path::new(".") {
            Ok(sandbox.to_path_buf())
        } else {
            let candidate = sandbox.join(relative);
            if candidate.is_dir() {
                Ok(candidate)
            } else {
                Err(ProcessError::InvalidWorkdir(
                    super::ProjectPathError::Unavailable {
                        path: relative.to_path_buf(),
                        reason: "directory does not exist in sandbox".into(),
                    },
                ))
            }
        }
    }

    /// Commit sandbox changes back to the real project root.
    ///
    /// Only files that were created or modified (compared to the original)
    /// are written back. Deleted files in the sandbox are NOT propagated.
    pub async fn commit(mut self) -> Result<SandboxDiff, ProcessError> {
        self.committed = true;
        let sandbox = self
            .temp_dir
            .as_ref()
            .expect("sandbox used after drop")
            .path();

        let mut diff = SandboxDiff::default();
        Self::apply_changes(sandbox, &self.real_root, Path::new(""), &mut diff).await?;

        // Drop the temp dir
        drop(self.temp_dir.take());
        Ok(diff)
    }

    /// Discard the sandbox without applying changes (implicit on drop).
    pub fn rollback(mut self) {
        self.committed = true;
        drop(self.temp_dir.take());
    }

    /// Detect files changed in the sandbox relative to the original.
    pub async fn detect_changes(&self) -> Result<Vec<PathBuf>, ProcessError> {
        let sandbox = self.sandbox_root();
        let mut changed = Vec::new();
        self.diff_tree(&self.real_root, sandbox, Path::new(""), &mut changed)
            .await?;
        Ok(changed)
    }

    async fn copy_tree(src: &Path, dst: &Path) -> Result<(), ProcessError> {
        let mut entries = fs::read_dir(src)
            .await
            .map_err(|e| ProcessError::Io(format!("read_dir {src:?}: {e}")))?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ProcessError::Io(format!("next_entry: {e}")))?
        {
            let file_name = entry.file_name();
            let src_path = entry.path();
            let dst_path = dst.join(&file_name);

            // Skip .git and .kxai internals
            if file_name == ".git" || file_name == ".kxai" || file_name == ".KXAI" {
                continue;
            }

            let metadata = entry
                .metadata()
                .await
                .map_err(|e| ProcessError::Io(format!("metadata {src_path:?}: {e}")))?;

            if metadata.is_dir() {
                fs::create_dir_all(&dst_path)
                    .await
                    .map_err(|e| ProcessError::Io(format!("mkdir {dst_path:?}: {e}")))?;
                Box::pin(Self::copy_tree(&src_path, &dst_path)).await?;
            } else if metadata.is_file() {
                fs::copy(&src_path, &dst_path)
                    .await
                    .map_err(|e| ProcessError::Io(format!("copy {src_path:?}: {e}")))?;
            }
            // Skip symlinks
        }
        Ok(())
    }

    async fn apply_changes(
        sandbox: &Path,
        real: &Path,
        relative: &Path,
        diff: &mut SandboxDiff,
    ) -> Result<(), ProcessError> {
        let mut entries = fs::read_dir(sandbox)
            .await
            .map_err(|e| ProcessError::Io(format!("read_dir {sandbox:?}: {e}")))?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ProcessError::Io(format!("next_entry: {e}")))?
        {
            let file_name = entry.file_name();
            let sandbox_path = entry.path();
            let rel_path = relative.join(&file_name);
            let real_path = real.join(&rel_path);

            let metadata = entry
                .metadata()
                .await
                .map_err(|e| ProcessError::Io(format!("metadata {sandbox_path:?}: {e}")))?;

            if metadata.is_dir() {
                if !real_path.exists() {
                    fs::create_dir_all(&real_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("mkdir {real_path:?}: {e}")))?;
                    diff.created_dirs.push(rel_path.clone());
                }
                Box::pin(Self::apply_changes(&sandbox_path, real, &rel_path, diff)).await?;
            } else if metadata.is_file() {
                let should_write = if real_path.exists() {
                    // Compare content hashes
                    let sandbox_bytes = fs::read(&sandbox_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("read {sandbox_path:?}: {e}")))?;
                    let real_bytes = fs::read(&real_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("read {real_path:?}: {e}")))?;
                    sandbox_bytes != real_bytes
                } else {
                    true
                };

                if should_write {
                    if let Some(parent) = real_path.parent() {
                        fs::create_dir_all(parent)
                            .await
                            .map_err(|e| ProcessError::Io(format!("mkdir {parent:?}: {e}")))?;
                    }
                    fs::copy(&sandbox_path, &real_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("copy {sandbox_path:?}: {e}")))?;
                    diff.modified_files.push(rel_path);
                }
            }
        }
        Ok(())
    }

    async fn diff_tree(
        &self,
        real: &Path,
        sandbox: &Path,
        relative: &Path,
        changed: &mut Vec<PathBuf>,
    ) -> Result<(), ProcessError> {
        // Check for new or modified files in sandbox
        let mut entries = fs::read_dir(sandbox)
            .await
            .map_err(|e| ProcessError::Io(format!("read_dir {sandbox:?}: {e}")))?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ProcessError::Io(format!("next_entry: {e}")))?
        {
            let file_name = entry.file_name();
            let sandbox_path = entry.path();
            let rel_path = relative.join(&file_name);
            let real_path = real.join(&rel_path);

            let metadata = entry
                .metadata()
                .await
                .map_err(|e| ProcessError::Io(format!("metadata {sandbox_path:?}: {e}")))?;

            if metadata.is_dir() {
                if real_path.exists() {
                    Box::pin(self.diff_tree(&real_path, &sandbox_path, &rel_path, changed)).await?;
                } else {
                    // New directory
                    Self::collect_all_files(&sandbox_path, &rel_path, changed).await?;
                }
            } else if metadata.is_file() {
                if real_path.exists() {
                    let sandbox_bytes = fs::read(&sandbox_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("read {sandbox_path:?}: {e}")))?;
                    let real_bytes = fs::read(&real_path)
                        .await
                        .map_err(|e| ProcessError::Io(format!("read {real_path:?}: {e}")))?;
                    if sandbox_bytes != real_bytes {
                        changed.push(rel_path);
                    }
                } else {
                    changed.push(rel_path);
                }
            }
        }
        Ok(())
    }

    async fn collect_all_files(
        dir: &Path,
        relative: &Path,
        files: &mut Vec<PathBuf>,
    ) -> Result<(), ProcessError> {
        let mut entries = fs::read_dir(dir)
            .await
            .map_err(|e| ProcessError::Io(format!("read_dir {dir:?}: {e}")))?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ProcessError::Io(format!("next_entry: {e}")))?
        {
            let file_name = entry.file_name();
            let rel_path = relative.join(&file_name);
            let metadata = entry
                .metadata()
                .await
                .map_err(|e| ProcessError::Io(format!("metadata: {e}")))?;

            if metadata.is_dir() {
                Box::pin(Self::collect_all_files(&entry.path(), &rel_path, files)).await?;
            } else if metadata.is_file() {
                files.push(rel_path);
            }
        }
        Ok(())
    }
}

impl Drop for ShellSandbox {
    fn drop(&mut self) {
        // TempDir is automatically cleaned up on drop
        // If not committed, changes are silently discarded (rollback)
    }
}

/// Summary of changes applied from sandbox to real project.
#[derive(Debug, Default)]
pub struct SandboxDiff {
    pub created_dirs: Vec<PathBuf>,
    pub modified_files: Vec<PathBuf>,
}

impl SandboxDiff {
    pub fn is_empty(&self) -> bool {
        self.created_dirs.is_empty() && self.modified_files.is_empty()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.created_dirs.is_empty() {
            parts.push(format!("{} dirs created", self.created_dirs.len()));
        }
        if !self.modified_files.is_empty() {
            parts.push(format!("{} files modified", self.modified_files.len()));
        }
        if parts.is_empty() {
            "no changes".into()
        } else {
            parts.join(", ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn sandbox_copies_project_and_discards_on_drop() {
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("existing.txt"), b"original").unwrap();

        let sandbox = ShellSandbox::new(real.path()).await.unwrap();

        // Modify file in sandbox
        fs::write(sandbox.sandbox_root().join("existing.txt"), b"modified").unwrap();
        fs::write(sandbox.sandbox_root().join("new.txt"), b"new content").unwrap();

        // Drop without commit — real project unchanged
        drop(sandbox);

        assert_eq!(
            fs::read(real.path().join("existing.txt")).unwrap(),
            b"original"
        );
        assert!(!real.path().join("new.txt").exists());
    }

    #[tokio::test]
    async fn sandbox_commit_applies_changes() {
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("existing.txt"), b"original").unwrap();

        let sandbox = ShellSandbox::new(real.path()).await.unwrap();

        // Modify and create files in sandbox
        fs::write(sandbox.sandbox_root().join("existing.txt"), b"modified").unwrap();
        fs::write(sandbox.sandbox_root().join("new.txt"), b"new content").unwrap();

        let diff = sandbox.commit().await.unwrap();

        assert_eq!(
            fs::read(real.path().join("existing.txt")).unwrap(),
            b"modified"
        );
        assert_eq!(
            fs::read(real.path().join("new.txt")).unwrap(),
            b"new content"
        );
        assert!(
            diff.modified_files
                .iter()
                .any(|p| p == Path::new("existing.txt"))
        );
        assert!(
            diff.modified_files
                .iter()
                .any(|p| p == Path::new("new.txt"))
        );
    }

    #[tokio::test]
    async fn sandbox_detect_changes_lists_mutations() {
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("a.txt"), b"aaa").unwrap();

        let sandbox = ShellSandbox::new(real.path()).await.unwrap();
        fs::write(sandbox.sandbox_root().join("a.txt"), b"bbb").unwrap();
        fs::write(sandbox.sandbox_root().join("b.txt"), b"new").unwrap();

        let changes = sandbox.detect_changes().await.unwrap();
        assert!(changes.contains(&PathBuf::from("a.txt")));
        assert!(changes.contains(&PathBuf::from("b.txt")));

        // Cleanup
        sandbox.rollback();
    }

    #[tokio::test]
    async fn sandbox_skips_git_and_kxai_dirs() {
        let real = tempfile::tempdir().unwrap();
        fs::create_dir_all(real.path().join(".git/objects")).unwrap();
        fs::write(real.path().join(".git/objects/abc"), b"data").unwrap();
        fs::create_dir_all(real.path().join(".kxai/store")).unwrap();
        fs::write(real.path().join(".kxai/store/secret"), b"key").unwrap();

        let sandbox = ShellSandbox::new(real.path()).await.unwrap();

        assert!(!sandbox.sandbox_root().join(".git").exists());
        assert!(!sandbox.sandbox_root().join(".kxai").exists());

        sandbox.rollback();
    }

    #[tokio::test]
    async fn sandbox_commit_returns_diff_summary() {
        let real = tempfile::tempdir().unwrap();

        let sandbox = ShellSandbox::new(real.path()).await.unwrap();
        fs::create_dir_all(sandbox.sandbox_root().join("subdir")).unwrap();
        fs::write(sandbox.sandbox_root().join("subdir/file.txt"), b"data").unwrap();

        let diff = sandbox.commit().await.unwrap();
        assert_eq!(diff.created_dirs.len(), 1);
        assert_eq!(diff.modified_files.len(), 1);
        assert!(!diff.is_empty());
        assert!(diff.summary().contains("1 dirs created"));
        assert!(diff.summary().contains("1 files modified"));
    }
}
