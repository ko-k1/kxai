use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, RepoSnapshot};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId, TaskId};
use koteli_shared::task::Task;

use crate::tool::TurnTransaction;

#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
    /// Take a snapshot of no files, with a real snapshot id a commit can use.
    ///
    /// WHY: a policy can allow no existing files while a turn may still stage
    /// a new one; `snapshot(&[])` means the whole project and would read every
    /// ignored file. Implementations that do not specialize this fall back to
    /// the whole-project snapshot.
    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.snapshot(&[]).await
    }
    /// The size in bytes of the file at `path`, when the repository can tell
    /// it without reading the file; `None` when it cannot.
    ///
    /// WHY: a search skips a file too large to search, and must not read
    /// gigabytes into memory to learn that (I-099 S3). It refuses what
    /// `read_file` refuses, so a size is never told for a file the caller
    /// could not read. Implementations that cannot tell answer `None`, and
    /// the caller reads the file as before.
    async fn file_len(&self, _path: &Path) -> Result<Option<u64>, RepoError> {
        Ok(None)
    }
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError>;
    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError>;
    async fn exists(&self, path: &Path) -> Result<bool, RepoError>;
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError>;
    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError>;
}

/// A per-worker write overlay. Reads fall through to the shared repository,
/// except for files pinned at the version another task's commit replaced
/// (see [`Self::pin`]), while writes remain private until the workflow
/// validates and commits them.
/// Each staged change is based on the version of its file the overlay last
/// read from the base, or, for a file never read, the version at its first
/// write; [`Self::pending_changes`] carries that version's hash.
pub struct WorkspaceRepository {
    base: Arc<dyn Repository>,
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
    tombstones: RwLock<HashSet<PathBuf>>,
    originals: RwLock<HashMap<PathBuf, Option<String>>>,
    pins: RwLock<Pins>,
    bases: RwLock<Bases>,
}

/// The largest file whose base version an overlay keeps for a merge
/// ([`WorkspaceRepository::change_bases`]); a larger one is not merged.
pub const MERGE_BASE_MAX_BYTES: usize = 32 * 1024;

/// At most this many bytes of base versions per overlay; past it, files
/// read later keep none and are not merged.
pub const BASE_BYTES_CAP: usize = 4 * 1024 * 1024;

/// The bytes of the version each file's original hash names, by path, for
/// files of at most [`MERGE_BASE_MAX_BYTES`].
///
/// WHY bytes, not just the hash: a change whose file moved on can be
/// merged onto the new version only from the version it was made from,
/// and once the file moved on nothing else holds those bytes (I-036 B1).
#[derive(Default)]
struct Bases {
    files: HashMap<PathBuf, Vec<u8>>,
    bytes: usize,
}

impl Bases {
    /// Keep `content` as `path`'s base, replacing what it had, when it fits.
    fn keep(&mut self, path: &Path, content: &[u8]) {
        self.forget(path);
        if content.len() > MERGE_BASE_MAX_BYTES || self.bytes + content.len() > BASE_BYTES_CAP {
            return;
        }
        self.bytes += content.len();
        self.files.insert(path.to_path_buf(), content.to_vec());
    }

    fn forget(&mut self, path: &Path) {
        if let Some(old) = self.files.remove(path) {
            self.bytes -= old.len();
        }
    }
}

/// At most this many bytes of pinned versions per overlay; a pin that would
/// pass it drops the overlay's pins first.
///
/// WHY drop rather than refuse: a long attempt during a large commit must
/// not hold memory without bound, and dropping all pins at once keeps the
/// view whole (the current base) instead of half pinned.
pub const PIN_BYTES_CAP: usize = 32 * 1024 * 1024;

/// The versions files held before commits made while this overlay's worker
/// ran, by path, so its reads stay on one version until it advances.
#[derive(Default)]
struct Pins {
    files: HashMap<PathBuf, Pin>,
    bytes: usize,
    /// Pinned files the worker read, which no stale-read notice names: the
    /// commit's notice was decided before these reads.
    read: HashSet<PathBuf>,
}

/// What [`WorkspaceRepository::advance`] dropped.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Advanced {
    /// How many pins it dropped.
    pub dropped: usize,
    /// The pinned files the worker read since it last advanced, sorted and
    /// `/`-separated: what it read of them is now out of date.
    pub read: Vec<String>,
}

struct Pin {
    /// The commit whose change replaced this version.
    commit: u64,
    /// `None` when the file did not exist before the commit.
    content: Option<Arc<[u8]>>,
}

impl Pin {
    fn len(&self) -> usize {
        self.content.as_ref().map_or(0, |content| content.len())
    }
}

impl WorkspaceRepository {
    pub fn new(base: Arc<dyn Repository>) -> Self {
        Self {
            base,
            files: RwLock::new(HashMap::new()),
            tombstones: RwLock::new(HashSet::new()),
            originals: RwLock::new(HashMap::new()),
            pins: RwLock::new(Pins::default()),
            bases: RwLock::new(Bases::default()),
        }
    }

    /// Keep `content`, what `path` holds before `commit` replaces it
    /// (`None`: it does not exist yet), as the version this overlay reads
    /// until [`Self::advance`]. Returns whether it was pinned: a path this
    /// overlay staged, or already pinned by an earlier commit, keeps what
    /// it has.
    ///
    /// INVARIANT: called before the commit writes `path`, so no read of
    /// this overlay sees the new version first.
    pub fn pin(
        &self,
        commit: u64,
        path: &Path,
        content: Option<Arc<[u8]>>,
    ) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        if self.is_staged(&path)? {
            return Ok(false);
        }
        let mut pins = self.pins.write().map_err(workspace_lock("pin write"))?;
        if pins.files.contains_key(&path) {
            return Ok(false);
        }
        let pin = Pin { commit, content };
        if pins.bytes + pin.len() > PIN_BYTES_CAP {
            tracing::warn!(
                pinned = pins.files.len(),
                bytes = pins.bytes,
                "pinned versions pass the cap; the worker sees the current files early"
            );
            // WHY keep `read`: what the worker read of them is still out of
            // date, and its next turn must be told.
            pins.files.clear();
            pins.bytes = 0;
            if pin.len() > PIN_BYTES_CAP {
                return Ok(false);
            }
        }
        pins.bytes += pin.len();
        pins.files.insert(path, pin);
        Ok(true)
    }

    /// Drop the pins `commit` set: it failed, so the files still hold them.
    pub fn unpin(&self, commit: u64) -> Result<(), RepoError> {
        let mut pins = self.pins.write().map_err(workspace_lock("unpin write"))?;
        let mut freed = 0;
        let mut unpinned = Vec::new();
        pins.files.retain(|path, pin| {
            let keep = pin.commit != commit;
            if !keep {
                freed += pin.len();
                unpinned.push(path.clone());
            }
            keep
        });
        pins.bytes -= freed;
        // WHY: those bytes are still the files' current version.
        for path in unpinned {
            pins.read.remove(&path);
        }
        Ok(())
    }

    /// Drop every pin, so reads see the files as they are now: the
    /// worker's next model turn starts on the current version.
    pub fn advance(&self) -> Result<Advanced, RepoError> {
        let mut pins = self.pins.write().map_err(workspace_lock("advance write"))?;
        let mut read: Vec<String> = pins
            .read
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        read.sort();
        let dropped = pins.files.len();
        *pins = Pins::default();
        Ok(Advanced { dropped, read })
    }

    /// Note that the worker read the pinned version of `path`.
    fn served_pin(&self, path: &Path) -> Result<(), RepoError> {
        let mut pins = self.pins.write().map_err(workspace_lock("served pin"))?;
        if pins.files.contains_key(path) {
            pins.read.insert(path.to_path_buf());
        }
        Ok(())
    }

    /// The pinned version of `path`: `Some(None)` when it was pinned as
    /// absent, `None` when it is not pinned.
    fn pinned(&self, path: &Path) -> Result<Option<Option<Arc<[u8]>>>, RepoError> {
        Ok(self
            .pins
            .read()
            .map_err(workspace_lock("pin read"))?
            .files
            .get(path)
            .map(|pin| pin.content.clone()))
    }

    fn is_staged(&self, path: &Path) -> Result<bool, RepoError> {
        Ok(self
            .files
            .read()
            .map_err(workspace_lock("staged check"))?
            .contains_key(path)
            || self
                .tombstones
                .read()
                .map_err(workspace_lock("staged tombstone check"))?
                .contains(path))
    }

    async fn remember_original(&self, path: &Path) -> Result<(), RepoError> {
        if self
            .originals
            .read()
            .map_err(workspace_lock("original read"))?
            .contains_key(path)
        {
            return Ok(());
        }
        // WHY the pin first: a write is based on the version the worker
        // sees, and the commit check then refuses it if the file moved on.
        let content: Option<Vec<u8>> = match self.pinned(path)? {
            Some(pinned) => pinned.map(|content| content.to_vec()),
            None if self.base.exists(path).await? => Some(self.base.read_file(path).await?),
            None => None,
        };
        let original = content.as_ref().map(|content| content_hash(content));
        if let Some(content) = &content {
            self.bases
                .write()
                .map_err(workspace_lock("base write"))?
                .keep(path, content);
        }
        self.originals
            .write()
            .map_err(workspace_lock("original write"))?
            .entry(path.to_path_buf())
            .or_insert(original);
        Ok(())
    }

    /// Record the base version a read returned as the one this overlay's
    /// change to `path` is based on, unless the path is already staged.
    ///
    /// WHY: the original is what the commit expects on disk. Taken at the
    /// first write, it would be whatever the file held then, so an edit made
    /// between a read and a write that rewrites the file from that read would
    /// be overwritten without a conflict. The latest read wins: a turn that
    /// reads again after another writer committed edits the newer version.
    /// The staged check covers a write that landed while the base read was in
    /// flight; a read of an already staged path never reaches the base.
    fn remember_read(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let staged = self
            .files
            .read()
            .map_err(workspace_lock("read staged files"))?
            .contains_key(path)
            || self
                .tombstones
                .read()
                .map_err(workspace_lock("read staged tombstones"))?
                .contains(path);
        if !staged {
            self.originals
                .write()
                .map_err(workspace_lock("read original write"))?
                .insert(path.to_path_buf(), Some(content_hash(content)));
            self.bases
                .write()
                .map_err(workspace_lock("read base write"))?
                .keep(path, content);
        }
        Ok(())
    }

    /// Read `path` as [`Repository::read_file`] does, without recording the
    /// version read as the one a change to it is based on.
    ///
    /// WHY: a reader that copies files for something other than the turn's
    /// model, such as the shell's private copy of the workspace, has not
    /// shown the model that version; recording it would move the check a
    /// later rewrite from the model's own read is committed against.
    pub async fn read_unrecorded(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.read(path, false).await
    }

    /// Base this overlay's change to `path` on `content`, the version the
    /// change was made from, unless the path is already staged; see
    /// [`Self::read_unrecorded`].
    pub fn base_on(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        self.remember_read(&path, content)
    }

    async fn read(&self, path: &Path, record: bool) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        if self
            .tombstones
            .read()
            .map_err(workspace_lock("read tombstone"))?
            .contains(&path)
        {
            return Err(RepoError::FileNotFound(path));
        }
        if let Some(content) = self
            .files
            .read()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("workspace read lock poisoned: {error:?}"))
            })?
            .get(&path)
            .cloned()
        {
            return Ok(content);
        }
        let content = match self.pinned(&path)? {
            Some(Some(pinned)) => {
                if record {
                    self.served_pin(&path)?;
                }
                pinned.to_vec()
            }
            Some(None) => return Err(RepoError::FileNotFound(path)),
            None => self.base.read_file(&path).await?,
        };
        if record {
            self.remember_read(&path, &content)?;
        }
        Ok(content)
    }

    /// Stage deletion of a repository-relative file.
    pub async fn delete_file(&self, path: &Path) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        self.remember_original(&path).await?;
        if self
            .originals
            .read()
            .map_err(workspace_lock("delete original read"))?
            .get(&path)
            .is_some_and(Option::is_none)
        {
            return Err(RepoError::FileNotFound(path));
        }
        self.files
            .write()
            .map_err(workspace_lock("delete file write"))?
            .remove(&path);
        self.tombstones
            .write()
            .map_err(workspace_lock("tombstone write"))?
            .insert(path);
        Ok(())
    }

    /// Put a sub-task's validated `changes` in this overlay, each based on
    /// the version the sub-task changed (I-012).
    ///
    /// WHY its hash, not the base's now: the sub-task's checks ran on the
    /// version it read; if the project moved on since, this overlay's
    /// commit must conflict rather than land the sub-task's edit over a
    /// version nobody checked.
    pub fn stage(&self, changes: &[FileChange]) -> Result<(), RepoError> {
        let mut paths = Vec::with_capacity(changes.len());
        for change in changes {
            paths.push(validate_workspace_path(Path::new(&change.path))?);
        }
        let mut files = self.files.write().map_err(workspace_lock("stage files"))?;
        let mut tombstones = self
            .tombstones
            .write()
            .map_err(workspace_lock("stage tombstones"))?;
        let mut originals = self
            .originals
            .write()
            .map_err(workspace_lock("stage originals"))?;
        let mut bases = self.bases.write().map_err(workspace_lock("stage bases"))?;
        for (path, change) in paths.into_iter().zip(changes) {
            // WHY no base: the sub-task's base bytes are not in hand, and
            // its checks ran on that version only.
            bases.forget(&path);
            originals.insert(path.clone(), change.old_hash.clone());
            if change.change_type == ChangeType::Delete {
                files.remove(&path);
                tombstones.insert(path);
            } else {
                tombstones.remove(&path);
                files.insert(path, change.new_content.clone());
            }
        }
        Ok(())
    }

    /// Return staged create, modify, and delete operations with the
    /// optimistic hash of the base version each change is based on.
    pub fn pending_changes(&self) -> Result<Vec<FileChange>, RepoError> {
        let files = self.files.read().map_err(workspace_lock("pending files"))?;
        let tombstones = self
            .tombstones
            .read()
            .map_err(workspace_lock("pending tombstones"))?;
        let originals = self
            .originals
            .read()
            .map_err(workspace_lock("pending originals"))?;
        let mut paths: HashSet<_> = files.keys().chain(tombstones.iter()).cloned().collect();
        let mut paths: Vec<_> = paths.drain().collect();
        paths.sort();
        let mut changes = Vec::with_capacity(paths.len());
        for path in paths {
            let old_hash = originals.get(&path).cloned().flatten();
            if tombstones.contains(&path) {
                if old_hash.is_some() {
                    changes.push(FileChange {
                        path: path.to_string_lossy().replace('\\', "/"),
                        old_hash,
                        new_content: Vec::new(),
                        change_type: ChangeType::Delete,
                    });
                }
                continue;
            }
            let content = files.get(&path).cloned().unwrap_or_default();
            if old_hash.as_deref() == Some(content_hash(&content).as_str()) {
                continue;
            }
            changes.push(FileChange {
                path: path.to_string_lossy().replace('\\', "/"),
                change_type: if old_hash.is_some() {
                    ChangeType::Modify
                } else {
                    ChangeType::Create
                },
                old_hash,
                new_content: content,
            });
        }
        Ok(changes)
    }

    /// The changes that take [`Self::pending_changes`] back once committed:
    /// a create becomes a delete, a modify restores the base bytes, and a
    /// delete recreates them. Each carries the staged content's hash as its
    /// `old_hash`, so applying it later conflicts if the file moved on.
    ///
    /// WHY: the overlay remembers only the hashes of the originals; the bytes
    /// are read from the base here, before the commit replaces them, and
    /// checked against the remembered hash.
    pub async fn inverse_of_pending(&self) -> Result<Vec<FileChange>, RepoError> {
        let pending = self.pending_changes()?;
        let mut inverse = Vec::with_capacity(pending.len());
        for change in pending {
            let path = PathBuf::from(&change.path);
            let staged_hash = || Some(content_hash(&change.new_content));
            let original = match change.change_type {
                ChangeType::Create => None,
                _ => {
                    let bytes = self.base.read_file(&path).await?;
                    if change.old_hash.as_deref() != Some(content_hash(&bytes).as_str()) {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: "changed since the turn first touched it".into(),
                        });
                    }
                    Some(bytes)
                }
            };
            inverse.push(match (change.change_type, original) {
                (ChangeType::Delete, Some(bytes)) => FileChange {
                    path: change.path,
                    old_hash: None,
                    new_content: bytes,
                    change_type: ChangeType::Create,
                },
                (_, Some(bytes)) => FileChange {
                    old_hash: staged_hash(),
                    path: change.path,
                    new_content: bytes,
                    change_type: ChangeType::Modify,
                },
                (_, None) => FileChange {
                    old_hash: staged_hash(),
                    path: change.path,
                    new_content: Vec::new(),
                    change_type: ChangeType::Delete,
                },
            });
        }
        Ok(inverse)
    }

    /// Paths this overlay has written or deleted since it was last cleared,
    /// sorted, whether or not their staged content differs from the base.
    ///
    /// WHY: a staged path reads back from the overlay, not the base, so work
    /// committed to the base underneath it is invisible to this turn and its
    /// commit would conflict. Callers that let other writers commit into the
    /// same files mid-turn must check this, not [`Self::pending_changes`],
    /// which omits writes that restored the original content.
    pub fn staged_paths(&self) -> Result<Vec<PathBuf>, RepoError> {
        let files = self.files.read().map_err(workspace_lock("staged files"))?;
        let tombstones = self
            .tombstones
            .read()
            .map_err(workspace_lock("staged tombstones"))?;
        let mut paths: Vec<_> = files.keys().chain(tombstones.iter()).cloned().collect();
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// The bytes the last read of `path` kept as the base of a change to it
    /// (the version the turn or worker saw), when this overlay kept them.
    pub fn read_base(&self, path: &Path) -> Result<Option<Vec<u8>>, RepoError> {
        let bases = self.bases.read().map_err(workspace_lock("base read"))?;
        Ok(bases.files.get(path).cloned())
    }

    /// The version each modified file's change was made from, by
    /// `/`-separated path, for the files whose bytes this overlay kept (at
    /// most [`MERGE_BASE_MAX_BYTES`] each, [`BASE_BYTES_CAP`] in all).
    /// Created and deleted files have none.
    ///
    /// WHY checked against the original hash: the bytes must be exactly
    /// the version the commit expects, or a merge would rebuild the change
    /// on a version it was not made from.
    pub fn change_bases(&self) -> Result<BTreeMap<String, Vec<u8>>, RepoError> {
        let files = self.files.read().map_err(workspace_lock("base files"))?;
        let originals = self
            .originals
            .read()
            .map_err(workspace_lock("base originals"))?;
        let bases = self.bases.read().map_err(workspace_lock("base read"))?;
        Ok(files
            .keys()
            .filter_map(|path| {
                let hash = originals.get(path)?.as_ref()?;
                let base = bases.files.get(path)?;
                (content_hash(base) == *hash)
                    .then(|| (path.to_string_lossy().replace('\\', "/"), base.clone()))
            })
            .collect())
    }

    /// The files this overlay read from the base and has not written or
    /// deleted, each with the hash of the version it last read, by path.
    ///
    /// WHY: what an agent read shaped the change it staged, so a commit is
    /// sound only while those files still hold what it read; see
    /// [`FileRead`].
    pub fn unstaged_reads(&self) -> Result<Vec<FileRead>, RepoError> {
        let staged: HashSet<PathBuf> = self.staged_paths()?.into_iter().collect();
        let originals = self
            .originals
            .read()
            .map_err(workspace_lock("read originals"))?;
        let mut reads: Vec<FileRead> = originals
            .iter()
            .filter(|(path, _)| !staged.contains(*path))
            .filter_map(|(path, hash)| {
                Some(FileRead {
                    path: path.to_string_lossy().replace('\\', "/"),
                    hash: hash.clone()?,
                })
            })
            .collect();
        reads.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(reads)
    }

    /// The hash of the base version this overlay last read of `path`, or
    /// based its change to it on; `None` when it never read the file or
    /// the file did not exist then.
    pub fn read_hash(&self, path: &str) -> Result<Option<String>, RepoError> {
        Ok(self
            .originals
            .read()
            .map_err(workspace_lock("read originals"))?
            .get(Path::new(path))
            .cloned()
            .flatten())
    }

    pub fn clear_pending(&self) -> Result<(), RepoError> {
        self.files
            .write()
            .map_err(workspace_lock("clear files"))?
            .clear();
        self.tombstones
            .write()
            .map_err(workspace_lock("clear tombstones"))?
            .clear();
        self.originals
            .write()
            .map_err(workspace_lock("clear originals"))?
            .clear();
        Ok(())
    }
}

/// A repository file an agent read and did not change, with the hash of the
/// version it read. A commit checks that the file still holds it.
///
/// WHY: the hash on a [`FileChange`] covers only the files a change writes;
/// a change made from an older version of a file it only read would commit
/// unnoticed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRead {
    /// Repository-relative, `/`-separated.
    pub path: String,
    pub hash: String,
}

fn workspace_lock<T>(
    operation: &'static str,
) -> impl FnOnce(std::sync::PoisonError<T>) -> RepoError {
    move |error| RepoError::LockPoisoned(format!("workspace {operation} lock poisoned: {error:?}"))
}

pub fn content_hash(content: &[u8]) -> String {
    blake3::hash(content).to_hex().to_string()
}

/// Returns whether a repository-relative path addresses Koteli's private
/// content-addressed store. The comparison is ASCII case-insensitive so the
/// policy is identical on case-sensitive and case-insensitive filesystems.
pub fn is_reserved_repository_path(path: &Path) -> bool {
    let mut components = path.components().filter_map(|component| match component {
        Component::Normal(part) => Some(part.to_string_lossy()),
        _ => None,
    });
    matches!(
        (components.next(), components.next()),
        (Some(first), Some(second))
            if first.eq_ignore_ascii_case(".koteli")
                && second.eq_ignore_ascii_case("store")
    )
}

pub fn validate_workspace_path(path: &Path) -> Result<PathBuf, RepoError> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be a non-empty repository-relative path".into(),
        });
    }

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let name = part.to_str().ok_or_else(|| RepoError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "repository paths must be valid Unicode".into(),
                })?;
                validate_portable_component(name, path)?;
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RepoError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "path traversal is not allowed".into(),
                });
            }
        }
    }

    if normalized.as_os_str().is_empty() || is_reserved_repository_path(&normalized) {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path targets repository-internal storage".into(),
        });
    }
    Ok(normalized)
}

fn validate_portable_component(name: &str, path: &Path) -> Result<(), RepoError> {
    if name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|character| character.is_ascii_control() || r#"<>:"\|?*"#.contains(character))
    {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: format!("path component {name:?} is not portable across supported platforms"),
        });
    }

    let device_stem = name.split('.').next().unwrap_or(name);
    let reserved_device = matches!(
        device_stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved_device {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: format!("path component {name:?} is a reserved device name"),
        });
    }
    Ok(())
}

#[async_trait]
impl Repository for WorkspaceRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.read(path, true).await
    }

    /// The size of what [`Self::read_file`] would serve: a staged file's,
    /// a pinned version's, or the base's. WHY not a read: telling a size
    /// records no read and serves no pin, so a search that skips a file
    /// leaves the worker's record of what it saw unchanged.
    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        let path = validate_workspace_path(path)?;
        if self
            .tombstones
            .read()
            .map_err(workspace_lock("size tombstone"))?
            .contains(&path)
        {
            return Err(RepoError::FileNotFound(path));
        }
        if let Some(content) = self
            .files
            .read()
            .map_err(workspace_lock("size"))?
            .get(&path)
        {
            return Ok(Some(content.len() as u64));
        }
        match self.pinned(&path)? {
            Some(Some(pinned)) => Ok(Some(pinned.len() as u64)),
            Some(None) => Err(RepoError::FileNotFound(path)),
            None => self.base.file_len(&path).await,
        }
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        self.remember_original(&path).await?;
        self.files
            .write()
            .map_err(workspace_lock("write"))?
            .insert(path.clone(), content.to_vec());
        self.tombstones
            .write()
            .map_err(workspace_lock("write tombstone"))?
            .remove(&path);
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.base.snapshot(scope).await
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.base.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.base.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.base.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.base.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        if self
            .tombstones
            .read()
            .map_err(workspace_lock("exists tombstone"))?
            .contains(&path)
        {
            return Ok(false);
        }
        if self
            .files
            .read()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("workspace exists lock poisoned: {error:?}"))
            })?
            .contains_key(&path)
        {
            return Ok(true);
        }
        if let Some(pinned) = self.pinned(&path)? {
            return Ok(pinned.is_some());
        }
        self.base.exists(&path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let matcher = globset::Glob::new(pattern)
            .map_err(|error| RepoError::InvalidGlobPattern(error.to_string()))?
            .compile_matcher();
        let mut paths: HashSet<PathBuf> = self.base.glob(pattern).await?.into_iter().collect();
        {
            let pins = self.pins.read().map_err(workspace_lock("glob pins"))?;
            for (path, pin) in &pins.files {
                if pin.content.is_none() {
                    paths.remove(path);
                } else if matcher.is_match(path) {
                    paths.insert(path.clone());
                }
            }
        }
        let files = self.files.read().map_err(|error| {
            RepoError::LockPoisoned(format!("workspace glob lock poisoned: {error:?}"))
        })?;
        paths.extend(files.keys().filter(|path| matcher.is_match(path)).cloned());
        let tombstones = self
            .tombstones
            .read()
            .map_err(workspace_lock("glob tombstones"))?;
        paths.retain(|path| !tombstones.contains(path));
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.base.diff(from, to).await
    }
}

/// Commits a [`WorkspaceRepository`] at the successful end of an agent turn.
pub struct WorkspaceTurnTransaction {
    workspace: Arc<WorkspaceRepository>,
    task_id: TaskId,
    agent_id: AgentId,
    snapshot_on_begin: bool,
    snapshot: tokio::sync::Mutex<Option<RepoSnapshot>>,
}

impl WorkspaceTurnTransaction {
    pub fn new(workspace: Arc<WorkspaceRepository>, task_id: TaskId, agent_id: AgentId) -> Self {
        Self {
            workspace,
            task_id,
            agent_id,
            snapshot_on_begin: true,
            snapshot: tokio::sync::Mutex::new(None),
        }
    }

    /// Skip the whole-project snapshot at [`TurnTransaction::begin`].
    ///
    /// WHY: a read-only turn cannot stage a change, so a snapshot costs a full
    /// project read/hash for no rollback or base state. A turn that still
    /// stages a change fails its commit closed because no snapshot was taken.
    pub fn without_begin_snapshot(mut self) -> Self {
        self.snapshot_on_begin = false;
        self
    }
}

#[async_trait]
impl TurnTransaction for WorkspaceTurnTransaction {
    async fn begin(&self) -> Result<(), String> {
        self.workspace
            .clear_pending()
            .map_err(|error| error.to_string())?;
        if !self.snapshot_on_begin {
            *self.snapshot.lock().await = None;
            return Ok(());
        }
        let snapshot = self
            .workspace
            .snapshot(&[])
            .await
            .map_err(|error| error.to_string())?;
        *self.snapshot.lock().await = Some(snapshot);
        Ok(())
    }

    async fn commit(&self) -> Result<(), String> {
        let changes = self
            .workspace
            .pending_changes()
            .map_err(|error| error.to_string())?;
        if changes.is_empty() {
            self.workspace
                .clear_pending()
                .map_err(|error| error.to_string())?;
            *self.snapshot.lock().await = None;
            return Ok(());
        }
        let snapshot = self
            .snapshot
            .lock()
            .await
            .clone()
            .ok_or_else(|| "workspace transaction was not begun".to_string())?;
        let proposal_id = ProposalId::new();
        self.workspace
            .propose_change(ChangeProposal {
                id: proposal_id,
                task_id: self.task_id,
                agent_id: self.agent_id,
                based_on_snapshot: snapshot.id,
                changes,
                reasoning: "successful conversational agent turn".into(),
            })
            .await
            .map_err(|error| error.to_string())?;
        self.workspace
            .commit(proposal_id)
            .await
            .map_err(|error| error.to_string())?;
        self.workspace
            .clear_pending()
            .map_err(|error| error.to_string())?;
        *self.snapshot.lock().await = None;
        Ok(())
    }

    async fn rollback(&self) -> Result<(), String> {
        self.workspace
            .clear_pending()
            .map_err(|error| error.to_string())?;
        *self.snapshot.lock().await = None;
        Ok(())
    }
}

pub fn enforce_task_scope(
    task: &Task,
    changes: &[FileChange],
    agent_id: AgentId,
) -> Result<(), RepoError> {
    for change in changes {
        let path = PathBuf::from(&change.path);
        if !task.can_write_path(&path) {
            return Err(RepoError::WriteDenied {
                path,
                agent: agent_id,
                capability: koteli_shared::capability::Capability {
                    resource: koteli_shared::capability::ResourcePattern("*".into()),
                    actions: vec![koteli_shared::capability::Action::Write],
                },
            });
        }
    }
    if task.writable_paths().is_empty() && !changes.is_empty() {
        return Err(RepoError::WriteDenied {
            path: PathBuf::from("<empty-scope>"),
            agent: agent_id,
            capability: koteli_shared::capability::Capability {
                resource: koteli_shared::capability::ResourcePattern("*".into()),
                actions: vec![koteli_shared::capability::Action::Write],
            },
        });
    }
    for change in changes {
        if matches!(change.change_type, koteli_shared::event::ChangeType::Rename) {
            return Err(RepoError::SemanticConflict {
                affected_traits: vec![],
                impacted_agents: vec![agent_id],
            });
        }
    }
    Ok(())
}

/// The project as a step of a split task sees it once the steps it waits
/// for staged their changes: their files read as staged, everything else
/// from the project (I-051 S4b).
///
/// WHY read-only over the base: nothing of a split task reaches the project
/// until its coordinator's one commit, so this layer never writes; writes,
/// commits, and snapshots go to the base as they would without it.
pub struct StagedBase {
    base: Arc<dyn Repository>,
    /// Staged contents by path; `None` for a file a step deleted.
    staged: HashMap<PathBuf, Option<Vec<u8>>>,
}

impl StagedBase {
    /// `base` with `changes` laid over it.
    pub fn new(base: Arc<dyn Repository>, changes: &[FileChange]) -> Self {
        let staged = changes
            .iter()
            .map(|change| {
                let content =
                    (change.change_type != ChangeType::Delete).then(|| change.new_content.clone());
                (PathBuf::from(change.path.replace('\\', "/")), content)
            })
            .collect();
        Self { base, staged }
    }

    fn staged(&self, path: &Path) -> Option<&Option<Vec<u8>>> {
        self.staged.get(path).or_else(|| {
            self.staged
                .get(&PathBuf::from(path.to_string_lossy().replace('\\', "/")))
        })
    }
}

#[async_trait]
impl Repository for StagedBase {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        match self.staged(path) {
            Some(Some(content)) => Ok(content.clone()),
            Some(None) => Err(RepoError::FileNotFound(path.to_path_buf())),
            None => self.base.read_file(path).await,
        }
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        match self.staged(path) {
            Some(Some(content)) => Ok(Some(content.len() as u64)),
            Some(None) => Err(RepoError::FileNotFound(path.to_path_buf())),
            None => self.base.file_len(path).await,
        }
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.base.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.base.snapshot(scope).await
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.base.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.base.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.base.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.base.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        match self.staged(path) {
            Some(content) => Ok(content.is_some()),
            None => self.base.exists(path).await,
        }
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let mut found = self.base.glob(pattern).await?;
        found.retain(|path| !matches!(self.staged(path), Some(None)));
        let matcher = globset::Glob::new(pattern)
            .ok()
            .map(|glob| glob.compile_matcher());
        for (path, content) in &self.staged {
            if content.is_some()
                && !found.contains(path)
                && matcher
                    .as_ref()
                    .is_some_and(|matcher| matcher.is_match(path))
            {
                found.push(path.clone());
            }
        }
        found.sort();
        Ok(found)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.base.diff(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::Utc;
    use koteli_shared::event::{ChangeType, FileChange};
    use koteli_shared::id::{AgentId, TaskId};
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use super::{enforce_task_scope, validate_workspace_path};

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "scope test".into(),
            kind: "implement".into(),
            state: TaskState::Queued,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[test]
    fn scope_check_allows_in_scope_write() {
        let result = enforce_task_scope(
            &task(),
            &[FileChange {
                path: "src/lib.rs".into(),
                old_hash: None,
                new_content: b"ok".to_vec(),
                change_type: ChangeType::Modify,
            }],
            AgentId::new(),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn scope_check_rejects_out_of_scope_write() {
        let result = enforce_task_scope(
            &task(),
            &[FileChange {
                path: "src/other.rs".into(),
                old_hash: None,
                new_content: b"nope".to_vec(),
                change_type: ChangeType::Modify,
            }],
            AgentId::new(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn workspace_paths_reserve_internal_storage_on_every_platform() {
        for path in [".koteli/store/blob", ".KOTELI/STORE/blob", ".KoTeLi/StOrE"] {
            assert!(validate_workspace_path(Path::new(path)).is_err(), "{path}");
        }
        assert!(validate_workspace_path(Path::new(".koteli/storehouse/file")).is_ok());
    }

    #[test]
    fn workspace_paths_reject_non_portable_components() {
        for path in [
            "src/file:stream",
            "src/trailing.",
            "src/trailing ",
            "src/CON",
            "src/com1.txt",
            "src/name?.rs",
        ] {
            assert!(validate_workspace_path(Path::new(path)).is_err(), "{path}");
        }
        #[cfg(not(windows))]
        assert!(validate_workspace_path(Path::new("src/back\\slash")).is_err());
        assert!(validate_workspace_path(Path::new("src/console.rs")).is_ok());
    }
}
