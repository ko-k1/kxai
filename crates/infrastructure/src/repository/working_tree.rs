//! Working-tree repository adapter.
//!
//! [`FilesystemRepository`](super::FilesystemRepository) backs every write with
//! a content-addressed store under the project's `.koteli/store`. That is the
//! right trade for the daemon, which owns the project it serves. It is the
//! wrong trade for interactive chat started in an arbitrary directory: opening
//! a conversation somewhere would leave a `.koteli` behind in a project that
//! never asked for one.
//!
//! This adapter is the other trade. It reads and writes the working tree
//! directly, keeps no object store, and never creates a project-local
//! directory. The safety property it retains is the optimistic-hash check at
//! commit: a change whose `old_hash` no longer matches the file on disk is
//! rejected as a conflict rather than silently overwriting a concurrent edit.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;
use std::time::SystemTime;

use async_trait::async_trait;

use crate::project_path::ProjectPathResolver;
use crate::repository::io_error;
use koteli_core::repository::{
    Repository, content_hash, is_reserved_repository_path, validate_workspace_path,
};
use koteli_shared::error::RepoError;

use crate::repository::poisoned;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

/// Directory names that are not descended into while walking the tree.
///
/// WHY: this is a traversal cost control, not an access control. Correctness
/// filtering belongs to `AgentIgnoreRepository`, which wraps this adapter and
/// already denies these paths by policy. Pruning here only avoids the cost of
/// walking large generated trees to discard every entry afterwards. Do not add
/// entries here expecting them to be enforced -- they will not be.
const PRUNED_DIRECTORIES: [&str; 4] = ["target", ".git", "node_modules", ".koteli"];

/// Whether `root` lies in a git repository.
///
/// WHY asked before a file's date is kept or put back (T-511): `make` and
/// `cargo` rebuild what is newer than their last output, so in a project a
/// file restored with its old date after a build would not be built again.
pub fn in_git_repository(root: &Path) -> bool {
    root.ancestors().any(|dir| dir.join(".git").exists())
}

/// A [`Repository`] over a plain working tree, with no object store.
#[derive(Debug)]
pub struct WorkingTreeRepository {
    root: PathBuf,
    /// Snapshot metadata only. INVARIANT: entries are removed once the
    /// proposal built on them is committed or rolled back, so a long chat
    /// session does not accumulate one entry per turn.
    snapshots: RwLock<HashMap<SnapshotId, RepoSnapshot>>,
    proposals: RwLock<HashMap<ProposalId, ChangeProposal>>,
}

impl WorkingTreeRepository {
    /// Create an adapter rooted at `root`, which is not created or modified.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            snapshots: RwLock::new(HashMap::new()),
            proposals: RwLock::new(HashMap::new()),
        }
    }

    /// The working-tree root this adapter reads and writes.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `path` under the root, refused as `PathRefused` when a component is a
    /// symbolic link or reparse point.
    ///
    /// WHY: following a link would read or write outside the working tree,
    /// which the project path policy forbids for every repository adapter.
    fn resolve(&self, path: &Path) -> Result<PathBuf, RepoError> {
        ProjectPathResolver::new(&self.root)
            .and_then(|resolver| resolver.resolve_without_links(path))
            .map_err(RepoError::from)
    }

    /// Remove each of `dirs` that is empty, in their order: list a directory
    /// after those in it. One that holds anything, is gone, or is reached
    /// through a link stays as it is.
    pub fn remove_empty_dirs(&self, dirs: &[PathBuf]) {
        for dir in dirs {
            let Ok(full) = validate_workspace_path(dir).and_then(|dir| self.resolve(&dir)) else {
                continue;
            };
            // `remove_dir` removes only an empty directory.
            if let Err(error) = std::fs::remove_dir(&full) {
                tracing::debug!(path = %full.display(), %error, "directory kept");
            }
        }
    }

    /// When the file at `path` was last modified, if that can be told.
    pub fn file_date(&self, path: &Path) -> Option<SystemTime> {
        let path = validate_workspace_path(path).ok()?;
        let full = self.resolve(&path).ok()?;
        std::fs::metadata(full).ok()?.modified().ok()
    }

    /// Give each file the date named for it. One that is gone, is reached
    /// through a link, or cannot be dated keeps the date it has.
    pub fn restore_dates(&self, dates: &BTreeMap<String, SystemTime>) {
        for (path, date) in dates {
            let path = Path::new(path);
            let Ok(full) = validate_workspace_path(path).and_then(|path| self.resolve(&path))
            else {
                continue;
            };
            let dated = std::fs::File::options()
                .write(true)
                .open(&full)
                .and_then(|file| file.set_modified(*date));
            if let Err(error) = dated {
                tracing::debug!(path = %full.display(), %error, "date not restored");
            }
        }
    }

    fn is_pruned(relative: &Path) -> bool {
        relative.components().any(|component| match component {
            Component::Normal(part) => part
                .to_str()
                .is_some_and(|name| PRUNED_DIRECTORIES.contains(&name)),
            _ => false,
        })
    }

    fn in_scope(path: &Path, scope: &[PathBuf]) -> bool {
        if scope.is_empty() {
            return true;
        }
        scope
            .iter()
            .any(|target| path == target.as_path() || path.starts_with(target.as_path()))
    }

    /// Collect regular files under the root, relative to it.
    ///
    /// Symlinks are skipped rather than followed, matching
    /// `FilesystemRepository`: following them would let a link escape the
    /// working tree.
    fn walk_files(&self, scope: &[PathBuf]) -> Result<Vec<PathBuf>, RepoError> {
        let mut files = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(directory) = stack.pop() {
            let entries = std::fs::read_dir(&directory)
                .map_err(|error| io_error("reading working tree", &directory, error))?;
            for entry in entries {
                let entry =
                    entry.map_err(|error| io_error("reading working tree", &directory, error))?;
                let path = entry.path();
                let Ok(relative) = path.strip_prefix(&self.root) else {
                    continue;
                };
                if Self::is_pruned(relative) || is_reserved_repository_path(relative) {
                    continue;
                }
                let file_type = entry
                    .file_type()
                    .map_err(|error| io_error("inspecting working tree", &path, error))?;
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    stack.push(path);
                } else if file_type.is_file() && Self::in_scope(relative, scope) {
                    files.push(relative.to_path_buf());
                }
            }
        }
        Ok(files)
    }
}

#[async_trait]
impl Repository for WorkingTreeRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.resolve(&path)?;
        // WHY: Windows reports reading a directory as "Access is denied", which
        // misleads the model into retrying a path that can never succeed.
        if full.is_dir() {
            return Err(RepoError::InvalidPath {
                path,
                reason: "path is a directory, not a file; use search_files to list its contents"
                    .into(),
            });
        }
        std::fs::read(&full).map_err(|error| {
            // WHY: the `Repository` contract reports a missing file as
            // `FileNotFound`, naming the relative path the caller asked for.
            if error.kind() == std::io::ErrorKind::NotFound {
                RepoError::FileNotFound(path)
            } else {
                io_error("read_file", &full, error)
            }
        })
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.resolve(&path)?;
        match std::fs::metadata(&full) {
            Ok(metadata) if metadata.is_dir() => Err(RepoError::InvalidPath {
                path,
                reason: "path is a directory, not a file; use search_files to list its contents"
                    .into(),
            }),
            Ok(metadata) => Ok(Some(metadata.len())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(RepoError::FileNotFound(path))
            }
            Err(error) => Err(io_error("file_len", &full, error)),
        }
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.resolve(&path)?;
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| io_error("write_file", &full, error))?;
        }
        std::fs::write(&full, content).map_err(|error| io_error("write_file", &full, error))
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        // WHY: only file metadata is retained. The bytes are not kept, because
        // conflict detection at commit compares `FileChange::old_hash` against
        // the file on disk rather than against snapshot contents.
        let mut files = HashMap::new();
        for relative in self.walk_files(scope)? {
            let full = self.root.join(&relative);
            let Ok(content) = std::fs::read(&full) else {
                // A file that disappeared mid-walk is not an error: the
                // snapshot describes what was readable, and commit rechecks
                // every path it touches.
                continue;
            };
            files.insert(
                relative.to_string_lossy().to_string(),
                FileEntry {
                    hash: content_hash(&content),
                    size: content.len() as u64,
                },
            );
        }
        let snapshot = RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files,
        };
        self.snapshots
            .write()
            .map_err(poisoned("snapshot"))?
            .insert(snapshot.id, snapshot.clone());
        Ok(snapshot)
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        let snapshot = RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files: HashMap::new(),
        };
        self.snapshots
            .write()
            .map_err(poisoned("snapshot"))?
            .insert(snapshot.id, snapshot.clone());
        Ok(snapshot)
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.proposals
            .write()
            .map_err(poisoned("proposal"))?
            .insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let proposal = self
            .proposals
            .write()
            .map_err(poisoned("proposal"))?
            .remove(&proposal_id)
            .ok_or_else(|| RepoError::Io {
                operation: "commit".into(),
                path: PathBuf::new(),
                reason: format!("proposal {proposal_id} not found"),
            })?;
        if !self
            .snapshots
            .read()
            .map_err(poisoned("snapshot"))?
            .contains_key(&proposal.based_on_snapshot)
        {
            return Err(RepoError::Io {
                operation: "commit".into(),
                path: PathBuf::new(),
                reason: format!("snapshot {} not found", proposal.based_on_snapshot),
            });
        }

        // WHY two passes: every precondition is checked before the first
        // write, so a conflict on a later change cannot leave earlier changes
        // applied to the working tree.
        let mut seen = HashSet::new();
        let mut planned = Vec::with_capacity(proposal.changes.len());
        for change in &proposal.changes {
            let path = PathBuf::from(&change.path);
            if !seen.insert(path.clone()) {
                return Err(RepoError::InvalidPath {
                    path,
                    reason: "duplicate path in proposal".into(),
                });
            }
            let path = validate_workspace_path(&path)?;
            let full = self.resolve(&path)?;
            match change.change_type {
                ChangeType::Create => {
                    // `symlink_metadata`: a dangling symlink still occupies the
                    // path, and writing through it would follow the link.
                    if std::fs::symlink_metadata(&full).is_ok() {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: "create target already exists".into(),
                        });
                    }
                }
                ChangeType::Modify | ChangeType::Delete => {
                    if !full.is_file() {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: match change.change_type {
                                ChangeType::Delete => "delete target missing".into(),
                                _ => "modify target missing".into(),
                            },
                        });
                    }
                    let current =
                        std::fs::read(&full).map_err(|error| io_error("commit", &full, error))?;
                    let actual_hash = content_hash(&current);
                    // WHY: the optimistic-hash preflight is the only protection
                    // against overwriting an edit made after the snapshot, since
                    // this adapter holds no lock on the working tree.
                    if let Some(expected) = &change.old_hash
                        && actual_hash != *expected
                    {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: format!(
                                "content changed since snapshot (expected {expected}, found {actual_hash})"
                            ),
                        });
                    }
                }
                ChangeType::Rename => {
                    return Err(RepoError::Io {
                        operation: "commit".into(),
                        path: full,
                        reason: "rename is not supported by the working-tree repository".into(),
                    });
                }
            }
            planned.push((change, full));
        }

        for (change, full) in planned {
            match change.change_type {
                ChangeType::Delete => {
                    std::fs::remove_file(&full)
                        .map_err(|error| io_error("commit", &full, error))?;
                }
                _ => {
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|error| io_error("commit", &full, error))?;
                    }
                    std::fs::write(&full, &change.new_content)
                        .map_err(|error| io_error("commit", &full, error))?;
                }
            }
        }
        self.snapshots
            .write()
            .map_err(poisoned("snapshot"))?
            .remove(&proposal.based_on_snapshot);
        Ok(CommitId::new())
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        // WHY: rollback is refused rather than approximated. Restoring the tree
        // needs the pre-change bytes, and this adapter deliberately does not
        // retain them. Callers that need undo must use `FilesystemRepository`,
        // whose content store keeps them. The interactive chat path does not:
        // `WorkspaceTurnTransaction::rollback` discards its in-memory overlay
        // without ever reaching the base repository.
        self.snapshots
            .write()
            .map_err(poisoned("snapshot"))?
            .remove(&snapshot.id);
        Err(RepoError::Io {
            operation: "rollback".into(),
            path: self.root.clone(),
            reason: "the working-tree repository keeps no history to roll back to".into(),
        })
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        Ok(self.resolve(&path)?.exists())
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let matcher = globset::Glob::new(pattern)
            .map_err(|error| RepoError::InvalidGlobPattern(error.to_string()))?
            .compile_matcher();
        // Callers such as the workspace shell read every match, so the contract
        // matches `FilesystemRepository::glob`: regular files with valid
        // workspace paths only.
        let mut paths: Vec<PathBuf> = self
            .walk_files(&[])?
            .into_iter()
            .filter(|relative| validate_workspace_path(relative).is_ok())
            .filter(|relative| matcher.is_match(relative))
            .collect();
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        // WHY: a content diff needs the bytes of both sides, which this adapter
        // does not retain. Reporting an empty or metadata-only diff would be
        // indistinguishable from "nothing changed" at the call site, so the
        // limitation is surfaced instead.
        Err(RepoError::Io {
            operation: "diff".into(),
            path: self.root.clone(),
            reason: format!(
                "the working-tree repository keeps no history to diff ({from} -> {to})"
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path through a link to outside the working tree is refused as
    /// `PathRefused` for reads, writes, existence checks, and commits, and
    /// nothing outside changes; a plain path still works.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_path_through_a_link_is_refused_and_nothing_outside_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), b"outside bytes").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let repository = WorkingTreeRepository::new(root.clone());
        let refused = |result: Result<(), RepoError>, what: &str| {
            assert!(
                matches!(&result, Err(RepoError::PathRefused { reason, .. }) if reason.contains("symbolic links")),
                "{what}: {result:?}"
            );
        };

        refused(
            repository
                .read_file(Path::new("link/secret"))
                .await
                .map(drop),
            "read",
        );
        refused(
            repository.write_file(Path::new("link/planted"), b"x").await,
            "write",
        );
        refused(
            repository.exists(Path::new("link/secret")).await.map(drop),
            "exists",
        );
        let snapshot = repository.snapshot(&[]).await.unwrap();
        let proposal = ChangeProposal {
            id: ProposalId::new(),
            task_id: koteli_shared::id::TaskId::new(),
            agent_id: koteli_shared::id::AgentId::new(),
            based_on_snapshot: snapshot.id,
            changes: vec![FileChange {
                path: "link/planted".into(),
                old_hash: None,
                new_content: b"x".to_vec(),
                change_type: ChangeType::Create,
            }],
            reasoning: "write through a link".into(),
        };
        let id = proposal.id;
        repository.propose_change(proposal).await.unwrap();
        refused(repository.commit(id).await.map(drop), "commit");

        assert!(!outside.join("planted").exists());
        assert_eq!(
            std::fs::read(outside.join("secret")).unwrap(),
            b"outside bytes"
        );
        repository
            .write_file(Path::new("plain.txt"), b"ok")
            .await
            .unwrap();
        assert_eq!(
            repository.read_file(Path::new("plain.txt")).await.unwrap(),
            b"ok"
        );
    }
    use koteli_shared::id::{AgentId, TaskId};
    use tempfile::TempDir;

    fn repo() -> (TempDir, WorkingTreeRepository) {
        let dir = TempDir::new().expect("temp dir");
        let repository = WorkingTreeRepository::new(dir.path().to_path_buf());
        (dir, repository)
    }

    fn proposal(snapshot: &RepoSnapshot, changes: Vec<FileChange>) -> ChangeProposal {
        ChangeProposal {
            id: ProposalId::new(),
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: snapshot.id,
            changes,
            reasoning: "test".into(),
        }
    }

    /// I-099 S3: a file's size is told from its metadata, so a search can
    /// skip a file too large to search without reading it; a missing file
    /// and a directory are refused as `read_file` refuses them.
    #[tokio::test]
    async fn a_file_size_is_told_from_its_metadata() {
        let (dir, repository) = repo();
        let big = std::fs::File::create(dir.path().join("big.bin")).unwrap();
        big.set_len(3 * 1024 * 1024).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();

        assert_eq!(
            repository.file_len(Path::new("big.bin")).await.unwrap(),
            Some(3 * 1024 * 1024)
        );
        assert!(matches!(
            repository.file_len(Path::new("missing.txt")).await,
            Err(RepoError::FileNotFound(path)) if path == Path::new("missing.txt")
        ));
        assert!(matches!(
            repository.file_len(Path::new("src")).await,
            Err(RepoError::InvalidPath { .. })
        ));
    }

    #[tokio::test]
    async fn reading_a_missing_file_reports_file_not_found() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("present.txt"), b"here").unwrap();

        assert_eq!(
            repository
                .read_file(Path::new("present.txt"))
                .await
                .expect("read succeeds"),
            b"here"
        );
        assert!(matches!(
            repository.read_file(Path::new("src/missing.txt")).await,
            Err(RepoError::FileNotFound(path)) if path == Path::new("src/missing.txt")
        ));
    }

    #[tokio::test]
    async fn writing_a_file_creates_no_project_local_store() {
        let (dir, repository) = repo();

        repository
            .write_file(Path::new("src/main.rs"), b"fn main() {}")
            .await
            .expect("write succeeds");

        assert_eq!(
            std::fs::read(dir.path().join("src/main.rs")).unwrap(),
            b"fn main() {}"
        );
        assert!(
            !dir.path().join(".koteli").exists(),
            "chatting in a directory must not create a .koteli for it"
        );
    }

    #[tokio::test]
    async fn committing_a_proposal_releases_its_snapshot() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("a.txt"), b"one").unwrap();

        let snapshot = repository.snapshot(&[]).await.expect("snapshot");
        assert_eq!(repository.snapshots.read().unwrap().len(), 1);

        let commit = proposal(
            &snapshot,
            vec![FileChange {
                path: "a.txt".into(),
                old_hash: Some(content_hash(b"one")),
                new_content: b"two".to_vec(),
                change_type: ChangeType::Modify,
            }],
        );
        let proposal_id = commit.id;
        repository.propose_change(commit).await.expect("propose");
        repository.commit(proposal_id).await.expect("commit");

        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"two");
        // A long chat session must not accumulate one retained snapshot per turn.
        assert!(
            repository.snapshots.read().unwrap().is_empty(),
            "committed snapshot was retained"
        );
        assert!(
            repository.proposals.read().unwrap().is_empty(),
            "committed proposal was retained"
        );
    }

    #[tokio::test]
    async fn commit_applies_create_and_delete() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("gone.txt"), b"bye").unwrap();
        let snapshot = repository.snapshot(&[]).await.expect("snapshot");

        let commit = proposal(
            &snapshot,
            vec![
                FileChange {
                    path: "new/nested.txt".into(),
                    old_hash: None,
                    new_content: b"hello".to_vec(),
                    change_type: ChangeType::Create,
                },
                FileChange {
                    path: "gone.txt".into(),
                    old_hash: Some(content_hash(b"bye")),
                    new_content: Vec::new(),
                    change_type: ChangeType::Delete,
                },
            ],
        );
        let proposal_id = commit.id;
        repository.propose_change(commit).await.expect("propose");
        repository.commit(proposal_id).await.expect("commit");

        assert_eq!(
            std::fs::read(dir.path().join("new/nested.txt")).unwrap(),
            b"hello"
        );
        assert!(!dir.path().join("gone.txt").exists());
    }

    #[tokio::test]
    async fn commit_rejects_a_change_whose_file_moved_on_since_the_snapshot() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("a.txt"), b"original").unwrap();
        let snapshot = repository.snapshot(&[]).await.expect("snapshot");

        // A concurrent edit lands after the snapshot was taken.
        std::fs::write(dir.path().join("a.txt"), b"edited elsewhere").unwrap();

        let commit = proposal(
            &snapshot,
            vec![FileChange {
                path: "a.txt".into(),
                old_hash: Some(content_hash(b"original")),
                new_content: b"agent version".to_vec(),
                change_type: ChangeType::Modify,
            }],
        );
        let proposal_id = commit.id;
        repository.propose_change(commit).await.expect("propose");

        let error = repository.commit(proposal_id).await.expect_err("conflict");
        assert!(
            matches!(error, RepoError::MergeConflict { .. }),
            "expected a merge conflict, got {error:?}"
        );
        assert_eq!(
            std::fs::read(dir.path().join("a.txt")).unwrap(),
            b"edited elsewhere",
            "the concurrent edit must survive a rejected commit"
        );
    }

    #[tokio::test]
    async fn a_later_conflict_leaves_earlier_changes_unapplied() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("taken.txt"), b"already here").unwrap();
        let snapshot = repository.snapshot(&[]).await.expect("snapshot");

        let commit = proposal(
            &snapshot,
            vec![
                FileChange {
                    path: "fresh.txt".into(),
                    old_hash: None,
                    new_content: b"new".to_vec(),
                    change_type: ChangeType::Create,
                },
                FileChange {
                    path: "taken.txt".into(),
                    old_hash: None,
                    new_content: b"clobber".to_vec(),
                    change_type: ChangeType::Create,
                },
            ],
        );
        let proposal_id = commit.id;
        repository.propose_change(commit).await.expect("propose");

        let error = repository.commit(proposal_id).await.expect_err("conflict");

        assert!(
            matches!(error, RepoError::MergeConflict { .. }),
            "{error:?}"
        );
        assert!(
            !dir.path().join("fresh.txt").exists(),
            "no change may land when any change conflicts"
        );
        assert_eq!(
            std::fs::read(dir.path().join("taken.txt")).unwrap(),
            b"already here"
        );
    }

    #[tokio::test]
    async fn commit_rejects_duplicate_paths_and_unknown_proposals() {
        let (_dir, repository) = repo();
        let snapshot = repository.snapshot(&[]).await.expect("snapshot");

        let duplicate = |path: &str| FileChange {
            path: path.into(),
            old_hash: None,
            new_content: b"x".to_vec(),
            change_type: ChangeType::Create,
        };
        let commit = proposal(&snapshot, vec![duplicate("dup.txt"), duplicate("dup.txt")]);
        let proposal_id = commit.id;
        repository.propose_change(commit).await.expect("propose");
        assert!(matches!(
            repository.commit(proposal_id).await.expect_err("duplicate"),
            RepoError::InvalidPath { .. }
        ));

        assert!(matches!(
            repository
                .commit(ProposalId::new())
                .await
                .expect_err("unknown proposal"),
            RepoError::Io { .. }
        ));
    }

    #[tokio::test]
    async fn glob_and_snapshot_skip_generated_trees() {
        let (dir, repository) = repo();
        std::fs::create_dir_all(dir.path().join("target/debug")).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("target/debug/build.rs"), b"generated").unwrap();
        std::fs::write(dir.path().join("src/main.rs"), b"fn main() {}").unwrap();

        let matches = repository.glob("**/*.rs").await.expect("glob");
        assert_eq!(matches, vec![PathBuf::from("src/main.rs")]);

        let snapshot = repository.snapshot(&[]).await.expect("snapshot");
        // Keys keep the platform separator, matching `FilesystemRepository`.
        let keys: Vec<PathBuf> = snapshot.files.keys().map(PathBuf::from).collect();
        assert_eq!(keys, vec![PathBuf::from("src/main.rs")]);
    }

    #[tokio::test]
    async fn glob_returns_nested_files_that_are_all_readable() {
        let (dir, repository) = repo();
        std::fs::create_dir_all(dir.path().join("src/nested")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), b"lib").unwrap();
        std::fs::write(dir.path().join("src/nested/mod.rs"), b"mod").unwrap();

        let paths = repository.glob("**/*").await.expect("glob");

        assert_eq!(
            paths,
            vec![
                PathBuf::from("src/lib.rs"),
                PathBuf::from("src/nested/mod.rs"),
            ]
        );
        // Callers read every match, so a match that cannot be read is a bug.
        for path in &paths {
            repository.read_file(path).await.expect("match is readable");
        }
    }

    #[tokio::test]
    async fn rollback_reports_that_no_history_exists_instead_of_deleting_files() {
        let (dir, repository) = repo();
        std::fs::write(dir.path().join("keep.txt"), b"precious").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let snapshot = repository.snapshot(&[]).await.expect("snapshot");

        let error = repository
            .rollback(snapshot)
            .await
            .expect_err("rollback is unsupported");
        assert!(matches!(error, RepoError::Io { .. }));
        assert!(
            dir.path().join("keep.txt").exists(),
            "a refused rollback must not touch the working tree"
        );
        assert!(dir.path().join("src").exists());
    }

    #[tokio::test]
    async fn reading_a_directory_explains_the_alternative() {
        let (dir, repository) = repo();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();

        let error = repository
            .read_file(Path::new("src"))
            .await
            .expect_err("directories are not readable");
        let RepoError::InvalidPath { reason, .. } = error else {
            panic!("expected an invalid-path error");
        };
        assert!(
            reason.contains("search_files"),
            "unhelpful reason: {reason}"
        );
    }

    fn poison(lock: &std::sync::RwLock<impl Sized + Send + Sync>) {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _guard = lock.write().unwrap();
                    panic!("poison the lock for the test");
                })
                .join()
                .unwrap_err();
        });
    }

    #[tokio::test]
    async fn a_poisoned_lock_is_a_typed_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let repository = WorkingTreeRepository::new(dir.path().to_path_buf());
        poison(&repository.proposals);

        let error = repository.commit(ProposalId::new()).await.unwrap_err();

        assert!(matches!(error, RepoError::LockPoisoned(_)), "{error:?}");
    }

    #[tokio::test]
    async fn healthy_locks_still_report_a_missing_proposal() {
        let dir = tempfile::tempdir().unwrap();
        let repository = WorkingTreeRepository::new(dir.path().to_path_buf());

        let error = repository.commit(ProposalId::new()).await.unwrap_err();

        assert!(!matches!(error, RepoError::LockPoisoned(_)), "{error:?}");
    }
}
