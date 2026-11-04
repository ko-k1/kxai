use async_trait::async_trait;
use koteli_shared::error::SystemError;
use koteli_shared::event::FileChange;
use koteli_shared::id::{AgentId, CommitId, SnapshotId};
use koteli_shared::task::{RiskAssessment, Task};

use crate::message::WaitClock;
use crate::validation::ValidationResult;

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
    },
    ValidationFailed {
        results: Vec<ValidationResult>,
        is_fatal: bool,
        raised_risk: Option<RiskAssessment>,
    },
}

#[async_trait]
pub trait WorkflowDriver: Send + Sync {
    /// Validate and commit `changes`. Time the driver spends waiting for a
    /// human (the completion gate) is marked on `waits`, which keeps it off
    /// the task's deadline.
    async fn complete_task(
        &self,
        task: &Task,
        agent_id: AgentId,
        based_on_snapshot: SnapshotId,
        changes: Vec<FileChange>,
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
