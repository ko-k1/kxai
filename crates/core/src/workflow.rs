use async_trait::async_trait;
use koteli_shared::error::SystemError;
use koteli_shared::event::FileChange;
use koteli_shared::id::{AgentId, CommitId, SnapshotId};
use koteli_shared::task::{RiskAssessment, Task};

use crate::message::WaitClock;
use crate::repository::FileRead;
use crate::validation::ValidationResult;

/// The check a change fails when a file its attempt read and left
/// unchanged no longer holds the version read.
pub const READS_CHECK: &str = "reads_unchanged";

/// The check that refuses a commit while an assumption of the attempt is
/// out of date (I-077 S3): soft and not fatal, so the retry continues from
/// the checkpoint and restates or withdraws it.
pub const ASSUMPTIONS_CHECK: &str = "assumptions";

/// The check a change fails when a file its attempt wrote no longer holds
/// the version the change was made from (I-036): another commit or an edit
/// outside the daemon changed, created, or removed it meanwhile.
pub const WRITES_CHECK: &str = "writes_unchanged";

/// The passed, soft check of a change the workflow merged onto a newer
/// version of a file it wrote, then validated again (I-036 R2): it names
/// the files merged.
pub const REBASED_CHECK: &str = "rebased";

/// The soft check that refuses a change whose touched definitions changed
/// since the task read them (I-055 S4).
pub const ENTITIES_CHECK: &str = "entities";

/// How a change whose written file moved on since its task read it is
/// treated at commit (I-056 S4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsistencyLevel {
    /// Never merged: the attempt runs again on the current file.
    Strong,
    /// Merged unless a definition it touched also changed (I-055 S4).
    #[default]
    Causal,
    /// Merged as text, without the definition check.
    Eventual,
}

impl ConsistencyLevel {
    /// The name config and messages use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Causal => "causal",
            Self::Eventual => "eventual",
        }
    }
}

/// The check an attempt fails when it wrote no file and is not a
/// coordinator's (I-025): a task's result is the change to its targets.
pub const FILES_WRITTEN_CHECK: &str = "files_written";

/// What an attempt asks to commit: the changes it staged, and the files it
/// read without changing them, which must still hold what it read.
#[derive(Debug, Clone, Default)]
pub struct Proposed {
    pub changes: Vec<FileChange>,
    pub reads: Vec<FileRead>,
    /// The version each modified file of `changes` was made from, by path,
    /// where it was kept ([`crate::agent::AgentOutput::bases`]).
    pub bases: std::collections::BTreeMap<String, Vec<u8>>,
    /// Whether `changes` are child tasks' work, which may be empty
    /// ([`crate::agent::AgentOutput::coordinated`]).
    pub coordinated: bool,
    /// The world version the attempt started at (I-056 S3), named by a
    /// rebase; `None` without a world.
    pub world_version: Option<u64>,
    /// What the attempt's worker assumed (I-077), checked against the world
    /// before validation and again before the commit.
    pub assumptions: Vec<crate::assumption::Assumption>,
}

/// `changes` a worker wrote, from an attempt that read nothing it did not
/// change.
impl From<Vec<FileChange>> for Proposed {
    fn from(changes: Vec<FileChange>) -> Self {
        Self {
            changes,
            reads: Vec::new(),
            bases: Default::default(),
            coordinated: false,
            world_version: None,
            assumptions: Vec::new(),
        }
    }
}

/// `WorkflowResult` describes the outcome of completing a workflow task.
///
/// The workflow API returns this enum when a task has either been accepted and committed
/// or rejected because validation did not pass.
///
/// `Committed { commit, checks }` indicates a successful commit of the task's changes.
/// `commit` is the identifier assigned to the committed revision or transaction
/// within the workflow/source state system; `checks` are every validation
/// result the commit was accepted on, skipped checks included, so the
/// runtime can say what the change was actually checked against.
///
/// `ValidationFailed { results, is_fatal }` indicates one or more validation
/// checks failed. `results` contains the individual `ValidationResult` entries
/// that describe each failed validation rule or condition. `is_fatal` signals whether
/// the failure is blocking: fatal validation failures should stop downstream workflow
/// progress, while non-fatal failures may be reported for review or recovery.
/// `raised_risk` is the risk the change was judged at when the files it
/// wrote added a risk factor to the task's declared one, so the next attempt
/// runs at it too.
#[derive(Debug, Clone)]
pub enum WorkflowResult {
    Committed {
        commit: CommitId,
        checks: Vec<ValidationResult>,
        /// The changes the workflow merged onto newer versions before it
        /// committed them ([`REBASED_CHECK`]), which replace the agent's
        /// change to the same paths; empty when nothing was merged.
        rebased: Vec<FileChange>,
    },
    ValidationFailed {
        results: Vec<ValidationResult>,
        is_fatal: bool,
        raised_risk: Option<RiskAssessment>,
    },
    /// The change passed as `Committed` would, but was staged for the task
    /// that started it instead of committed (I-012,
    /// [`crate::staging::StagingRegistry`]): nothing reached the project,
    /// so no commit is announced and no reader is told a file changed.
    Staged { checks: Vec<ValidationResult> },
}

#[async_trait]
pub trait WorkflowDriver: Send + Sync {
    /// Validate and commit `proposed`'s changes, unless a file it read has
    /// changed since. Time the driver spends waiting for a human (the
    /// completion gate) is marked on `waits`, which keeps it off the task's
    /// deadline.
    async fn complete_task(
        &self,
        task: &Task,
        agent_id: AgentId,
        based_on_snapshot: SnapshotId,
        proposed: Proposed,
        reasoning: String,
        waits: &WaitClock,
    ) -> Result<WorkflowResult, SystemError>;

    /// Stops admitting new commits and waits until every in-flight commit has
    /// finished, so the caller can abort workflow tasks without interrupting a
    /// repository transaction halfway.
    ///
    /// Drivers that never mutate durable state keep the default no-op.
    async fn quiesce(&self) {}
}
