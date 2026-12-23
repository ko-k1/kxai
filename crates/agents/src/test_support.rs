use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

#[derive(Default)]
pub struct TestRepository {
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
    proposals: RwLock<HashMap<ProposalId, ChangeProposal>>,
    snapshots: RwLock<HashMap<SnapshotId, HashMap<PathBuf, Vec<u8>>>>,
    /// Paths under this prefix are refused as the filesystem adapter
    /// refuses a link component: `PathRefused`.
    refused_prefix: Option<PathBuf>,
    /// How many times `read_file` was called, so a test can tell how far a
    /// tool read before it stopped.
    reads: AtomicUsize,
    /// Answer `file_len` with `None`, as a repository that cannot tell a
    /// size without reading the file.
    hides_sizes: bool,
}

impl TestRepository {
    pub fn new() -> Self {
        Self::default()
    }

    /// Refuse reads and writes under `prefix` with `PathRefused`, as the
    /// project path policy refuses a path through a symbolic link.
    pub fn with_refused_prefix(prefix: impl Into<PathBuf>) -> Self {
        Self {
            refused_prefix: Some(prefix.into()),
            ..Self::default()
        }
    }

    /// A repository that cannot tell a file's size without reading it.
    pub fn hiding_sizes() -> Self {
        Self {
            hides_sizes: true,
            ..Self::default()
        }
    }

    /// Store `content` at `path` past the refusal, as a file that exists
    /// behind a link: listed by `glob`, refused by `read_file`.
    pub fn put_unreadable(&self, path: impl Into<PathBuf>, content: &[u8]) {
        self.files
            .write()
            .expect("test repository lock")
            .insert(path.into(), content.to_vec());
    }

    /// Delete `path`, as another program would.
    pub fn remove(&self, path: impl AsRef<Path>) {
        self.files
            .write()
            .expect("test repository lock")
            .remove(path.as_ref());
    }

    /// How many times `read_file` was called.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn refuse(&self, path: &Path) -> Result<(), RepoError> {
        match &self.refused_prefix {
            Some(prefix) if path.starts_with(prefix) => Err(RepoError::PathRefused {
                path: path.to_path_buf(),
                reason: format!(
                    "symbolic links and reparse points are not allowed ({})",
                    prefix.display()
                ),
            }),
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl Repository for TestRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let path = validate_workspace_path(path)?;
        self.refuse(&path)?;
        self.files
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .get(&path)
            .cloned()
            .ok_or(RepoError::FileNotFound(path))
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        let path = validate_workspace_path(path)?;
        self.refuse(&path)?;
        if self.hides_sizes {
            return Ok(None);
        }
        self.files
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .get(&path)
            .map(|content| Some(content.len() as u64))
            .ok_or(RepoError::FileNotFound(path))
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        self.refuse(&path)?;
        self.files
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .insert(path, content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .iter()
            .filter(|(path, _)| {
                scope.is_empty()
                    || scope.iter().any(|item| {
                        item == Path::new(".") || **path == *item || path.starts_with(item)
                    })
            })
            .map(|(path, content)| (path.clone(), content.clone()))
            .collect::<HashMap<_, _>>();
        let id = SnapshotId::new();
        let entries = files
            .iter()
            .map(|(path, content)| {
                (
                    path.to_string_lossy().to_string(),
                    FileEntry {
                        hash: content_hash(content),
                        size: content.len() as u64,
                    },
                )
            })
            .collect();
        self.snapshots
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .insert(id, files);
        Ok(RepoSnapshot {
            id,
            parent: None,
            files: entries,
        })
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        for change in &proposal.changes {
            validate_workspace_path(Path::new(&change.path))?;
        }
        self.proposals
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let proposal = self
            .proposals
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .remove(&proposal_id)
            .ok_or(RepoError::ProposalNotFound(proposal_id))?;
        let mut files = self
            .files
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?;
        for change in proposal.changes {
            let path = validate_workspace_path(Path::new(&change.path))?;
            match change.change_type {
                ChangeType::Create | ChangeType::Modify => {
                    files.insert(path, change.new_content);
                }
                ChangeType::Delete => {
                    files.remove(&path);
                }
                ChangeType::Rename => {
                    return Err(RepoError::InvalidPath {
                        path,
                        reason: "rename is unsupported".into(),
                    });
                }
            }
        }
        Ok(CommitId::new())
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        let files = self
            .snapshots
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "unknown test snapshot".into(),
            })?;
        *self
            .files
            .write()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))? = files;
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        Ok(self
            .files
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .contains_key(&path))
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let matcher = globset::Glob::new(pattern)
            .map_err(|error| RepoError::InvalidGlobPattern(error.to_string()))?
            .compile_matcher();
        Ok(self
            .files
            .read()
            .map_err(|error| RepoError::LockPoisoned(error.to_string()))?
            .keys()
            .filter(|path| matcher.is_match(path))
            .cloned()
            .collect())
    }

    async fn diff(
        &self,
        _from: &SnapshotId,
        _to: &SnapshotId,
    ) -> Result<Vec<FileChange>, RepoError> {
        Ok(Vec::new())
    }
}
