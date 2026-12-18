use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::ChatBackend;
use koteli_protocol::{
    AgentSteeredResult, ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentStartParams,
    ChatAgentUndoParams, ChatAgentUndoResult, ChatSessionDelta, ChatSessionStartResult,
    DaemonStatusResult, GraphNodeDetail, TaskSummary,
};
use koteli_shared::event::EventRecord;
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;

use crate::error::CliResult;

mod daemon;
mod local;

pub use daemon::{DaemonGateway, select_remote, selected_remote, turn_root};
pub use local::LocalGateway;

/// A chat failure that says the user must set something up before any model
/// can answer: a provider `auth` error, as a turn with no model set up gets
/// with the one setup line as its message (I-088 S1). `Unavailable` (exit
/// 3) with that line alone; any other failure keeps its mapping.
///
/// WHY by kind and not by text: the category is data on the wire, and a
/// script reads the exit status, never the line's wording.
pub(crate) fn setup_refusal(
    error: &koteli_shared::error::LLMError,
) -> Option<crate::error::CliError> {
    match error {
        koteli_shared::error::LLMError::ProviderError(details)
            if details.kind == koteli_shared::error::ProviderErrorKind::Auth =>
        {
            Some(crate::error::CliError::Unavailable(details.message.clone()))
        }
        _ => None,
    }
}

#[async_trait]
pub trait TaskGateway: Send {
    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>>;
    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary>;
    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()>;
    /// Retry `task_id`; an interrupted one resumes unless `fresh`.
    async fn retry_task(&mut self, task_id: &TaskId, fresh: bool) -> CliResult<Retry>;
    /// Answer the merge approval `task_id` waits on; whether it allowed it.
    async fn approve_task(&mut self, task_id: &TaskId, deny: bool) -> CliResult<bool>;
    /// Whether the daemon runs coding tasks (`[subagents]
    /// run_coding_task`); `None` when it does not say (I-101 M2).
    fn runs_coding_tasks(&self) -> Option<bool> {
        None
    }
}

/// A retry's new task, and what it does with an interrupted attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    pub new_task_id: TaskId,
    /// For the user: resuming, or why it starts over.
    pub resume: Option<String>,
}

#[async_trait]
pub trait AgentGateway: Send {
    async fn list_agents(&mut self) -> CliResult<Vec<String>>;
    async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()>;
    /// The agent's card and timeline as the daemon's graph holds them.
    async fn inspect_agent(&mut self, agent_id: &AgentId) -> CliResult<GraphNodeDetail>;
    /// Hand a steering action to a running worker; it acts at its next
    /// boundary.
    async fn steer_agent(
        &mut self,
        agent_id: &AgentId,
        steer: AgentSteer,
    ) -> CliResult<AgentSteeredResult>;
    /// Whether the daemon runs coding tasks (`[subagents]
    /// run_coding_task`); `None` when it does not say (I-101 M2).
    fn runs_coding_tasks(&self) -> Option<bool> {
        None
    }
}

#[async_trait]
pub trait StatusGateway: Send {
    async fn status(&mut self) -> CliResult<DaemonStatusResult>;
}

#[async_trait]
pub trait ChatGateway: Send {
    async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>>;
}

/// Drives a conversational agent turn that runs behind the daemon boundary.
///
/// WHY: the tool loop, its file writes, and its shell commands all execute on
/// the far side of this trait. The CLI only starts a turn, renders what comes
/// back, and answers confirmations by id — so closing the CLI mid-turn cannot
/// abandon a half-applied workspace change.
///
/// Methods take `&self` because a caller must answer a confirmation while it is
/// still attached to the same turn's stream.
#[async_trait]
pub trait ChatAgentGateway: Send + Sync {
    async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> CliResult<ChatSessionStartResult>;

    /// Stream the turn `session_id`'s deltas from `cursor` until it reaches
    /// a terminal state, asking for the newer events named in `events`
    /// (ADR-0015); a gateway or daemon that cannot send them sends the
    /// older shapes.
    async fn attach(
        &self,
        session_id: &str,
        cursor: u64,
        events: &[&str],
        deltas: tokio::sync::mpsc::Sender<ChatSessionDelta>,
    ) -> CliResult<()>;

    async fn confirm_agent_tool(
        &self,
        params: ChatAgentConfirmParams,
    ) -> CliResult<ChatAgentConfirmResult>;

    /// Cancel the running turn of `conversation_id`; a conversation with no
    /// running turn is left alone.
    async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()>;

    /// Take back the file changes of the conversation's turn `session_id`,
    /// its newest that left any; refused while a turn runs, or when a file
    /// changed since.
    async fn undo_agent_turn(&self, params: ChatAgentUndoParams) -> CliResult<ChatAgentUndoResult>;
}

/// The newest agent turn of a conversation, as the daemon resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestTurn {
    pub session_id: String,
    pub running: bool,
    /// The oldest cursor the daemon still replays.
    pub oldest_cursor: u64,
}

/// The conversations a daemon keeps (ADR-0015): only a running `kotelid`
/// holds them, so only its gateway implements this.
#[async_trait]
pub trait ConversationGateway: Send + Sync {
    async fn list_conversations(&self) -> CliResult<koteli_protocol::SessionListResult>;

    /// The whole stored conversation, page by page.
    async fn read_conversation(
        &self,
        conversation_id: &str,
    ) -> CliResult<koteli_protocol::SessionMessagesResult>;

    /// Run a turn on the stored conversation with only its new messages.
    async fn send_to_conversation(
        &self,
        params: koteli_protocol::SessionSendParams,
    ) -> CliResult<ChatSessionStartResult>;

    /// The conversation's newest agent turn; `None` when it has none.
    async fn latest_turn(&self, conversation_id: &str) -> CliResult<Option<LatestTurn>>;

    /// Copy the conversation into a new one (`session.fork`, I-094) and
    /// return its summary; a daemon that cannot fork is `Unsupported`.
    async fn fork_conversation(
        &self,
        conversation_id: &str,
        title: Option<String>,
    ) -> CliResult<koteli_protocol::SessionSummary>;
}

/// Asks a side question of a session (I-094): the daemon's, or the
/// in-process chat's own.
#[async_trait]
pub trait SideQuestionGateway: Send + Sync {
    /// Ask `question` aside of conversation `conversation_id`, after the
    /// same panel's earlier `history`: the answer's text goes to `deltas`
    /// as it is made, and the whole answer is returned. Nothing is stored.
    async fn side_question(
        &self,
        conversation_id: &str,
        question: &str,
        history: Vec<koteli_protocol::SideQuestionExchange>,
        deltas: tokio::sync::mpsc::Sender<koteli_protocol::ChatStreamDelta>,
    ) -> CliResult<koteli_protocol::SessionSideQuestionResult>;
}

/// Reads the tasks a turn delegated.
///
/// WHY `&self`, unlike [`TaskGateway`]: `ask` shares one gateway with the
/// turn it is streaming.
#[async_trait]
pub trait SessionTaskGateway: Send + Sync {
    async fn list_tasks(&self) -> CliResult<Vec<TaskSummary>>;
}

#[async_trait]
pub trait EventSubscription: Send {
    async fn recv(&mut self) -> CliResult<Option<EventRecord>>;
}

/// Asks paired peers (I-059 S2).
#[async_trait]
pub trait PeerGateway: Send {
    async fn peer_delegate(
        &mut self,
        params: koteli_protocol::PeerDelegateParams,
    ) -> CliResult<koteli_protocol::PeerTaskResult>;
    async fn peer_task_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> CliResult<koteli_protocol::TaskSummary>;
    async fn peer_events_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> CliResult<koteli_protocol::PeerEventsResult>;
}

/// Checks signed grants (I-058 S2).
#[async_trait]
pub trait GrantGateway: Send {
    async fn verify_grant(&mut self, token: &str) -> CliResult<koteli_protocol::GrantVerifyResult>;
}

/// Reads the scheduler's waits (I-057 S4).
#[async_trait]
pub trait WaitsGateway: Send {
    async fn task_waits(&mut self) -> CliResult<koteli_protocol::TaskWaitsResult>;
}

/// Reads the Semantic World (I-055).
#[async_trait]
pub trait WorldGateway: Send {
    /// The world's version and newest steps.
    async fn world_status(&mut self) -> CliResult<koteli_protocol::WorldStatusResult>;
    /// The entities of `target`'s file: an entity id or a path.
    async fn world_entity(&mut self, target: &str)
    -> CliResult<koteli_protocol::WorldEntityResult>;
    /// The causes behind `target`, `depth` steps back (I-079).
    async fn world_why(
        &mut self,
        target: &str,
        depth: Option<usize>,
    ) -> CliResult<koteli_protocol::WorldWhyResult>;
    /// Whether the daemon runs coding tasks (`[subagents]
    /// run_coding_task`); `None` when it does not say (I-101 M2).
    fn runs_coding_tasks(&self) -> Option<bool> {
        None
    }
}

/// Lists the models usable providers serve (I-082 S7).
#[async_trait]
pub trait ModelGateway: Send {
    async fn list_models(
        &mut self,
        params: koteli_protocol::ModelListParams,
    ) -> CliResult<koteli_protocol::ModelListResult>;
}

/// The MCP servers the daemon runs, for `/mcp` in a chat and
/// `koteli-cli mcp list` (I-096 S3).
#[async_trait]
pub trait McpGateway: Send + Sync {
    async fn mcp(&self) -> CliResult<koteli_protocol::McpListResult>;
    /// Approve the project's `.mcp.json` server `name` (I-097 S2).
    async fn approve_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult>;
    /// Take back the approval of the project's server `name` (I-097 S2).
    async fn revoke_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult>;
}

/// The extensions the daemon's turns get, for `/plugins` in a chat and
/// `koteli-cli extension list` (I-097 S3).
#[async_trait]
pub trait ExtensionGateway: Send + Sync {
    async fn extensions(&self) -> CliResult<koteli_protocol::ExtensionListResult>;
}

/// The skills a turn would find, for `/skills` in a chat and
/// `koteli-cli skills list` (I-095 S3).
#[async_trait]
pub trait SkillsGateway: Send + Sync {
    async fn skills(&self) -> CliResult<koteli_protocol::SkillsListResult>;
}

/// What the user taught koteli, for `/memory` in a chat (I-093 S3).
///
/// WHY its own trait, by shared reference: a chat holds its gateway shared
/// while a turn streams, as it does for every other chat call.
#[async_trait]
pub trait TaughtMemoryGateway: Send + Sync {
    /// Every taught item, numbered as `memory.list` gives them.
    async fn taught(&self) -> CliResult<Vec<koteli_protocol::TaughtItemSummary>>;

    /// Remove item `number`, which must still read `text`.
    async fn remove_taught(
        &self,
        number: u32,
        text: &str,
    ) -> CliResult<koteli_protocol::MemoryRemoveResult>;
}

/// Reads the project memory (I-054).
#[async_trait]
pub trait MemoryGateway: Send {
    /// Items newest first; only those resting on `file` when given.
    async fn list_memory(
        &mut self,
        file: Option<&str>,
    ) -> CliResult<koteli_protocol::MemoryListResult>;
}

/// Reads the audit trail.
#[async_trait]
pub trait AuditGateway: Send {
    /// Every retained `SecurityDecision` record, oldest first, up to the
    /// newest event when asked; it does not wait for later ones.
    async fn security_decisions(&self) -> CliResult<Vec<EventRecord>>;
}

#[async_trait]
pub trait EventGateway: Send {
    async fn subscribe_task(&self, task_id: TaskId)
    -> CliResult<Box<dyn EventSubscription + Send>>;
}
