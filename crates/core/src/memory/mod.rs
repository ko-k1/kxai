//! The project memory: what the system learned about a project from its
//! tasks, kept across them (I-054, [semantic memory] design).
//!
//! Items come only from what the system observed when a task ended: failed
//! checks, a merged change and its verification, what the plan could not
//! settle. A model's sentence is kept only inside a statement marked with
//! its provenance (`model:reviewer`), never as a fact of its own.
//!
//! [semantic memory]: ../../../docs/semantic/semantic-memory.md

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use serde::{Deserialize, Serialize};

use crate::execution::TaskRecord;
use crate::validation::ValidationStatus;
use crate::verification::{VerificationState, assess};

/// The version of [`MemoryItem`] this build writes and reads.
pub const MEMORY_VERSION: u32 = 1;

/// The most items a project's memory keeps.
pub const MEMORY_MAX_ITEMS: usize = 500;

/// What kind of knowledge an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// An attempt's change failed a check.
    Failure,
    /// A task's change merged.
    Decision,
    /// Something a task could not settle.
    Unknown,
}

/// How far an item can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    /// A change merged `VERIFIED`.
    Verified,
    /// Anything else the system recorded.
    Unverified,
    /// A later merged change on the same files replaced it.
    Superseded,
}

/// A file an item rests on, with its content hash when it was recorded
/// (`None`: it did not exist).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryFile {
    pub path: String,
    pub hash: Option<String>,
}

/// One remembered piece of knowledge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryItem {
    /// Always [`MEMORY_VERSION`] for items this build writes.
    pub memory_version: u32,
    /// Unique within the project: the task and the item's place in it.
    pub id: String,
    pub kind: MemoryKind,
    pub status: MemoryStatus,
    /// What the system observed, in one line.
    pub statement: String,
    /// `system`, or `model:<role>` when the statement carries a model's
    /// words (a review finding's reason), which stay data.
    pub provenance: String,
    pub files: Vec<MemoryFile>,
    pub task: TaskId,
    pub recorded_at: DateTime<Utc>,
}

/// Where a project's memory is kept.
#[async_trait]
pub trait MemoryStore: Send + Sync {
    /// Add `items`, marking earlier items `superseded` when a new
    /// `decision` covers exactly their files.
    async fn record(&self, items: Vec<MemoryItem>) -> Result<(), MemoryError>;
    /// Every item, newest first.
    async fn list(&self) -> Result<Vec<MemoryItem>, MemoryError>;
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("the project memory could not be read: {0}")]
    Read(String),
    #[error("the project memory could not be written: {0}")]
    Write(String),
}

/// The items a finished task's `record` teaches, with each target's content
/// hash now from `hash_of` (I-054 S2).
///
/// - a `failure` per distinct failed check across its attempts (a `Review`
///   finding carries the reviewer's words, so its provenance is
///   `model:reviewer`);
/// - a `decision` when it merged: its description and the files its commit
///   wrote, `verified` only when its checks assess `VERIFIED`;
/// - an `unknown` per item its plan left unresolved.
///
/// A task still running, or one that ended without checks or a plan, teaches
/// nothing.
pub fn items_from(
    record: &TaskRecord,
    hash_of: impl Fn(&str) -> Option<String>,
) -> Vec<MemoryItem> {
    use koteli_shared::task::TaskState;
    let task = &record.task;
    if !task.state.is_terminal() {
        return Vec::new();
    }
    let targets: Vec<MemoryFile> = task
        .writable_paths()
        .iter()
        .map(|path| {
            let path = path.to_string_lossy().replace('\\', "/");
            MemoryFile {
                hash: hash_of(&path),
                path,
            }
        })
        .collect();
    let mut items = Vec::new();
    let mut push = |kind, status, statement: String, provenance: &str, files: Vec<MemoryFile>| {
        items.push(MemoryItem {
            memory_version: MEMORY_VERSION,
            id: format!("{}-{}", task.id, items.len() + 1),
            kind,
            status,
            statement,
            provenance: provenance.to_owned(),
            files,
            task: task.id,
            recorded_at: record.saved_at,
        });
    };
    let attempt_checks = record
        .timing
        .iter()
        .flat_map(|timing| timing.attempts.iter())
        .flat_map(|attempt| attempt.checks.iter());
    let mut seen: Vec<(String, String)> = Vec::new();
    for check in attempt_checks.chain(record.checks.iter()) {
        if check.status != ValidationStatus::Failed {
            continue;
        }
        let message = check.message.clone().unwrap_or_default();
        let key = (check.check_name.clone(), message.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let provenance = if check.check_name == "Review" {
            "model:reviewer"
        } else {
            "system"
        };
        let statement = if message.is_empty() {
            format!("{} failed", check.check_name)
        } else {
            format!("{} failed: {message}", check.check_name)
        };
        push(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            statement,
            provenance,
            targets.clone(),
        );
    }
    if task.state == TaskState::Merged {
        let verification = assess(&record.checks);
        let status = if verification.state == VerificationState::Verified {
            MemoryStatus::Verified
        } else {
            MemoryStatus::Unverified
        };
        let files = if record.committed.is_empty() {
            targets.clone()
        } else {
            record
                .committed
                .iter()
                .map(|file| MemoryFile {
                    path: file.path.clone(),
                    hash: file.hash.clone(),
                })
                .collect()
        };
        let first_line = task.description.lines().next().unwrap_or_default();
        push(
            MemoryKind::Decision,
            status,
            format!("merged ({}): {first_line}", verification.state),
            "system",
            files,
        );
    }
    for unresolved in record.plan.iter().flat_map(|plan| plan.unresolved.iter()) {
        push(
            MemoryKind::Unknown,
            MemoryStatus::Unverified,
            format!("unresolved: {unresolved}"),
            "system",
            targets.clone(),
        );
    }
    items
}

/// `existing` with every item a new `decision` in `added` replaces marked
/// `superseded`: same set of file paths, recorded earlier.
pub fn supersede(existing: &mut [MemoryItem], added: &[MemoryItem]) {
    fn paths(item: &MemoryItem) -> Vec<String> {
        let mut paths: Vec<String> = item.files.iter().map(|file| file.path.clone()).collect();
        paths.sort_unstable();
        paths
    }
    for decision in added
        .iter()
        .filter(|item| item.kind == MemoryKind::Decision)
    {
        let covered = paths(decision);
        for item in existing.iter_mut() {
            if item.task != decision.task
                && item.status != MemoryStatus::Superseded
                && item.recorded_at <= decision.recorded_at
                && paths(item) == covered
            {
                item.status = MemoryStatus::Superseded;
            }
        }
    }
}

#[cfg(test)]
mod tests;
