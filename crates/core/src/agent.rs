use async_trait::async_trait;
use koteli_shared::capability::Capability;
use koteli_shared::error::{AgentError, SystemError};
use koteli_shared::event::{FileChange, ReadDependency};
use koteli_shared::id::AgentId;
use koteli_shared::id::TaskId;
use koteli_shared::message::Message;
use koteli_shared::reasoning::ReasoningEffort;
use koteli_shared::task::{Task, ToolPermissions};
use serde::{Deserialize, Serialize};
use std::error::Error;
use tokio::sync::mpsc;

use crate::authority::Authority;
use crate::event::EventBus;
use crate::message::Mailbox;

#[derive(Clone, Serialize, Deserialize)]
pub struct AgentProfile {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing, default = "String::new")]
    pub api_key: String,
    pub base_url: Option<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub context_window: Option<u64>,
    pub prompt: String,
    pub tool_permissions: ToolPermissions,
    /// Profiles whose models answer, in order, a call this profile's
    /// provider could not serve (rate limit, outage); their own fallbacks
    /// are not followed.
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The profile whose model a task retries on after this profile's model
    /// had an attempt rejected; followed one link per rejected attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalate: Option<String>,
    /// The most, in US dollars at the daemon's prices, that everything the
    /// system spends on one task of this profile and the sub-tasks under it
    /// may cost across their attempts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    /// Thinking levels this profile's model accepts, beyond `off`; a chat turn
    /// may ask only for one of these (I-043).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning: Vec<ReasoningEffort>,
    /// What this profile's model can do beyond plain code (I-053 S3): the
    /// names [`is_capability`] accepts; a task needing one is routed to a
    /// profile that declares it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// How its tasks' moved files are treated at commit, over the project's
    /// `[consistency] level` (I-056 S4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consistency: Option<crate::workflow::ConsistencyLevel>,
}

/// A model that reads images.
pub const CAPABILITY_VISION: &str = "vision";
/// A model whose window holds targets larger than half a usual one.
pub const CAPABILITY_LONG_CONTEXT: &str = "long-context";

/// File extensions and the language capability each names.
const LANGUAGES: &[(&[&str], &str)] = &[
    (&["rs"], "rust"),
    (&["py"], "python"),
    (&["ts", "tsx"], "typescript"),
    (&["js", "jsx", "mjs"], "javascript"),
    (&["go"], "go"),
    (&["java"], "java"),
    (&["kt", "kts"], "kotlin"),
    (&["rb"], "ruby"),
    (&["c", "h"], "c"),
    (&["cpp", "cc", "cxx", "hpp", "hh"], "cpp"),
    (&["cs"], "csharp"),
    (&["swift"], "swift"),
];

/// Image extensions a task needing [`CAPABILITY_VISION`] names.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// The language capability `path`'s extension names, if any.
pub fn language_of(path: &str) -> Option<&'static str> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|(extensions, _)| extensions.contains(&extension.as_str()))
        .map(|(_, language)| *language)
}

/// Whether `path` is an image a model must see to work on.
pub fn is_image(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| IMAGES.contains(&extension.to_ascii_lowercase().as_str()))
}

/// Whether `name` is a capability a profile may declare.
pub fn is_capability(name: &str) -> bool {
    name == CAPABILITY_VISION
        || name == CAPABILITY_LONG_CONTEXT
        || LANGUAGES.iter().any(|(_, language)| *language == name)
}

impl std::fmt::Debug for AgentProfile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentProfile")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_key", &"[REDACTED]")
            .field("base_url", &self.base_url)
            .field("temperature", &self.temperature)
            .field("context_window", &self.context_window)
            .field("prompt", &self.prompt)
            .field("tool_permissions", &self.tool_permissions)
            .field("fallback", &self.fallback)
            .field("escalate", &self.escalate)
            .field("budget_usd", &self.budget_usd)
            .field("reasoning", &self.reasoning)
            .field("capabilities", &self.capabilities)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    Coordinator,
    DomainLead,
    Worker,
    Reviewer,
    Planner,
}

#[deprecated(
    note = "superseded by koteli_core::execution::LifecycleState, which the runtime drives (ADR-0014); removed in a later release"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentState {
    Spawned,
    Assembling,
    Executing,
    Validating,
    Passing,
    Failing,
    Retrying,
    Suspended,
    Destroyed,
}

#[allow(deprecated)]
impl AgentState {
    pub fn is_active(&self) -> bool {
        !matches!(self, AgentState::Destroyed)
    }

    pub fn can_transition_to(&self, next: AgentState) -> bool {
        matches!(
            (self, next),
            (AgentState::Spawned, AgentState::Assembling)
                | (AgentState::Assembling, AgentState::Executing)
                | (AgentState::Executing, AgentState::Validating)
                | (AgentState::Executing, AgentState::Suspended)
                | (AgentState::Suspended, AgentState::Executing)
                | (AgentState::Validating, AgentState::Passing)
                | (AgentState::Validating, AgentState::Failing)
                | (AgentState::Failing, AgentState::Retrying)
                | (AgentState::Failing, AgentState::Destroyed)
                | (AgentState::Retrying, AgentState::Executing)
                | (AgentState::Passing, AgentState::Destroyed)
        )
    }
}

#[derive(Debug, Clone)]
pub struct AgentOutput {
    pub task_id: TaskId,
    pub agent_id: AgentId,
    pub changes: Vec<FileChange>,
    pub reasoning: String,
    pub token_usage: u64,
    pub latency_ms: u64,
    pub model: String,
    pub snapshot_id: koteli_shared::id::SnapshotId,
    /// How the agent used `check_change`, when it was offered the tool.
    pub change_checks: Option<ChangeCheckUse>,
    /// The files the agent read and did not change, which its commit
    /// requires unchanged.
    pub reads: Vec<crate::repository::FileRead>,
    /// The version each modified file's change was made from, by path,
    /// where the agent's overlay kept it
    /// ([`crate::repository::WorkspaceRepository::change_bases`]): what a
    /// merge needs when the file moved on before the commit (I-036).
    pub bases: std::collections::BTreeMap<String, Vec<u8>>,
    /// Whether `changes` are the work of the agent's child tasks, not its
    /// own edits: a coordinator's, which may rightly be empty when its
    /// children committed theirs. A worker's empty change is refused
    /// ([`crate::workflow::FILES_WRITTEN_CHECK`]).
    pub coordinated: bool,
}

/// How one attempt's agent used `check_change` (S4): the data that says
/// whether checking early saves failed tasks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeCheckUse {
    /// Checks that ran (refused calls past the bound not counted).
    pub calls: u32,
    /// Checks that built the project.
    pub passed: u32,
    /// Checks that found compile errors.
    pub failed: u32,
}

#[async_trait]
pub trait AgentBehavior: Send + Sync {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        bus: &EventBus,
    ) -> Result<AgentOutput, SystemError>;

    /// The authority the system compiled for this agent, which the runtime
    /// enforces on the children it submits; `None` holds no spawn grant.
    fn authority(&self) -> Option<&Authority> {
        None
    }

    /// The overlay whose reads the agent's change rests on, which the
    /// runtime checks against other tasks' commits while the agent runs;
    /// `None` for an agent that reads no repository.
    fn read_log(&self) -> Option<std::sync::Arc<crate::repository::WorkspaceRepository>> {
        None
    }
}

pub type BehaviorCreationError = Box<dyn Error + Send + Sync>;

/// A factory's refusal to build an attempt because a spend budget that
/// covers its task is spent: the runtime records the attempt as failed for
/// its budget, not as an agent failure. Reads as the error it wraps.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct BudgetRefusal(pub BehaviorCreationError);

#[async_trait]
pub trait BehaviorFactory: Send + Sync {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError>;

    /// A behavior for the next attempt of `task`, whose last attempt's
    /// change failed only because files it read changed before the commit
    /// ([`crate::workflow::READS_CHECK`]). The runtime keeps that attempt's
    /// checkpoint, so a factory may continue it instead of starting over;
    /// by default the attempt starts over.
    async fn continue_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        self.create_behavior(task, agent_id).await
    }

    /// `task`'s attempt filled its model's context window: move its next,
    /// continued attempt to a model with a larger one, and say how
    /// (`context window full on …; continued on …`); `None` when there is
    /// none, so the task fails as before (I-053 S2).
    async fn reroute_for_context(&self, _task: &Task) -> Option<String> {
        None
    }

    /// `task`'s attempt stalled for `reason`: move its next, continued
    /// attempt to a stronger tier, and say how (`stalled on …; continued on
    /// …`); `None` when there is none, so the task fails (I-075 S2).
    async fn reroute_for_stall(&self, _task: &Task, _reason: &str) -> Option<String> {
        None
    }

    /// The files that name one of `paths` (repository-relative), each edge
    /// once: what a commit of `paths` may affect beyond the files it
    /// changed. By default none are known.
    async fn file_dependents(&self, _paths: &[String]) -> Vec<ReadDependency> {
        Vec::new()
    }
}

#[deprecated(
    note = "never constructed; the runtime tracks agents itself (ADR-0014); removed in a later release"
)]
#[allow(deprecated)]
pub struct Agent {
    pub id: AgentId,
    pub role: AgentRole,
    pub capabilities: Vec<Capability>,
    pub state: AgentState,
    pub mailbox: Mailbox,
    pub behavior: Option<Box<dyn AgentBehavior>>,
}

#[allow(deprecated)]
impl Agent {
    pub fn new(role: AgentRole, capabilities: Vec<Capability>) -> Self {
        let id = AgentId::new();
        Self {
            id,
            role,
            capabilities,
            state: AgentState::Spawned,
            mailbox: Mailbox::new(id),
            behavior: None,
        }
    }

    pub fn with_id_and_behavior(
        id: AgentId,
        role: AgentRole,
        capabilities: Vec<Capability>,
        behavior: Box<dyn AgentBehavior>,
    ) -> Self {
        Self {
            id,
            role,
            capabilities,
            state: AgentState::Spawned,
            mailbox: Mailbox::new(id),
            behavior: Some(behavior),
        }
    }

    pub fn transition(&mut self, next: AgentState) -> Result<(), AgentError> {
        if !self.state.can_transition_to(next) {
            return Err(AgentError::SpawnFailed(format!(
                "invalid state transition: {:?} -> {:?}",
                self.state, next
            )));
        }
        self.state = next;
        Ok(())
    }

    pub fn sender(&self) -> mpsc::Sender<Message> {
        self.mailbox.sender()
    }
}

#[cfg(test)]
mod tests {
    use super::AgentProfile;

    #[test]
    fn capabilities_come_from_a_fixed_vocabulary_and_file_names() {
        use super::{is_capability, is_image, language_of};
        assert_eq!(language_of("tools/fmt.py"), Some("python"));
        assert_eq!(language_of("web/App.TSX"), Some("typescript"));
        assert_eq!(language_of("README.md"), None);
        assert!(is_image("docs/screen.PNG"));
        assert!(!is_image("src/lib.rs"));
        for known in ["vision", "long-context", "rust", "python", "cpp"] {
            assert!(is_capability(known), "{known}");
        }
        assert!(!is_capability("telepathy"));
    }
    use koteli_shared::task::ToolPermissions;

    #[test]
    fn agent_profile_debug_redacts_api_key() {
        let profile = AgentProfile {
            name: "reviewer".into(),
            description: "review".into(),
            provider: "test".into(),
            model: "test-model".into(),
            api_key: "provider-secret".into(),
            base_url: None,
            temperature: None,
            context_window: None,
            prompt: "review carefully".into(),
            tool_permissions: ToolPermissions::default(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
            consistency: None,
        };

        let formatted = format!("{profile:?}");
        assert!(formatted.contains("[REDACTED]"));
        assert!(!formatted.contains("provider-secret"));
    }
}
