//! The project's code graph, kept current for chat turns.
//!
//! WHY here: indexing reads the project's files and runs CPU-bound parsing
//! off the async runtime, while `koteli-semantic` stays pure. The daemon owns
//! one service for its project, and every turn queries it through the tools
//! in [`tools`].

mod projection;
mod tools;

pub(crate) use tools::{definitions, turn_tools};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koteli_infrastructure::tools::{AgentIgnorePolicy, SourceFile, source_files};
use koteli_semantic::{CodeIndex, FileStamp, FileSymbols, extract_rust};
use tokio::sync::{Mutex, RwLock, RwLockReadGuard};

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
    index: RwLock<CodeIndex>,
    /// Held for a whole refresh. It maps files that could not be indexed to
    /// the stamp they failed at, so each is retried only once it changes.
    refresh: Mutex<HashMap<String, FileStamp>>,
}

impl CodeGraphService {
    /// A code graph of the Rust files under `root`, empty until the first
    /// refresh.
    pub fn new(root: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                root,
                index: RwLock::new(CodeIndex::new()),
                refresh: Mutex::new(HashMap::new()),
            }),
        }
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
        let root = self.inner.root.clone();
        let listing = tokio::task::spawn_blocking(move || {
            let policy = AgentIgnorePolicy::load(&root)
                .map_err(|error| CodeGraphError::Policy(error.to_string()))?;
            source_files(&root, &policy, "rs", MAX_FILES).map_err(CodeGraphError::Listing)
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
        let extracted = tokio::task::spawn_blocking(move || {
            stale
                .into_iter()
                .map(|file| {
                    let symbols = index_file(&root, &file);
                    (file, symbols)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|error| CodeGraphError::Worker(error.to_string()))?;

        let mut index = self.inner.index.write().await;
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
