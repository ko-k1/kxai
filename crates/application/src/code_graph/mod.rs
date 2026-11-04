//! The project's code graph, kept current for chat turns.
//!
//! WHY here: indexing reads the project's files and runs CPU-bound parsing
//! off the async runtime, while `koteli-semantic` stays pure. The daemon owns
//! one service for its project, and every turn queries it through the tools
//! in [`tools`].

mod cache;
mod coupling;
mod projection;
mod tools;

pub(crate) use tools::{definitions, turn_tools};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use koteli_infrastructure::tools::{AgentIgnorePolicy, SourceFile, source_files};
use koteli_semantic::{CodeIndex, FileStamp, FileSymbols, extract_rust};
use tokio::sync::{Mutex, RwLock, RwLockReadGuard};
use tokio::task::JoinHandle;
use tracing::{info, warn};

/// Longest source file indexed, in bytes.
///
/// WHY: the cap a worker applies to one context file; larger Rust files are
/// generated code or data, and parse time grows with size.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Most files one project indexes.
///
/// WHY: bounds the index's memory and the stat walk every refresh makes.
const MAX_FILES: usize = 20_000;

/// Longest one file may take to parse.
///
/// WHY: indexed source is untrusted, and one pathological file must not
/// stall every turn's refresh.
pub(crate) const PARSE_BUDGET: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum CodeGraphError {
    #[error("the project's agent access policy is unavailable: {0}")]
    Policy(String),
    #[error("{0}")]
    Listing(String),
    #[error("the indexing worker failed: {0}")]
    Worker(String),
    #[error("the code graph is shut down")]
    Closed,
}

/// What the index holds after a refresh.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IndexStatus {
    /// Files in the index.
    pub files: usize,
    /// Listed files left out: too large, unreadable, not UTF-8, or too slow
    /// to parse.
    pub skipped: usize,
    /// The listing stopped at the file cap.
    pub truncated: bool,
}

/// The daemon's code graph of one project.
#[derive(Clone)]
pub struct CodeGraphService {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    /// Where the index is kept between daemon runs, when it is.
    cache: Option<PathBuf>,
    /// The index changed since it was last loaded or saved.
    dirty: AtomicBool,
    /// Held for a whole save, so two never write the file at once.
    saving: Mutex<()>,
    index: RwLock<CodeIndex>,
    /// Held for a whole refresh. It maps files that could not be indexed to
    /// the stamp they failed at, so each is retried only once it changes.
    refresh: Mutex<HashMap<String, FileStamp>>,
    /// Set once the daemon shuts down; a refresh stops between files.
    ///
    /// WHY: a runtime being dropped waits for blocking work, and a whole
    /// project's parse must not hold the daemon's exit.
    closed: Arc<AtomicBool>,
}

impl CodeGraphService {
    /// A code graph of the Rust files under `root`, empty until the first
    /// refresh.
    pub fn new(root: PathBuf) -> Self {
        Self::build(root, None)
    }

    /// A code graph of the Rust files under `root` that starts from the
    /// index stored at `cache`, and stores its index there again.
    pub fn with_cache(root: PathBuf, cache: PathBuf) -> Self {
        Self::build(root, Some(cache))
    }

    fn build(root: PathBuf, cache: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                root,
                cache,
                dirty: AtomicBool::new(false),
                saving: Mutex::new(()),
                index: RwLock::new(CodeIndex::new()),
                refresh: Mutex::new(HashMap::new()),
                closed: Arc::new(AtomicBool::new(false)),
            }),
        }
    }

    /// Whether `other` is this same graph, not merely one of the same root.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Build the index in the background, so the first query — a chat tool
    /// or a worker's code map — finds it ready instead of starting it.
    ///
    /// WHY at daemon start: a worker waits only briefly for a refresh, so
    /// without a warm index the first task after a start gets no map.
    pub fn warm(&self) -> JoinHandle<()> {
        let graph = self.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let root = graph.root().display().to_string();
            let cached = graph.load_cache().await;
            match graph.refresh().await {
                Ok(status) => {
                    info!(
                        %root,
                        files = status.files,
                        cached,
                        skipped = status.skipped,
                        truncated = status.truncated,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "code graph index built"
                    );
                    graph.save().await;
                }
                Err(CodeGraphError::Closed) => {}
                Err(error) => warn!(%root, %error, "code graph warm-up failed; queries retry"),
            }
        })
    }

    /// Start from the stored index, unless a refresh already filled this
    /// one; returns how many files it brought.
    async fn load_cache(&self) -> usize {
        let Some(path) = self.inner.cache.clone() else {
            return 0;
        };
        // WHY under the refresh lock: a query's refresh waits for the load
        // rather than parsing what the load is about to bring.
        let _refresh = self.inner.refresh.lock().await;
        if !self.inner.index.read().await.is_empty() {
            return 0;
        }
        let shown = path.display().to_string();
        let loaded = tokio::task::spawn_blocking(move || cache::load(&path)).await;
        match loaded {
            Ok(Ok(Some(index))) => {
                let files = index.len();
                *self.inner.index.write().await = index;
                files
            }
            Ok(Ok(None)) => 0,
            Ok(Err(error)) => {
                warn!(cache = %shown, %error, "the stored code graph is ignored and rebuilt");
                0
            }
            Err(error) => {
                warn!(cache = %shown, %error, "the stored code graph could not be loaded");
                0
            }
        }
    }

    /// Store the index for the next daemon run, when it changed since it
    /// was loaded or last stored.
    ///
    /// WHY not after every refresh: refreshes run before every query, and
    /// the next start re-parses whatever changed since the last save anyway.
    pub async fn save(&self) {
        let Some(path) = self.inner.cache.clone() else {
            return;
        };
        let _saving = self.inner.saving.lock().await;
        if !self.inner.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let encoded = cache::encode(&*self.inner.index.read().await);
        let shown = path.display().to_string();
        let written = match encoded {
            Ok(bytes) => tokio::task::spawn_blocking(move || cache::write(&path, &bytes))
                .await
                .map_err(|error| error.to_string())
                .and_then(|written| written.map_err(|error| error.to_string())),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = written {
            // WHY marked again: a later save may succeed.
            self.inner.dirty.store(true, Ordering::Release);
            warn!(cache = %shown, %error, "the code graph could not be stored");
        }
    }

    /// Stop indexing for good: a running refresh stops between files and
    /// writes nothing, and later ones fail with [`CodeGraphError::Closed`].
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
    }

    fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Bring the index up to date with the files on disk: parse new and
    /// changed files, drop deleted ones.
    ///
    /// WHY on demand: files change under the daemon from every direction —
    /// turns, tasks, the user's editor — and a stat walk before each query is
    /// cheap next to parsing, which only changed files pay for.
    pub async fn refresh(&self) -> Result<IndexStatus, CodeGraphError> {
        let mut failed = self.inner.refresh.lock().await;
        if self.is_closed() {
            return Err(CodeGraphError::Closed);
        }
        let root = self.inner.root.clone();
        let (listing, crates) = tokio::task::spawn_blocking(move || {
            let policy = AgentIgnorePolicy::load(&root)
                .map_err(|error| CodeGraphError::Policy(error.to_string()))?;
            let listing =
                source_files(&root, &policy, "rs", MAX_FILES).map_err(CodeGraphError::Listing)?;
            let crates = crate_roots(&root, &listing.files);
            Ok::<_, CodeGraphError>((listing, crates))
        })
        .await
        .map_err(|error| CodeGraphError::Worker(error.to_string()))??;

        let listed: HashSet<&str> = listing
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        let (stale, removed): (Vec<SourceFile>, Vec<String>) = {
            let index = self.inner.index.read().await;
            let stale = listing
                .files
                .iter()
                .filter(|file| {
                    let stamp = stamp_of(file);
                    index.stamp(&file.path) != Some(stamp) && failed.get(&file.path) != Some(&stamp)
                })
                .cloned()
                .collect();
            let removed = index
                .paths()
                .filter(|path| !listed.contains(path))
                .map(str::to_owned)
                .collect();
            (stale, removed)
        };
        failed.retain(|path, _| listed.contains(path.as_str()));

        let root = self.inner.root.clone();
        let closed = self.inner.closed.clone();
        let extracted = tokio::task::spawn_blocking(move || {
            stale
                .into_iter()
                .take_while(|_| !closed.load(Ordering::Acquire))
                .map(|file| {
                    let symbols = index_file(&root, &file);
                    (file, symbols)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|error| CodeGraphError::Worker(error.to_string()))?;
        // WHY nothing written: a refresh cut short would record the files it
        // never reached as deleted.
        if self.is_closed() {
            return Err(CodeGraphError::Closed);
        }

        let mut index = self.inner.index.write().await;
        // WHY not dirty: crate names are read from the manifests again on
        // every refresh, and the stored index does not keep them.
        index.set_crates(crates);
        if !removed.is_empty() || !extracted.is_empty() {
            self.inner.dirty.store(true, Ordering::Release);
        }
        for path in &removed {
            index.remove(path);
        }
        for (file, symbols) in extracted {
            let stamp = stamp_of(&file);
            match symbols {
                Some(symbols) => {
                    failed.remove(&file.path);
                    index.insert(file.path, stamp, symbols);
                }
                None => {
                    index.remove(&file.path);
                    failed.insert(file.path, stamp);
                }
            }
        }
        Ok(IndexStatus {
            files: index.len(),
            skipped: failed.len(),
            truncated: listing.truncated,
        })
    }

    pub(crate) async fn read(&self) -> RwLockReadGuard<'_, CodeIndex> {
        self.inner.index.read().await
    }
}

fn stamp_of(file: &SourceFile) -> FileStamp {
    FileStamp {
        len: file.len,
        modified: file.modified_nanos,
    }
}

/// The crates whose `src/lib.rs` is listed, each by the name code uses for
/// it (`[lib] name`, else the package name with `-` spelled `_`) and with
/// that root's path. A name two crates share is left out.
///
/// WHY only libraries: another crate reaches a crate by name only through
/// its library. WHY the sibling manifest only: a `[lib] path` elsewhere is
/// rare, and reading every manifest would cost each refresh a second walk.
fn crate_roots(root: &Path, files: &[SourceFile]) -> BTreeMap<String, String> {
    let mut crates = BTreeMap::new();
    let mut shared = HashSet::new();
    for file in files {
        let Some(directory) = file.path.strip_suffix("src/lib.rs") else {
            continue;
        };
        if !(directory.is_empty() || directory.ends_with('/')) {
            continue;
        }
        let manifest = root.join(format!("{directory}Cargo.toml"));
        if std::fs::metadata(&manifest).map_or(true, |meta| meta.len() > MAX_FILE_BYTES) {
            continue;
        }
        let Some(name) = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
            .and_then(|manifest| crate::agent::lib_name(&manifest))
        else {
            continue;
        };
        if crates.insert(name.clone(), file.path.clone()).is_some() {
            shared.insert(name);
        }
    }
    crates.retain(|name, _| !shared.contains(name));
    crates
}

/// Extract one listed file, or `None` when it cannot be indexed.
fn index_file(root: &Path, file: &SourceFile) -> Option<FileSymbols> {
    if file.len > MAX_FILE_BYTES {
        return None;
    }
    let source = std::fs::read_to_string(root.join(&file.path)).ok()?;
    extract_rust(&source, PARSE_BUDGET).ok()
}

#[cfg(test)]
mod tests;
