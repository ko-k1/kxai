use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use kxai_infrastructure::repository::Repository;
use kxai_shared::event::{ChangeType, FileChange};

pub struct ChangeTracker {
    repo: Arc<dyn Repository>,
    baselines: HashMap<PathBuf, bool>,
    writes: HashMap<PathBuf, PendingWrite>,
}

struct PendingWrite {
    content: Vec<u8>,
    existed_before: bool,
}

impl ChangeTracker {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self {
            repo,
            baselines: HashMap::new(),
            writes: HashMap::new(),
        }
    }

    pub async fn observe_write_target(&mut self, path: PathBuf) {
        if self.baselines.contains_key(&path) {
            return;
        }
        let existed_before = self.repo.exists(&path).await.unwrap_or(false);
        self.baselines.insert(path, existed_before);
    }

    pub async fn record_write(&mut self, path: PathBuf, content: Vec<u8>) {
        let existed_before = match self.baselines.get(&path) {
            Some(existed_before) => *existed_before,
            None => self.repo.exists(&path).await.unwrap_or(false),
        };
        self.writes.insert(
            path,
            PendingWrite {
                content,
                existed_before,
            },
        );
    }

    pub async fn file_changes(self) -> Vec<FileChange> {
        self.writes
            .into_iter()
            .map(|(path, write)| FileChange {
                path: path.to_string_lossy().to_string(),
                old_hash: None,
                new_content: write.content,
                change_type: if write.existed_before {
                    ChangeType::Modify
                } else {
                    ChangeType::Create
                },
            })
            .collect()
    }
}
