//! The Semantic World core (I-055): a world version that advances with each
//! commit, and the entities whose versions it tracks ([design]).
//!
//! [design]: ../../../docs/semantic/semantic-world.md

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use serde::{Deserialize, Serialize};

use crate::execution::TaskRecord;

/// The version of [`WorldVersion`] and [`EntityTable`] this build writes and
/// reads.
pub const WORLD_FORMAT_VERSION: u32 = 1;

/// The most versions `world.jsonl` keeps.
pub const WORLD_VERSIONS_KEPT: usize = 2000;

/// One step of the world: a commit and what it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldVersion {
    /// Always [`WORLD_FORMAT_VERSION`] for lines this build writes.
    pub format: u32,
    pub world_version: u64,
    pub at: DateTime<Utc>,
    /// The repository's commit id.
    pub commit: String,
    /// The chat session whose turn committed, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The project-relative files the commit wrote, `/`-separated.
    pub files: Vec<String>,
    /// The entities that appeared, changed, or vanished, sorted.
    pub entities: Vec<String>,
}

/// What kind of thing an entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    /// A whole file, in any language.
    File,
    /// A non-test Rust definition from the syntactic index.
    RustSymbol,
}

/// An entity as found in a file's content now, before versioning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundEntity {
    pub id: String,
    pub kind: EntityKind,
    /// 1-based first and last line of its block; `None` for a file.
    pub span: Option<(usize, usize)>,
    /// The content hash of its block (a file: the whole content).
    pub hash: String,
}

/// An entity as the world keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityRecord {
    pub kind: EntityKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<(usize, usize)>,
    pub hash: String,
    /// The world version at which its block last changed.
    pub version: u64,
}

/// Every tracked entity by id, as `entities.json` keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityTable {
    pub format: u32,
    pub entities: BTreeMap<String, EntityRecord>,
}

/// `table` with the entities `found` in `path` now, at `version`: a new id
/// or a changed hash takes `version`, an id of `path` no longer found is
/// dropped. The ids that appeared, changed, or vanished, sorted.
///
/// WHY a vanished id is dropped, not kept: an id names a definition by its
/// place and name, so after a rename the old id names nothing; its history
/// stays in `world.jsonl`.
pub fn advance(
    table: &mut EntityTable,
    path: &str,
    found: Vec<FoundEntity>,
    version: u64,
) -> Vec<String> {
    let mut changed = Vec::new();
    let found_ids: Vec<String> = found.iter().map(|entity| entity.id.clone()).collect();
    let vanished: Vec<String> = table
        .entities
        .iter()
        .filter(|(id, record)| record.path == path && !found_ids.contains(id))
        .map(|(id, _)| id.clone())
        .collect();
    for id in vanished {
        table.entities.remove(&id);
        changed.push(id);
    }
    for entity in found {
        let moved_on = table
            .entities
            .get(&entity.id)
            .is_none_or(|record| record.hash != entity.hash);
        let record = table
            .entities
            .entry(entity.id.clone())
            .or_insert_with(|| EntityRecord {
                kind: entity.kind,
                path: path.to_owned(),
                span: entity.span,
                hash: entity.hash.clone(),
                version,
            });
        // WHY the span always: a definition moves when lines above it
        // change, without its block changing.
        record.span = entity.span;
        if moved_on {
            record.hash = entity.hash;
            record.version = version;
            changed.push(entity.id);
        }
    }
    changed.sort();
    changed.dedup();
    changed
}

/// The short name a `rust:` entity id defines: `assist` for
/// `rust:src/a.rs::Owner::assist#method` (a `~2` copy suffix dropped).
pub fn short_name(id: &str) -> Option<&str> {
    let body = id.strip_prefix("rust:")?.split('#').next()?;
    let name = body.rsplit("::").next()?;
    Some(name.split('~').next().unwrap_or(name))
}

/// `text` with each whole-word `from` replaced by `to`: a word is a run of
/// identifier characters.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + from.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(is_ident) || after.is_some_and(is_ident) {
            out.push_str(from);
        } else {
            out.push_str(to);
        }
        rest = &rest[at + from.len()..];
    }
    out.push_str(rest);
    out
}

/// The renames and moves one world version made (I-080 decision 1): each
/// `(old id, new id)` where `old` vanished from `before`, `new` appeared in
/// `after`, both of one kind, and `new`'s block, with its own name put back
/// as `old`'s, hashes to what `before` recorded for `old` (a file: its
/// content hash is the same). Only a match that is the only one each way
/// counts; sorted.
///
/// `blocks` holds the text of each appeared Rust definition's block, by id.
///
/// WHY exact: a continuation binds assumptions and memory to the new id,
/// and a wrong one would bind them to other code.
pub fn renames(
    before: &EntityTable,
    after: &EntityTable,
    blocks: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let kind_of = |id: &str| id.rsplit_once('#').map(|(_, kind)| kind.to_owned());
    let vanished: Vec<(&String, &EntityRecord)> = before
        .entities
        .iter()
        .filter(|(id, _)| !after.entities.contains_key(*id))
        .collect();
    let appeared: Vec<(&String, &EntityRecord)> = after
        .entities
        .iter()
        .filter(|(id, _)| !before.entities.contains_key(*id))
        .collect();
    let mut matches: Vec<(String, String)> = Vec::new();
    for (new_id, new_record) in &appeared {
        for (old_id, old_record) in &vanished {
            if new_record.kind != old_record.kind {
                continue;
            }
            let same = match new_record.kind {
                EntityKind::File => new_record.hash == old_record.hash,
                EntityKind::RustSymbol => {
                    let (Some(new_name), Some(old_name), Some(block)) =
                        (short_name(new_id), short_name(old_id), blocks.get(*new_id))
                    else {
                        continue;
                    };
                    kind_of(new_id) == kind_of(old_id)
                        && crate::repository::content_hash(
                            replace_word(block, new_name, old_name).as_bytes(),
                        ) == old_record.hash
                }
            };
            if same {
                matches.push(((*old_id).clone(), (*new_id).clone()));
            }
        }
    }
    let count = |pick: fn(&(String, String)) -> &String, id: &String| {
        matches.iter().filter(|pair| pick(pair) == id).count()
    };
    let mut kept: Vec<(String, String)> = matches
        .iter()
        .filter(|pair| count(|p| &p.0, &pair.0) == 1 && count(|p| &p.1, &pair.1) == 1)
        .cloned()
        .collect();
    kept.sort();
    kept
}

/// Where the world is kept.
#[async_trait]
pub trait WorldStore: Send + Sync {
    /// The newest version, `None` before the first commit.
    async fn last(&self) -> Result<Option<WorldVersion>, WorldError>;
    /// The newest `count` versions, newest first.
    async fn latest(&self, count: usize) -> Result<Vec<WorldVersion>, WorldError>;
    /// The entity table (empty before the first commit).
    async fn entities(&self) -> Result<EntityTable, WorldError>;
    /// Record `version` and the table it left.
    async fn record(&self, version: WorldVersion, table: &EntityTable) -> Result<(), WorldError>;
}

#[derive(Debug, thiserror::Error)]
pub enum WorldError {
    #[error("the world could not be read: {0}")]
    Read(String),
    #[error("the world could not be written: {0}")]
    Write(String),
    /// What was asked names nothing the world knows (I-079).
    #[error("{0}")]
    Unknown(String),
}

/// The most items `evidence.jsonl` keeps.
pub const EVIDENCE_KEPT: usize = 5000;

/// The most edges `causal.jsonl` keeps.
pub const CAUSAL_KEPT: usize = 10000;

/// What produced a piece of evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// A deterministic check of a change.
    Check,
    /// The independent reviewer's verdict.
    Review,
    /// A change that landed.
    Commit,
}

/// What the evidence says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceOutcome {
    Passed,
    Failed,
    Skipped,
}

/// One observation the runtime recorded about entities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub format: u32,
    /// `<task>-e<n>`.
    pub id: String,
    pub kind: EvidenceKind,
    pub outcome: EvidenceOutcome,
    /// What was observed, on one line.
    pub statement: String,
    /// `system`, or `model:<role>` when the statement carries a model's words.
    pub provenance: String,
    /// The task that produced it; absent for a change no task made
    /// (`source` names it, I-081).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    /// What produced it when no task did: `chat:<session>` for a chat
    /// turn's change, `outside` for an edit made outside koteli (I-081 S2).
    ///
    /// WHY optional within world format 1 (accepted 2026-11-29, I-081 S1):
    /// an older daemon cannot read such a line and skips it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The attempt (1-based) that produced it; 0 for a commit.
    pub attempt: usize,
    /// The world version current when it was recorded.
    pub world_version: u64,
    /// The entities it is about.
    pub about: Vec<String>,
    pub at: DateTime<Utc>,
}

/// How one node of the world led to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CausalKind {
    /// A world version by the task whose commit made it.
    CausedBy,
    /// A task by evidence that it passed.
    VerifiedBy,
    /// An attempt by the failing evidence it retried after.
    TriggeredBy,
    /// A memory item by the decision that replaced another.
    Supersedes,
    /// An assumption by the world version whose change made it out of date
    /// (I-077 S3); an older daemon skips the line.
    InvalidatedBy,
    /// An attempt by a human steer that changed its course (I-079 S3); an
    /// older daemon skips the line.
    InterruptedBy,
    /// An entity by the one that continues it after a rename or move
    /// (I-080): `entity:<old>` `renamed_to` `entity:<new>`; an older daemon
    /// skips the line.
    RenamedTo,
}

/// `from` `kind` `to`, over node ids `task:<id>`, `attempt:<task>/<n>`,
/// `evidence:<id>`, `world:<n>`, `memory:<id>`, `assumption:<task>-a<n>`,
/// `steer:<task>/<attempt>/<k>`, `entity:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalEdge {
    pub format: u32,
    pub from: String,
    pub kind: CausalKind,
    pub to: String,
    pub at: DateTime<Utc>,
}

impl CausalEdge {
    pub fn new(from: String, kind: CausalKind, to: String, at: DateTime<Utc>) -> Self {
        Self {
            format: WORLD_FORMAT_VERSION,
            from,
            kind,
            to,
            at,
        }
    }
}

/// Which definitions a change touched that also changed since its task read
/// the file (I-055 S4, a cognitive transaction as a version check).
#[async_trait]
pub trait EntityConflicts: Send + Sync {
    /// The conflicts of `path`: each entity whose block differs between
    /// `base` (what the task read) and `ours` (what it wrote), or appeared or
    /// vanished there, and also between `base` and `current` (what the file
    /// holds now), described for the task. File entities are not compared.
    async fn conflicts(&self, path: &str, base: &[u8], ours: &[u8], current: &[u8]) -> Vec<String>;
}

/// The world's current version, read cheaply (I-056 S3).
pub trait WorldClock: Send + Sync {
    /// The newest world version; 0 before the first commit.
    fn version(&self) -> u64;
}

/// Where evidence and causal edges are kept.
#[async_trait]
pub trait EvidenceStore: Send + Sync {
    /// Every item, oldest first.
    async fn evidence(&self) -> Result<Vec<Evidence>, WorldError>;
    /// Every edge, oldest first.
    async fn edges(&self) -> Result<Vec<CausalEdge>, WorldError>;
    /// Add `evidence` (an id already kept is skipped) and `edges` (an edge
    /// already kept is skipped).
    async fn record_evidence(
        &self,
        evidence: Vec<Evidence>,
        edges: Vec<CausalEdge>,
    ) -> Result<(), WorldError>;
}

/// The commit item a change no task made leaves (I-081 decision 1): a chat
/// turn's (`session`) commit, passed, or an edit observed outside koteli,
/// skipped as no check koteli ran covers it; about `version`'s entities.
pub fn change_evidence(version: &WorldVersion) -> Evidence {
    let (source, statement, outcome) = match &version.session {
        Some(session) => (
            format!("chat:{session}"),
            format!("committed {} (chat {session})", version.files.join(", ")),
            EvidenceOutcome::Passed,
        ),
        None => (
            "outside".to_owned(),
            format!(
                "changed {} outside koteli; no check koteli ran covers it",
                version.files.join(", ")
            ),
            EvidenceOutcome::Skipped,
        ),
    };
    Evidence {
        format: WORLD_FORMAT_VERSION,
        id: format!("v{}-change", version.world_version),
        kind: EvidenceKind::Commit,
        outcome,
        statement,
        provenance: "system".into(),
        task: None,
        source: Some(source),
        attempt: 0,
        world_version: version.world_version,
        about: version.entities.clone(),
        at: version.at,
    }
}

/// The check items a chat turn's runs of the project's validation commands
/// leave on the version its commit made (I-081 decision 2): one per kept
/// run, about `version`'s entities in the files it ran on as committed,
/// `passed` on exit code 0 and `failed` otherwise. None for a version no
/// chat turn made, or a run about none of its entities.
///
/// WHY provenance `system`: the outcome is the exit code of the project's
/// own command; the model only chose to run it.
pub fn chat_check_evidence(
    version: &WorldVersion,
    checks: &[crate::turn_checks::KeptCheck],
) -> Vec<Evidence> {
    let Some(session) = &version.session else {
        return Vec::new();
    };
    checks
        .iter()
        .filter_map(|check| {
            let about: Vec<String> = version
                .entities
                .iter()
                .filter(|id| {
                    check.files.iter().any(|file| {
                        **id == format!("file:{file}") || id.starts_with(&format!("rust:{file}::"))
                    })
                })
                .cloned()
                .collect();
            (!about.is_empty())
                .then_some(about)
                .map(|about| (check, about))
        })
        .enumerate()
        .map(|(index, (check, about))| {
            let (outcome, result) = if check.exit_code == 0 {
                (EvidenceOutcome::Passed, "passed".to_owned())
            } else {
                (
                    EvidenceOutcome::Failed,
                    format!("failed (exit code {})", check.exit_code),
                )
            };
            Evidence {
                format: WORLD_FORMAT_VERSION,
                id: format!("v{}-check-{}", version.world_version, index + 1),
                kind: EvidenceKind::Check,
                outcome,
                statement: format!(
                    "{} {result} (chat {session}): {}",
                    check.check, check.command
                ),
                provenance: "system".into(),
                task: None,
                source: Some(format!("chat:{session}")),
                attempt: 0,
                world_version: version.world_version,
                about,
                at: version.at,
            }
        })
        .collect()
}

/// The world version a merged task's commit made: the newest of `versions`
/// with no chat session whose files are exactly `committed`, recorded no
/// later than `saved_at`, and not in `claimed`.
///
/// WHY by matching: a task record does not keep its commit id (the user
/// chose matching over a persisted change, I-055 S3), and commits are
/// serialized, so the task's own version is the newest one like it.
pub fn version_of_commit<'a>(
    versions: &'a [WorldVersion],
    committed: &[String],
    saved_at: DateTime<Utc>,
    claimed: &[u64],
) -> Option<&'a WorldVersion> {
    let mut wanted: Vec<&str> = committed.iter().map(String::as_str).collect();
    wanted.sort_unstable();
    versions.iter().rev().find(|version| {
        let mut files: Vec<&str> = version.files.iter().map(String::as_str).collect();
        files.sort_unstable();
        version.session.is_none()
            && version.at <= saved_at
            && !claimed.contains(&version.world_version)
            && files == wanted
    })
}

/// The evidence and edges a finished task's `record` gives: a check or
/// review item per distinct outcome across its attempts, about `about`; a
/// commit item for a merged top-level task, about the entities of `made`
/// (its world version); and the edges between them. `world_version` is the
/// version current now.
pub fn evidence_from(
    record: &TaskRecord,
    about: &[String],
    world_version: u64,
    made: Option<&WorldVersion>,
) -> (Vec<Evidence>, Vec<CausalEdge>) {
    use crate::validation::ValidationStatus;
    use koteli_shared::task::TaskState;
    let task = &record.task;
    if !task.state.is_terminal() {
        return (Vec::new(), Vec::new());
    }
    let at = record.saved_at;
    let attempts: Vec<&[crate::validation::ValidationResult]> = match &record.timing {
        Some(timing) if !timing.attempts.is_empty() => timing
            .attempts
            .iter()
            .map(|attempt| attempt.checks.as_slice())
            .collect(),
        _ => vec![record.checks.as_slice()],
    };
    let mut evidence: Vec<Evidence> = Vec::new();
    let mut edges = Vec::new();
    let mut failed_by_attempt: Vec<Vec<String>> = Vec::new();
    let mut last_passed: Vec<String> = Vec::new();
    for (index, checks) in attempts.iter().enumerate() {
        let mut failed = Vec::new();
        for check in checks.iter() {
            let outcome = match check.status {
                ValidationStatus::Passed => EvidenceOutcome::Passed,
                ValidationStatus::Failed => EvidenceOutcome::Failed,
                ValidationStatus::Skipped => EvidenceOutcome::Skipped,
            };
            let message = check
                .message
                .as_deref()
                .map(crate::memory::one_line)
                .unwrap_or_default();
            let statement = if message.is_empty() {
                check.check_name.clone()
            } else {
                format!("{}: {message}", check.check_name)
            };
            let review = check.check_name == "Review";
            let id = match evidence
                .iter()
                .find(|item| item.outcome == outcome && item.statement == statement)
            {
                Some(known) => known.id.clone(),
                None => {
                    let id = format!("{}-e{}", task.id, evidence.len() + 1);
                    evidence.push(Evidence {
                        format: WORLD_FORMAT_VERSION,
                        id: id.clone(),
                        kind: if review {
                            EvidenceKind::Review
                        } else {
                            EvidenceKind::Check
                        },
                        outcome,
                        statement,
                        provenance: if review { "model:reviewer" } else { "system" }.into(),
                        task: Some(task.id),
                        source: None,
                        attempt: index + 1,
                        world_version,
                        about: about.to_vec(),
                        at,
                    });
                    id
                }
            };
            if outcome == EvidenceOutcome::Failed {
                failed.push(id);
            } else if outcome == EvidenceOutcome::Passed && index + 1 == attempts.len() {
                last_passed.push(id);
            }
        }
        failed_by_attempt.push(failed);
    }
    // WHY only between attempts that both ran: the last attempt's failures
    // triggered nothing.
    for (index, failed) in failed_by_attempt
        .iter()
        .enumerate()
        .take(attempts.len().saturating_sub(1))
    {
        for id in failed {
            edges.push(CausalEdge::new(
                format!("attempt:{}/{}", task.id, index + 2),
                CausalKind::TriggeredBy,
                format!("evidence:{id}"),
                at,
            ));
        }
    }
    if task.state == TaskState::Merged && task.parent.is_none() {
        let passing = last_passed;
        for id in passing {
            edges.push(CausalEdge::new(
                format!("task:{}", task.id),
                CausalKind::VerifiedBy,
                format!("evidence:{id}"),
                at,
            ));
        }
        let files: Vec<String> = record
            .committed
            .iter()
            .map(|file| file.path.clone())
            .collect();
        evidence.push(Evidence {
            format: WORLD_FORMAT_VERSION,
            id: format!("{}-e{}", task.id, evidence.len() + 1),
            kind: EvidenceKind::Commit,
            outcome: EvidenceOutcome::Passed,
            statement: format!("committed {}", files.join(", ")),
            provenance: "system".into(),
            task: Some(task.id),
            source: None,
            attempt: 0,
            world_version: made.map_or(world_version, |version| version.world_version),
            about: made.map_or_else(|| about.to_vec(), |version| version.entities.clone()),
            at,
        });
        if let Some(version) = made {
            edges.push(CausalEdge::new(
                format!("world:{}", version.world_version),
                CausalKind::CausedBy,
                format!("task:{}", task.id),
                at,
            ));
        }
    }
    (evidence, edges)
}

#[cfg(test)]
mod tests;
