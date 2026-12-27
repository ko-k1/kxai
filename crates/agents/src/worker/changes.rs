use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use koteli_core::repository::{Repository, content_hash};
use koteli_shared::event::{ChangeType, FileChange, RepoSnapshot};

pub struct ChangeTracker {
    repo: Arc<dyn Repository>,
    baselines: BTreeMap<PathBuf, Option<String>>,
    writes: BTreeMap<PathBuf, PendingWrite>,
    /// Writes recorded so far, a rewrite of one file included (I-075 S2).
    revision: u64,
}

struct PendingWrite {
    content: Vec<u8>,
    old_hash: Option<String>,
}

impl ChangeTracker {
    pub fn new(repo: Arc<dyn Repository>, snapshot: &RepoSnapshot) -> Self {
        Self {
            repo,
            baselines: snapshot
                .files
                .iter()
                .map(|(path, entry)| (PathBuf::from(path), Some(entry.hash.clone())))
                .collect(),
            writes: BTreeMap::new(),
            revision: 0,
        }
    }

    /// How many writes were recorded so far, each rewrite counted.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub async fn observe_write_target(&mut self, path: PathBuf) {
        if self.baselines.contains_key(&path) {
            return;
        }
        let old_hash = match self.repo.read_file(&path).await {
            Ok(content) => Some(content_hash(&content)),
            Err(_) => None,
        };
        self.baselines.insert(path, old_hash);
    }

    pub async fn record_write(&mut self, path: PathBuf, content: Vec<u8>) {
        let old_hash = match self.baselines.get(&path) {
            Some(old_hash) => old_hash.clone(),
            None => self
                .repo
                .read_file(&path)
                .await
                .ok()
                .map(|content| content_hash(&content)),
        };
        self.writes.insert(path, PendingWrite { content, old_hash });
        self.revision = self.revision.saturating_add(1);
    }

    /// Note what `path` holds after a tool wrote it.
    pub async fn record_current_write(&mut self, path: PathBuf) {
        match self.repo.read_file(&path).await {
            Ok(content) => self.record_write(path, content).await,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "a written file could not be read back; its change is not proposed");
            }
        }
    }

    /// Stage `changes` restored from a checkpoint, keeping the hashes their
    /// files had before the interrupted attempt changed them.
    ///
    /// WHY: the snapshot a resumed worker starts from already holds the
    /// restored bytes, so reading the baseline back would bind the change to
    /// its own content instead of the committed file.
    pub fn restore(&mut self, changes: &[FileChange]) {
        for change in changes {
            let path = PathBuf::from(&change.path);
            self.baselines.insert(path.clone(), change.old_hash.clone());
            self.writes.insert(
                path,
                PendingWrite {
                    content: change.new_content.clone(),
                    old_hash: change.old_hash.clone(),
                },
            );
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Whether no file is staged yet.
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }

    /// The changes staged so far, without ending the tracking.
    pub fn current_changes(&self) -> Vec<FileChange> {
        self.writes
            .iter()
            .map(|(path, write)| FileChange {
                path: path.to_string_lossy().replace('\\', "/"),
                old_hash: write.old_hash.clone(),
                new_content: write.content.clone(),
                change_type: if write.old_hash.is_some() {
                    ChangeType::Modify
                } else {
                    ChangeType::Create
                },
            })
            .collect()
    }

    pub async fn file_changes(self) -> Vec<FileChange> {
        self.writes
            .into_iter()
            .map(|(path, write)| FileChange {
                path: path.to_string_lossy().to_string(),
                old_hash: write.old_hash.clone(),
                new_content: write.content,
                change_type: if write.old_hash.is_some() {
                    ChangeType::Modify
                } else {
                    ChangeType::Create
                },
            })
            .collect()
    }
}
