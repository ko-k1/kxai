//! The project memory: what the system learned about a project from its
//! tasks, kept across them (I-054, [semantic memory] design).
//!
//! Items come only from what the system observed when a task ended: failed
//! checks, a merged change and its verification, what the plan could not
//! settle. A model's sentence is kept only inside a statement marked with
//! its provenance (`model:reviewer`), never as a fact of its own.
//!
//! [semantic memory]: ../../../docs/semantic/semantic-memory.md

use std::collections::HashMap;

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

/// The most items a worker is shown.
pub const MEMORY_CONTEXT_ITEMS: usize = 8;

/// The most bytes of item lines a worker is shown.
pub const MEMORY_CONTEXT_BYTES: usize = 2048;

/// The longest statement an item keeps.
const STATEMENT_MAX_CHARS: usize = 400;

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
    /// The definitions it is about (`rust:…` entity ids, I-055 S5); absent
    /// in items recorded before.
    ///
    /// WHY optional within version 1 (accepted 2026-11-26, I-055 S1): an
    /// item without it is written as before; an older daemon skips an item
    /// with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<String>,
}

/// Where a project's memory is kept.
#[async_trait]
pub trait MemoryStore: Send + Sync {
    /// Add `items`, marking earlier items `superseded` when a new
    /// `decision` covers all their files; past [`MEMORY_MAX_ITEMS`], drop
    /// superseded items, then those stale by `now` (each file's hash now,
    /// see [`is_stale`]), then the oldest. Returns each `(decision, item)`
    /// pair it superseded.
    async fn record(
        &self,
        items: Vec<MemoryItem>,
        now: &HashMap<String, Option<String>>,
    ) -> Result<Vec<(String, String)>, MemoryError>;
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
/// - a `decision` when it merged and is no sub-task: its description and
///   the files its commit wrote, `verified` only when its checks assess `VERIFIED`;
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
            entities: Vec::new(),
        });
    };
    let attempt_checks = record
        .timing
        .iter()
        .flat_map(|timing| timing.attempts.iter())
        .flat_map(|attempt| attempt.checks.iter());
    let mut seen: Vec<String> = Vec::new();
    for check in attempt_checks.chain(record.checks.iter()) {
        if check.status != ValidationStatus::Failed {
            continue;
        }
        let message = check.message.clone().unwrap_or_default();
        let provenance = if check.check_name == "Review" {
            "model:reviewer"
        } else {
            "system"
        };
        let statement = if message.is_empty() {
            format!("{} failed", check.check_name)
        } else {
            format!("{} failed: {}", check.check_name, one_line(&message))
        };
        // WHY on the statement: attempts that failed alike are one lesson.
        if seen.contains(&statement) {
            continue;
        }
        seen.push(statement.clone());
        push(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            statement,
            provenance,
            targets.clone(),
        );
    }
    // WHY not a sub-task's: its change lands only in its parent's commit,
    // which the parent's own decision records.
    if task.state == TaskState::Merged && task.parent.is_none() {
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

/// `text`'s non-empty lines joined by ` | `, cut to [`STATEMENT_MAX_CHARS`].
///
/// WHY: an item is shown as one line, and a check's message (a test's
/// failure, a compiler error) runs over several.
pub(crate) fn one_line(text: &str) -> String {
    let joined = text
        .lines()
        .map(|line| without_thread_ids(line.trim().trim_start_matches(['|', ' '])))
        // WHY: a compiler's gutter lines (`|`, `^^^`) carry no words, only
        // length.
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" | ");
    if joined.chars().count() <= STATEMENT_MAX_CHARS {
        return joined;
    }
    let cut: String = joined.chars().take(STATEMENT_MAX_CHARS - 1).collect();
    format!("{cut}…")
}

/// `line` without the test harness's thread ids (`thread 'x' (263544)
/// panicked`): a number in parentheses right after a quoted thread name.
///
/// WHY: the id changes with every run, so the same failure in two attempts
/// would read as two failures and be remembered twice.
fn without_thread_ids(line: &str) -> String {
    let Some(start) = line.find("' (") else {
        return line.to_owned();
    };
    let rest = &line[start + 3..];
    match rest.find(')') {
        Some(end) if end > 0 && rest[..end].bytes().all(|byte| byte.is_ascii_digit()) => {
            format!("{}'{}", &line[..start], &rest[end + 1..])
        }
        _ => line.to_owned(),
    }
}

/// Whether a file `item` rests on no longer holds its recorded hash, by
/// `now` (each file's hash now; a file `now` does not name is unknown and
/// does not make the item stale).
pub fn is_stale(item: &MemoryItem, now: &HashMap<String, Option<String>>) -> bool {
    item.files
        .iter()
        .any(|file| now.get(&file.path).is_some_and(|hash| *hash != file.hash))
}

/// The items a worker on `files` (its targets and their dependents) should
/// be told: resting on one of them or about one of `entities` (definitions
/// its targets use, I-055 S5), neither superseded nor stale by `now`;
/// failures, then unknowns, then decisions, newest first in each; at most
/// [`MEMORY_CONTEXT_ITEMS`]. `items` is newest first, as stores list it.
pub fn relevant<'a>(
    items: &'a [MemoryItem],
    files: &[String],
    entities: &[String],
    now: &HashMap<String, Option<String>>,
) -> Vec<&'a MemoryItem> {
    let rank = |kind: MemoryKind| match kind {
        MemoryKind::Failure => 0,
        MemoryKind::Unknown => 1,
        MemoryKind::Decision => 2,
    };
    let mut kept: Vec<&MemoryItem> = items
        .iter()
        .filter(|item| item.status != MemoryStatus::Superseded)
        .filter(|item| {
            item.files.iter().any(|file| files.contains(&file.path))
                || item.entities.iter().any(|entity| entities.contains(entity))
        })
        .filter(|item| !is_stale(item, now))
        .collect();
    // WHY stable: within a kind the store's newest-first order stands.
    kept.sort_by_key(|item| rank(item.kind));
    kept.truncate(MEMORY_CONTEXT_ITEMS);
    kept
}

/// Each Rust source location `path.rs:<line>` in `text`, in order, once.
///
/// WHY: a check's message (a compiler error's `--> src/a.rs:12:5`, a panic's
/// `at src/a.rs:6:22`) says where the failure is; the definition at that
/// line is what the failure is about (I-055 S5).
pub fn source_locations(text: &str) -> Vec<(String, usize)> {
    let mut found: Vec<(String, usize)> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace()) {
        let Some(at) = word.find(".rs:") else {
            continue;
        };
        let path = word[..at + 3].trim_start_matches(['(', '`', '\'', '"']);
        let line: String = word[at + 4..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let (Ok(line), false) = (line.parse::<usize>(), path.is_empty()) else {
            continue;
        };
        let location = (path.replace('\\', "/"), line);
        if !found.contains(&location) {
            found.push(location);
        }
    }
    found
}

/// What a worker reads before its task's files' memory.
pub const MEMORY_PREAMBLE: &str = "Project memory: what earlier tasks on these files taught, \
    recorded by koteli from their checks and outcomes (a statement marked model:<role> quotes a \
    model). An earlier failure is what to avoid repeating; a decision is a change that merged.";

/// One item as a worker and a listing read it:
/// `[failure · unverified · 2026-11-26 · task-…] statement — src/a.rs`.
pub fn item_line(item: &MemoryItem, stale: bool) -> String {
    let kind = match item.kind {
        MemoryKind::Failure => "failure",
        MemoryKind::Decision => "decision",
        MemoryKind::Unknown => "unknown",
    };
    let status = match (item.status, stale) {
        (MemoryStatus::Verified, false) => "verified",
        (MemoryStatus::Unverified, false) => "unverified",
        (MemoryStatus::Superseded, false) => "superseded",
        (MemoryStatus::Verified, true) => "verified, stale",
        (MemoryStatus::Unverified, true) => "unverified, stale",
        (MemoryStatus::Superseded, true) => "superseded, stale",
    };
    let mut line = format!(
        "[{kind} · {status} · {} · {}] {}",
        item.recorded_at.format("%Y-%m-%d"),
        item.task,
        item.statement
    );
    if item.provenance != "system" {
        line.push_str(&format!(" ({})", item.provenance));
    }
    let files: Vec<&str> = item.files.iter().map(|file| file.path.as_str()).collect();
    if !files.is_empty() {
        line.push_str(&format!(" — {}", files.join(", ")));
    }
    line
}

/// The block a worker is given for `items`, or `None` when there are none:
/// [`MEMORY_PREAMBLE`] then one line each while they fit
/// [`MEMORY_CONTEXT_BYTES`] (the first always does, cut if it must).
pub fn render(items: &[&MemoryItem]) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0;
    for item in items {
        let line = item_line(item, false);
        if lines.is_empty() && line.len() > MEMORY_CONTEXT_BYTES {
            let cut: String = line.chars().take(MEMORY_CONTEXT_BYTES / 4).collect();
            lines.push(format!("{cut}…"));
            break;
        }
        if used + line.len() > MEMORY_CONTEXT_BYTES {
            break;
        }
        used += line.len();
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!("{MEMORY_PREAMBLE}\n{}", lines.join("\n")))
}

/// `existing` with every item a new `decision` in `added` replaces marked
/// `superseded`: another task's, recorded no later, resting only on files
/// the decision changed.
///
/// WHY a subset, not only the same files: a change over `a.rs` and `b.rs`
/// that merged replaces what an earlier task learned about `a.rs` alone.
pub fn supersede(existing: &mut [MemoryItem], added: &[MemoryItem]) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for decision in added
        .iter()
        .filter(|item| item.kind == MemoryKind::Decision)
    {
        let covered: Vec<&str> = decision
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        for item in existing.iter_mut() {
            if item.task != decision.task
                && item.status != MemoryStatus::Superseded
                && item.recorded_at <= decision.recorded_at
                && !item.files.is_empty()
                && item
                    .files
                    .iter()
                    .all(|file| covered.contains(&file.path.as_str()))
            {
                item.status = MemoryStatus::Superseded;
                pairs.push((decision.id.clone(), item.id.clone()));
            }
        }
    }
    pairs
}

#[cfg(test)]
mod tests;
