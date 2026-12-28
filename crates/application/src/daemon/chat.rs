//! Provider-neutral daemon chat use case.

mod agent;
mod coding_task;
mod injection;
mod instructions;
mod notices;
mod pending_servers;
mod prompt;
mod remember;
mod run_checks;
mod scopes;
mod session;
mod session_api;
mod session_store;
mod side_question;
mod skill;
mod steer;
mod subagents;
mod turn_snapshots;
mod unattended;
mod unfinished;
mod usage;
mod world_why;

pub use coding_task::{ChatApprovals, CodingTaskPipeline};
pub use session::ChatSessionError;
pub use session_store::SessionError;
pub use subagents::SubagentSettings;
pub use unattended::{AutomateMerge, SessionSettings, Unattended};
pub use usage::{ChatUsage, DURATION_BUCKETS_MS, DurationHistogram};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use koteli_agents::SeenFiles;
use koteli_core::audit::DecisionRecorder;
use koteli_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta,
};
use koteli_infrastructure::model::SamplingChatBackend;
use koteli_infrastructure::process::{AgentSandboxConfig, AgentShellMode};
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatAgentInputParams,
    ChatAgentInputResult, ChatAgentStartParams, ChatAgentUndoParams, ChatAgentUndoResult,
    ChatCompletionDelta, ChatCompletionParams, ChatCompletionResult, ChatSessionCancelledResult,
    ChatSessionDelta, ChatSessionResolveResult, ChatSessionResult, ChatSessionStartResult,
    ChatSessionStatus,
};
use koteli_shared::error::LLMError;
use koteli_shared::task::ToolPermissions;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use koteli_shared::event::Event;
use session::{ChatSession, TurnAnnouncer};
use tracing::warn;

use crate::ApplicationBehaviorFactory;
use crate::chat_tools::image;
use crate::chat_tools::{
    ChatPins, ChatWorkspaceStore, TurnBase, TurnWorkspace, UndoTarget, command_turn_tools,
    turn_workspace,
};
use crate::chat_undo::UndoStore;
use crate::code_graph::{self, CodeGraphService};
use crate::daemon::EventService;
use crate::project_context::attached_file;
use crate::protocol_conversion::{
    chat_failure_from_core, chat_message_to_core, chat_request_to_core, chat_response_from_core,
    chat_stream_delta_from_core, failed_turn_to_core,
};
use koteli_infrastructure::tools::{CommandToolConfig, InteractiveInputs};
use koteli_infrastructure::validation::InPlaceProjectCheck;

/// Describe an agent turn as the completion request it stands in for.
///
/// WHY: `chat_session.resolve` reports the pending request so a reconnecting
/// client can show what is running. An agent turn has no single provider
/// request, so it reports the turn's inputs instead.
fn agent_turn_request(params: &ChatAgentStartParams) -> ChatCompletionParams {
    // The conversation as it stood once the turn began: what an observer
    // shows while the turn streams.
    let turn = match &params.retry {
        Some(retry) => &retry.prepared,
        None => &params.messages,
    };
    ChatCompletionParams {
        profile_name: params.profile.clone(),
        messages: params.history.iter().chain(turn).cloned().collect(),
        system_prompt: params.system_prompt.clone(),
        tools: Vec::new(),
        request_context: koteli_protocol::LlmRequestContext {
            purpose: koteli_protocol::CHAT_AGENT_PURPOSE.into(),
            conversation_id: Some(params.conversation_id.clone()),
            ..koteli_protocol::LlmRequestContext::default()
        },
    }
}

/// Pick the system prompt for one request, completion or agent turn alike.
///
/// A named profile's prompt wins: the profile is the configured contract for
/// what the agent is. A blank one means "not set", not "run with no prompt".
/// Otherwise the caller's prompt applies.
fn effective_system_prompt<'a>(
    profile_prompt: Option<&'a str>,
    caller_prompt: Option<&'a str>,
) -> Option<&'a str> {
    profile_prompt
        .filter(|prompt| !prompt.trim().is_empty())
        .or(caller_prompt)
}

/// Whether `root` holds anything but dot-entries (`.git`, `.koteli`), the
/// router's [`ProjectState`](crate::router::ProjectState) (I-086 D3).
///
/// WHY not empty when the root cannot be read: an empty project routes a
/// change naming nothing to a task over the whole root, so a root koteli
/// cannot list keeps the turn with its model, as before.
fn project_state(root: &Path) -> crate::router::ProjectState {
    use crate::router::ProjectState;
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            warn!(root = %root.display(), %error, "the project root could not be listed for routing");
            return ProjectState::NotEmpty;
        }
    };
    for entry in entries {
        match entry {
            Ok(entry) if entry.file_name().to_string_lossy().starts_with('.') => {}
            Ok(_) => return ProjectState::NotEmpty,
            Err(error) => {
                warn!(root = %root.display(), %error, "the project root could not be listed for routing");
                return ProjectState::NotEmpty;
            }
        }
    }
    ProjectState::Empty
}

/// The role profile a turn runs, or `None` for auto mode: the turn's own
/// choice, else the daemon's `default_agent`, where
/// [`AUTO_AGENT`](koteli_protocol::AUTO_AGENT) names auto mode.
fn turn_role<'a>(requested: Option<&'a str>, default_agent: &'a str) -> Option<&'a str> {
    match requested.unwrap_or(default_agent) {
        koteli_protocol::AUTO_AGENT => None,
        name => Some(name),
    }
}

/// What an auto turn may do: read, write, run commands, and read the web,
/// as the seeded `build` profile grants. It is also the authority
/// `run_coding_task` and `run_checks` require.
///
/// WHY the whole set (I-087 S1, the user's D1): the root does the work, as
/// other harnesses' main agents do. An auto turn that could only read handed
/// even a one-line fix to a delegated worker, and delegated work merged 2 of
/// 44 times in the user's own runs. Each write and each command is still
/// confirmed (`confirm_each_command`), unless the session allowed them.
const AUTO_PERMISSIONS: ToolPermissions = ToolPermissions {
    read: true,
    write: true,
    bash: true,
    web: true,
};

/// The prompt an auto turn runs with when no profile supplies one.
///
/// WHY it agrees with the `agent` tool's description: the model was told
/// both to hand every change off and to make small edits itself, and could
/// obey only one (I-087, F3).
///
/// WHY one sentence on agents (I-103 S17): every request carries the
/// prompt, and only a turn that uses agents loads their tool, whose
/// definition says how.
///
/// WHY an explorer only for more than fits (I-103 S9, ADR-0024): told to
/// use one for any question that needs many files read, the turn did so on
/// P27 in two runs of three, waited about 300 s, and read the same code
/// again itself; the run without one was the fastest.
///
/// WHY no line telling the turn to check, build, or test (I-103 S11, the
/// user's pick): with "call run_checks or run the command, and answer with
/// what it found" P12 ran 7–24 `bash` checks a run, without it 3–8; the
/// turn keeps `run_checks` and `bash` and runs them when it needs to.
///
/// WHY the last sentence (I-103 S20): the user waits for every token of an
/// answer, and koteli's were longer than pi's. WHY both halves: with pi's
/// words, "Be concise in your responses.", the turn also looked less, and 4
/// of 14 answers on P11 and P27 lacked something asked for; with these none
/// of 16 did.
const AUTO_PROMPT: &str = "You are koteli, a coding assistant. Answer questions by reading the \
project yourself. Make changes yourself with the file tools, and run commands when you need them. \
Use agents only when the user asks for them or a question needs more read than fits in your \
context: load the agent tool first. From the conversation, decide which earlier messages belong \
to the new request. Keep your final answer short, but leave out nothing that was asked for.";

/// Decide what one agent turn may touch.
///
/// A named profile's grant wins outright. Without one there is nothing to
/// inherit, so the turn falls back to the interactive chat tool set. Shell
/// stays off there: it is the one capability a per-call confirmation cannot
/// bound, so it has to be granted by name. Writes are still gated per call
/// unless the caller asked for `allow_destructive`.
fn turn_permissions(profile_grant: Option<ToolPermissions>) -> ToolPermissions {
    profile_grant.unwrap_or(ToolPermissions {
        read: true,
        write: true,
        bash: false,
        web: true,
    })
}

/// The tools a turn's own workspace opens with: its whole grant, except
/// that an auto turn has no `bash` on a daemon whose shell is off.
///
/// WHY: a workspace granted `bash` with `[agent_shell].mode = "disabled"`
/// refuses to open, which is right for an agent profile that asks for a
/// shell, but auto mode is every turn that names no agent: it still reads,
/// writes, delegates, and checks (I-087 S1). Delegation and checks keep the
/// whole grant, as before.
fn auto_workspace_permissions(
    auto: bool,
    shell_mode: AgentShellMode,
    permissions: ToolPermissions,
) -> ToolPermissions {
    if auto && shell_mode == AgentShellMode::Disabled {
        ToolPermissions {
            bash: false,
            ..permissions
        }
    } else {
        permissions
    }
}

/// Refuse a retry whose offsets do not fit the history it arrived with.
///
/// WHY: the offsets come from a client, and the core agent slices the
/// conversation with them. Out-of-range values would panic inside the daemon's
/// turn task instead of failing one request.
fn validate_retry(
    history_len: usize,
    retry: &koteli_protocol::ChatFailedTurn,
) -> Result<(), String> {
    let history_len = u64::try_from(history_len).unwrap_or(u64::MAX);
    if retry.turn_start <= retry.checkpoint_len && retry.checkpoint_len <= history_len {
        return Ok(());
    }
    Err(format!(
        "retry offsets {}..{} do not fit a history of {history_len} messages",
        retry.turn_start, retry.checkpoint_len
    ))
}

/// How daemon agent turns build their workspace.
#[derive(Clone, Debug)]
pub struct AgentWorkspaceSettings {
    /// Project this daemon serves; turns never operate outside it.
    pub project_root: PathBuf,
    /// Where turns keep their store and web cache, outside the project.
    pub state: super::StateRoot,
    /// The configured `[agent_shell].mode`, honored as tasks honor it.
    pub shell_mode: AgentShellMode,
    /// The configured `[agent_sandbox]`, required when the shell runs in OCI.
    pub sandbox: Option<AgentSandboxConfig>,
    /// Root of the repository the task pipeline commits to, or `None` when
    /// tasks run against an in-memory repository.
    ///
    /// WHY: a turn delegates coding work only where the task's commit lands
    /// in the same files the turn reads; an in-memory task would report a
    /// change nobody can see.
    pub task_repository_root: Option<PathBuf>,
    /// The configured `auto_compact_threshold`: the context-window fill
    /// percentage at which a turn warns its client.
    pub auto_compact_threshold: u8,
    /// The configured `[image]` endpoint, or `None` when `create_image` is
    /// not offered.
    pub image_generation: Option<image::ImageGeneration>,
    /// The operator's `[[command_tool]]` entries, already validated.
    pub command_tools: Vec<CommandToolConfig>,
    /// The `[mcp_servers]` the daemon runs, shared by every turn so a
    /// server starts once and is kept (ADR-0021).
    pub mcp: Arc<koteli_infrastructure::mcp::McpServers>,
    /// The project's validation checks and command lines, whose runs in a
    /// turn are kept as checks of what it commits (I-081 S3); empty when
    /// the daemon validates nothing.
    pub validation_commands: Vec<(String, String)>,
    /// The `~/.koteli` whose `MEMORY.md` files a turn reads and `remember`
    /// writes (ADR-0019); `None` keeps them under [`Self::state`].
    pub memory_home: Option<PathBuf>,
}

/// Resolve the workspace an agent turn asked for, refusing anything outside
/// the project this daemon serves.
///
/// WHY: the daemon socket is unauthenticated loopback, and an agent turn
/// writes files. Without this check any local process could aim the daemon's
/// tools at a directory outside the project — a boundary tasks already keep.
/// Both sides are canonicalized so `..` segments and symlinks cannot step out.
/// A relative root resolves against the project, since the daemon cannot know
/// the client's working directory.
fn confined_turn_root(project_root: &Path, requested: &str) -> Result<PathBuf, String> {
    let project = std::fs::canonicalize(project_root).map_err(|error| {
        format!(
            "project root {} is unavailable: {error}",
            project_root.display()
        )
    })?;
    let requested_path = Path::new(requested);
    let candidate = if requested_path.is_absolute() {
        requested_path.to_path_buf()
    } else {
        project.join(requested_path)
    };
    let root = std::fs::canonicalize(&candidate)
        .map_err(|error| format!("turn root {requested} is unavailable: {error}"))?;
    if !root.starts_with(&project) {
        return Err(format!(
            "this daemon serves {}, and {} is not in it: start `kotelid` in that folder too",
            project.display(),
            root.display()
        ));
    }
    if !root.is_dir() {
        return Err(format!("turn root {} is not a directory", root.display()));
    }
    Ok(root)
}

/// The profile that summarizes a session when `agents.toml` has it.
pub(crate) const COMPACTOR_PROFILE: &str = "compactor";

#[derive(Clone)]
pub struct ChatService {
    behaviors: Arc<ApplicationBehaviorFactory>,
    workspace: AgentWorkspaceSettings,
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
    conversation_sessions: Arc<Mutex<HashMap<String, String>>>,
    /// Conversations a client has explicitly interrupted/cancelled. While a
    /// conversation id is present, automatic agent-loop continuations for it
    /// are refused so the working agent stops at the next session boundary.
    /// A fresh user-initiated turn clears the entry.
    conversation_interrupted: Arc<Mutex<HashSet<String>>>,
    /// Confirmation replies held by running daemon agent turns.
    pending_confirmations: agent::PendingConfirmations,
    /// Where turns delegate coding work, when this daemon can take it.
    coding_tasks: Option<CodingTaskPipeline>,
    /// What runs the project's own checks for a staged turn's `run_checks`
    /// (I-085 S3), only where turns can be staged (`run_coding_task`), and
    /// the checks it enables, which a turn in place runs where its `bash`
    /// runs (ADR-0025 Decision 5); `None` where no task repository is on
    /// disk.
    project_checks: Option<(
        Option<Arc<dyn koteli_core::validation::ProjectCheck>>,
        koteli_infrastructure::validation::ValidationConfig,
    )>,
    /// The project's code graph, shared by every turn's code-graph tools.
    code_graph: CodeGraphService,
    /// How the `agent` tool's agents run, and whether `run_coding_task` is
    /// offered (`[subagents]`).
    subagents: SubagentSettings,
    /// What a turn is offered beyond the default set (`[tools] extra`).
    extra_tools: crate::chat_tools::ExtraTools,
    /// What takes each committed turn back, for `chat_agent.undo`.
    undo: UndoStore,
    /// Input queues for live interactive `bash` calls, keyed by
    /// `(conversation_id, call_id)`. A turn's call registers a receiver here;
    /// a client answers over `chat_agent.input`.
    interactive_inputs: Arc<InteractiveInputs>,
    /// Where agent turns announce that they start and end (ADR-0012).
    events: EventService,
    /// What every agent turn's own provider calls spent.
    usage: usage::ChatUsageTotals,
    /// How long agent turns took.
    turn_times: usage::ChatTurnTimes,
    /// The daemon's snapshot pins, which each turn's commit pins into the
    /// running task workers; `None` where no task repository runs on disk.
    pins: Option<Arc<koteli_core::snapshot_pins::PinRegistry>>,
    /// The project's conversations (ADR-0015).
    conversations: session_store::SessionStore,
    /// What a prompt does while no client can answer it (ADR-0015).
    unattended: Unattended,
    /// How turns are routed (I-056 S5), and the world whose definitions
    /// messages may name.
    router: crate::router::RouterMode,
    router_world: Option<crate::world::WorldService>,
    /// The agent a turn that names none runs (`default_agent`);
    /// [`AUTO_AGENT`](koteli_protocol::AUTO_AGENT) unless configured.
    default_agent: String,
    /// Where a turn's compiled context about the files its message names
    /// comes from (I-062 S2); none, no such context.
    turn_context: Option<Arc<crate::agent::ApplicationBehaviorFactory>>,
    /// The tasks a conversation's ledger is read from (I-069).
    task_ledger: Option<super::TaskService>,
    /// Where a turn that names `provider/model` finds that provider (I-082
    /// S9); `None`, such a turn is refused.
    models: Option<Arc<super::ModelCatalogService>>,
    /// The last model a client chose, which an auto-mode turn with no model
    /// of its own runs on; `None` keeps none (tests, no home).
    default_model: Option<super::DefaultModel>,
    /// The snapshots turns that write in place share, by turn root.
    snapshots: turn_snapshots::TurnSnapshots,
}

/// Where a starting turn's conversation comes from.
enum TurnSource {
    /// `chat_agent.start`: the client's `history` replaces the stored
    /// conversation (the import of ADR-0015 Decision 2).
    Import,
    /// `conversation.send`: the stored conversation, as read at `revision`.
    Stored {
        revision: u64,
        unattended: Option<koteli_protocol::UnattendedMode>,
        /// The turn's history holds more than the stored conversation: what
        /// [`unfinished::restore`] added, stored as the turn begins.
        carried: bool,
    },
}

/// Why `chat_agent.undo` took nothing back.
#[derive(Debug, thiserror::Error)]
pub enum ChatUndoError {
    #[error("a turn is running for this conversation; wait for it or interrupt it")]
    TurnInProgress,
    #[error(transparent)]
    Undo(#[from] crate::chat_undo::UndoError),
}

/// How [`ChatAgentEvent::UserMessage`] and
/// [`ChatAgentEvent::PromptResolved`] name a caller in this process (the CLI's
/// local gateway), which has no connection.
pub const IN_PROCESS: &str = "in-process";

struct SessionEntry {
    session: Arc<ChatSession>,
    last_access: Instant,
}

impl ChatService {
    /// `coding_tasks` is where turns that may write and execute delegate
    /// coding work; `None` withholds `run_coding_task` from every turn.
    /// `code_graph` must index `workspace.project_root`. Agent turns
    /// announce their start and end on `events`.
    pub fn new(
        behaviors: Arc<ApplicationBehaviorFactory>,
        workspace: AgentWorkspaceSettings,
        coding_tasks: Option<CodingTaskPipeline>,
        code_graph: CodeGraphService,
        events: EventService,
    ) -> Self {
        let conversations =
            session_store::SessionStore::new(workspace.state.sessions_dir(&workspace.project_root));
        Self {
            behaviors,
            workspace,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_interrupted: Arc::new(Mutex::new(HashSet::new())),
            pending_confirmations: Arc::new(Mutex::new(HashMap::new())),
            coding_tasks,
            code_graph,
            subagents: SubagentSettings::default(),
            extra_tools: crate::chat_tools::ExtraTools::new(),
            undo: UndoStore::default(),
            interactive_inputs: Arc::new(InteractiveInputs::new()),
            events,
            usage: usage::ChatUsageTotals::default(),
            turn_times: usage::ChatTurnTimes::default(),
            pins: None,
            conversations,
            unattended: Unattended::default(),
            router: crate::router::RouterMode::default(),
            default_agent: koteli_protocol::AUTO_AGENT.to_owned(),
            router_world: None,
            turn_context: None,
            project_checks: None,
            task_ledger: None,
            models: None,
            default_model: None,
            snapshots: turn_snapshots::TurnSnapshots::default(),
        }
    }

    /// Route each turn by `mode`, finding named definitions in `world`.
    pub fn with_router(
        mut self,
        mode: crate::router::RouterMode,
        world: Option<crate::world::WorldService>,
    ) -> Self {
        self.router = mode;
        self.router_world = world;
        self
    }

    /// Run a turn that names no agent on `agent`, or in auto mode when it
    /// is [`AUTO_AGENT`](koteli_protocol::AUTO_AGENT).
    pub fn with_default_agent(mut self, agent: impl Into<String>) -> Self {
        self.default_agent = agent.into();
        self
    }

    /// Run the `agent` tool's agents, and offer `run_coding_task`, as
    /// `settings` say.
    pub fn with_subagents(mut self, settings: SubagentSettings) -> Self {
        self.subagents = settings;
        self
    }

    /// Offer each turn `extra` beside the default set (`[tools] extra`,
    /// I-098 A4).
    pub fn with_extra_tools(mut self, extra: crate::chat_tools::ExtraTools) -> Self {
        self.extra_tools = extra;
        self
    }

    /// Answer turns that name `provider/model` through `catalog`, and keep
    /// the last chosen model in `default_model` (I-082 S9).
    pub(crate) fn with_models(
        mut self,
        catalog: Arc<super::ModelCatalogService>,
        default_model: Option<super::DefaultModel>,
    ) -> Self {
        self.models = Some(catalog);
        self.default_model = default_model;
        self
    }

    /// Keep `model`, a client's explicit choice, as the default for later
    /// auto-mode turns. WHY a warning only: failing to remember a choice
    /// must not fail the turn that made it.
    pub(crate) fn remember_model(&self, model: Option<&str>) {
        if let (Some(default), Some(model)) = (&self.default_model, model)
            && let Err(error) = default.save(model)
        {
            warn!(%error, "the chosen model is not kept as the default");
        }
    }

    /// The model an auto-mode turn with no model of its own runs on.
    pub(crate) fn remembered_model(&self) -> Option<String> {
        let default = self.default_model.as_ref()?;
        match default.load() {
            Ok(model) => model,
            Err(error) => {
                // WHY on the daemon's model: a broken file loses a
                // preference, not the conversation; the warning names it.
                warn!(%error, "the default model is unreadable; the daemon's model answers");
                None
            }
        }
    }

    /// What a turn's backend refusal reaches its client as. With no model
    /// set up it is a provider `auth` error whose message is the one setup
    /// line (I-088 S1), naming the providers usable now; any other refusal
    /// stays an invalid response, as before.
    ///
    /// WHY `auth`: as with a missing key, nothing can answer until the user
    /// sets something up, and the error is terminal, never retried or
    /// waited out as an outage; `koteli-cli` exits 3 (unavailable) on it.
    fn backend_refusal(&self, error: &crate::agent::ChatBackendResolutionError) -> LLMError {
        if matches!(
            error,
            crate::agent::ChatBackendResolutionError::Backend(
                crate::agent::BackendResolutionError::NoModel
            )
        ) {
            let usable = self
                .models
                .as_ref()
                .map(|catalog| catalog.usable_providers())
                .unwrap_or_default();
            return LLMError::provider_error(
                "",
                koteli_shared::error::ProviderErrorKind::Auth,
                None,
                None,
                super::models::no_model_line(&usable),
            );
        }
        LLMError::InvalidResponse {
            reason: error.to_string(),
        }
    }

    /// The context window the provider says the turn's model has: `model`
    /// (`provider/model`), else `profile`'s, else the daemon's own.
    async fn said_context_window(&self, model: Option<&str>, profile: Option<&str>) -> Option<u64> {
        let catalog = self.models.as_ref()?;
        if let Some((provider, model)) = model.and_then(koteli_protocol::split_model_id) {
            return catalog.context_window(provider, model).await;
        }
        let Some(profile) = profile.and_then(|name| self.behaviors.profiles().get(name)) else {
            return catalog.daemon_context_window().await;
        };
        // WHY not with a server of its own: the catalog knows only the
        // provider's.
        if profile.base_url.is_some() {
            return None;
        }
        catalog
            .context_window(&profile.provider, &profile.model)
            .await
    }

    /// The backend `model` (`provider/model`) answers with, prompt and
    /// tools staying `role`'s.
    async fn resolve_named_model(
        &self,
        role: Option<&str>,
        model: &str,
    ) -> Result<crate::agent::ResolvedChatBackend, String> {
        let (provider, model_id) = koteli_protocol::split_model_id(model)
            .ok_or_else(|| format!("model {model:?} is not provider/model"))?;
        let catalog = self
            .models
            .as_ref()
            .ok_or_else(|| "this daemon cannot run a turn on a named model".to_owned())?;
        let endpoint = catalog.endpoint(provider)?;
        self.behaviors
            .resolve_chat_backend_on_model(role, &endpoint, model_id)
            .await
            .map_err(|error| error.to_string())
    }

    /// Read each conversation's ledger from `tasks` (I-069 S2).
    pub fn with_task_ledger(mut self, tasks: super::TaskService) -> Self {
        self.task_ledger = Some(tasks);
        self
    }

    /// The ledger of conversation `id`: its delegated tasks and what their
    /// commits changed, or `None` when it delegated nothing.
    async fn ledger(&self, id: &str) -> Option<String> {
        let tasks = self.task_ledger.as_ref()?.list_tasks().await.ok()?;
        let changes = match &self.router_world {
            Some(world) => world.changes_by_task().await.unwrap_or_else(|error| {
                warn!(conversation = %id, %error, "a task's changes could not be read for the ledger");
                Default::default()
            }),
            None => Default::default(),
        };
        crate::ledger::ledger(&tasks, &changes, id)
    }

    /// Offer `run_checks` wherever `run_coding_task` is offered (I-085 S3):
    /// a staged turn's runs the project's checks through `checks`, a turn
    /// in place's runs `in_place`'s enabled checks where its `bash` runs
    /// (ADR-0025 Decision 5).
    pub fn with_project_checks(
        mut self,
        checks: Option<Arc<dyn koteli_core::validation::ProjectCheck>>,
        in_place: koteli_infrastructure::validation::ValidationConfig,
    ) -> Self {
        self.project_checks = Some((checks, in_place));
        self
    }

    /// Give each turn the compiled history of the files its message names
    /// (I-062 S2), from `factory`'s memory and world.
    pub fn with_turn_context(
        mut self,
        factory: Arc<crate::agent::ApplicationBehaviorFactory>,
    ) -> Self {
        self.turn_context = Some(factory);
        self
    }

    /// What the user taught koteli, here and in every project (ADR-0019),
    /// read again for each turn so an edit of the files applies at once.
    fn taught_memory(&self) -> crate::taught_memory::TaughtMemory {
        let home = self
            .workspace
            .memory_home
            .as_deref()
            .unwrap_or_else(|| self.workspace.state.root());
        crate::taught_memory::TaughtMemory::new(home, &self.workspace.project_root)
    }

    /// The skills for a turn here (ADR-0020), found again for each turn so a
    /// skill added or edited applies at once; each skipped or hidden one is
    /// logged with why.
    fn skills(&self) -> crate::skills::Skills {
        let home = self
            .workspace
            .memory_home
            .as_deref()
            .unwrap_or_else(|| self.workspace.state.root());
        let skills = crate::skills::SkillFolders::new(home, &self.workspace.project_root).find();
        for skipped in &skills.skipped {
            // WHY info: `/skills` shows it; a warning would print into the
            // in-process chat on every turn.
            tracing::info!(path = %skipped.path.display(), reason = %skipped.reason, "skill skipped");
        }
        for hidden in &skills.hidden {
            tracing::info!(
                skill = %hidden.skill.name,
                folder = %hidden.skill.folder.display(),
                by = %hidden.by.display(),
                "skill hidden by another of the same name"
            );
        }
        skills
    }

    /// The compiled context about the files `params`' last user message
    /// names, as guidance for every call of the turn; none for a retry, a
    /// message naming nothing, nothing to say, or a daemon that does not
    /// offer `run_coding_task`.
    ///
    /// WHY whatever the router's mode: the history answers a question as
    /// much as it steers a change (I-062 S1).
    ///
    /// WHY only with `run_coding_task` (I-098 A2): the ledger and project
    /// memory it compiles are written only by delegated tasks, and the audit
    /// saw a default turn's block say only that a commit passed; no reference
    /// harness compiles one, each model reads files with its tools.
    async fn turn_context(
        &self,
        params: &ChatAgentStartParams,
    ) -> Option<koteli_core::tool::ChatMessage> {
        let factory = self.turn_context.as_ref()?;
        if params.retry.is_some() || !self.subagents.run_coding_task {
            return None;
        }
        let message = params
            .messages
            .iter()
            .rev()
            .find(|message| message.role == koteli_protocol::ChatRole::User)?;
        let resolver = koteli_infrastructure::project_path::ProjectPathResolver::new(
            &self.workspace.project_root,
        )
        .ok()?;
        let definitions = match &self.router_world {
            Some(world) => world.definition_files().await,
            None => Default::default(),
        };
        // WHY the path policy: a path a message names is the user's text and
        // must not reach outside the project.
        let files = crate::router::named_files(
            &message.content,
            |path| resolver.resolve_file(path).is_ok_and(|file| file.is_file()),
            |name| definitions.get(name).cloned().unwrap_or_default(),
        );
        let ledger = self.ledger(&params.conversation_id).await;
        let text = factory
            .files_context(files, &message.content, &params.conversation_id, ledger)
            .await?;
        Some(koteli_core::tool::ChatMessage::untrusted_user(
            text,
            "chat_context",
        ))
    }

    /// Join the last user message of `messages` to a running task the
    /// running turn `current` of `conversation_id` delegated (I-063 S2): a
    /// steering ask to its worker, a notice queued for the conversation, and
    /// `current`'s session as the result with the task it joined. `None`
    /// when the message joins no task.
    async fn inject(
        &self,
        conversation_id: &str,
        messages: &[koteli_protocol::ChatMessage],
        current: &str,
    ) -> Result<Option<ChatSessionStartResult>, ChatSessionError> {
        let Some(pipeline) = &self.coding_tasks else {
            return Ok(None);
        };
        let Some(message) = messages
            .iter()
            .rev()
            .find(|message| message.role == koteli_protocol::ChatRole::User)
        else {
            return Ok(None);
        };
        // WHY the conversation: a delegated task's `session` is its
        // conversation's id, not the turn's session id.
        let running = pipeline.running_tasks(conversation_id).await;
        if running.is_empty() {
            return Ok(None);
        }
        let named = self.named_files(&message.content).await;
        if let Some(control) = injection::control_of(&message.content) {
            return self
                .steer_running(conversation_id, current, &running, &named, &control)
                .await
                .map(Some);
        }
        let Some(task) = injection::pick(
            &running,
            &named,
            crate::router::is_question(&message.content),
        ) else {
            return Ok(None);
        };
        let Some(agent) = task.agent else {
            return Err(ChatSessionError::TaskNotWorking(format!(
                "{} is not working right now; try again when it is",
                task.task_id
            )));
        };
        pipeline
            .ask_worker(task.task_id, agent, message.content.trim())
            .await
            .map_err(|error| {
                ChatSessionError::TaskNotWorking(format!("{}: {error}; try again", task.task_id))
            })?;
        let notice =
            session_store::task_notice(injection::notice_text(task.task_id, &message.content));
        if let Err(error) = self.conversations.append_notice(conversation_id, notice) {
            warn!(conversation = %conversation_id, %error, "the joined task's notice was not kept");
        }
        tracing::info!(conversation = %conversation_id, task = %task.task_id, "a message joined a running task");
        Ok(Some(ChatSessionStartResult {
            session_id: current.to_owned(),
            next_cursor: 0,
            status: ChatSessionStatus::Running,
            joined_task: Some(task.task_id.to_string()),
        }))
    }

    /// Pause, resume, or redirect the running task a control message
    /// addresses (I-074 S2), or ask which when several run and it names
    /// none. No new turn starts either way.
    async fn steer_running(
        &self,
        conversation_id: &str,
        current: &str,
        running: &[injection::RunningTask],
        named: &[String],
        control: &injection::Control,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let Some(pipeline) = &self.coding_tasks else {
            return Err(ChatSessionError::TaskNotWorking("no task pipeline".into()));
        };
        let (text, joined) = match injection::pick_steered(running, named) {
            injection::Steered::One(task) => {
                let Some(agent) = task.agent else {
                    return Err(ChatSessionError::TaskNotWorking(format!(
                        "{} is not working right now; try again when it is",
                        task.task_id
                    )));
                };
                pipeline
                    .steer_worker(task.task_id, agent, control)
                    .await
                    .map_err(|error| {
                        ChatSessionError::TaskNotWorking(format!(
                            "{}: {error}; try again",
                            task.task_id
                        ))
                    })?;
                tracing::info!(conversation = %conversation_id, task = %task.task_id, ?control, "a chat message steered a running task");
                (
                    injection::control_notice(task.task_id, control),
                    Some(task.task_id.to_string()),
                )
            }
            injection::Steered::Ambiguous(tasks) => (injection::which_task_notice(&tasks), None),
            injection::Steered::None => ("No running task to steer.".to_owned(), None),
        };
        if let Err(error) = self
            .conversations
            .append_notice(conversation_id, session_store::task_notice(text))
        {
            warn!(conversation = %conversation_id, %error, "a steering notice was not kept");
        }
        Ok(ChatSessionStartResult {
            session_id: current.to_owned(),
            next_cursor: 0,
            status: ChatSessionStatus::Running,
            joined_task: joined,
        })
    }

    /// The project files `message` names, by path or definition.
    async fn named_files(&self, message: &str) -> Vec<String> {
        let Ok(resolver) = koteli_infrastructure::project_path::ProjectPathResolver::new(
            &self.workspace.project_root,
        ) else {
            return Vec::new();
        };
        let definitions = match &self.router_world {
            Some(world) => world.definition_files().await,
            None => Default::default(),
        };
        crate::router::named_files(
            message,
            |path| resolver.resolve_file(path).is_ok_and(|file| file.is_file()),
            |name| definitions.get(name).cloned().unwrap_or_default(),
        )
    }

    /// The route of `params`' last user message, unless routing is off.
    async fn route_turn(
        &self,
        params: &ChatAgentStartParams,
        mode: crate::router::RouterMode,
    ) -> Option<crate::router::Route> {
        if mode == crate::router::RouterMode::Off || params.retry.is_some() {
            return None;
        }
        let message = params
            .messages
            .iter()
            .rev()
            .find(|message| message.role == koteli_protocol::ChatRole::User)?;
        let resolver = koteli_infrastructure::project_path::ProjectPathResolver::new(
            &self.workspace.project_root,
        )
        .ok()?;
        let definitions = match &self.router_world {
            Some(world) => world.definition_files().await,
            None => Default::default(),
        };
        // WHY the path policy: a path a message names is the user's text and
        // must not reach outside the project.
        // A new file a change names must be one the path policy lets a task
        // write, and not there yet (I-083 R3).
        let route = crate::router::route_with_new_files(
            &message.content,
            project_state(&self.workspace.project_root),
            |path| resolver.resolve_file(path).is_ok_and(|file| file.is_file()),
            |path| {
                resolver
                    .resolve_write(path)
                    .is_ok_and(|file| !file.exists())
            },
            |name| definitions.get(name).cloned().unwrap_or_default(),
        );
        tracing::info!(conversation = %params.conversation_id, route = %route.line(), "the turn was routed");
        Some(route)
    }

    /// Run turns' prompts by `unattended`'s settings, and publish each
    /// running turn's mode there for the coding-task approvals.
    pub fn with_unattended(mut self, unattended: Unattended) -> Self {
        self.unattended = unattended;
        self
    }

    /// Commit each turn through `pins`, so running task workers keep
    /// reading what a turn's commit replaced until their next model turn
    /// and are told what went stale.
    pub fn with_snapshot_pins(
        mut self,
        pins: Arc<koteli_core::snapshot_pins::PinRegistry>,
    ) -> Self {
        self.pins = Some(pins);
        self
    }

    /// The pins for a turn rooted at `root` in chat `session`: `None`
    /// without a registry, or when `root` is not inside the task workers'
    /// repository, whose paths the pins are named by.
    fn turn_pins(&self, root: &Path, session: &str) -> Option<ChatPins> {
        let registry = self.pins.clone()?;
        let repository = self.workspace.task_repository_root.as_ref()?;
        let prefix = std::fs::canonicalize(repository)
            .map_err(|error| error.to_string())
            .and_then(|repository| {
                root.strip_prefix(&repository)
                    .map(Path::to_path_buf)
                    .map_err(|_| format!("outside {}", repository.display()))
            });
        match prefix {
            Ok(prefix) => Some(ChatPins {
                registry,
                session: session.to_owned(),
                prefix,
                // WHY the router's world: it is the daemon's world whatever
                // the routing mode (I-061 S3).
                conflicts: self
                    .router_world
                    .clone()
                    .map(|world| Arc::new(world) as Arc<dyn koteli_core::world::EntityConflicts>),
            }),
            Err(error) => {
                warn!(root = %root.display(), "turn commits are not pinned: {error}");
                None
            }
        }
    }

    /// Keep undo records in `undo`, such as one that writes through to a
    /// journal under the user's koteli home, instead of in memory only.
    pub fn with_undo_store(mut self, undo: UndoStore) -> Self {
        self.undo = undo;
        self
    }

    /// What agent turns' own provider calls spent since this service
    /// started, by model; delegated tasks' usage is not in it.
    pub fn usage(&self) -> std::collections::BTreeMap<String, ChatUsage> {
        self.usage.snapshot()
    }

    /// How long agent turns took since this service started, by how they
    /// ended (`completed`, `failed`, `interrupted`): from the turn's start to
    /// its end, waits for a human or a delegated task included.
    pub fn turn_times(&self) -> std::collections::BTreeMap<&'static str, DurationHistogram> {
        self.turn_times.snapshot()
    }

    /// Where the daemon adds notices to conversations, shared with the
    /// coding-task approvals (ADR-0017).
    pub(crate) fn notice_board(&self) -> notices::NoticeBoard {
        notices::NoticeBoard::new(self.conversations.clone(), self.events.clone())
    }

    /// Answer the merge approval `task` waits on from outside any chat
    /// (`koteli-cli task approve`, ADR-0017): allow it, or refuse it when
    /// `deny`.
    pub fn answer_task_approval(
        &self,
        task: koteli_shared::id::TaskId,
        deny: bool,
    ) -> Result<bool, super::DaemonApplicationError> {
        let answered = self
            .coding_tasks
            .as_ref()
            .is_some_and(|pipeline| pipeline.approvals().answer(task, !deny));
        if answered {
            Ok(!deny)
        } else {
            Err(super::DaemonApplicationError::NotFound(format!(
                "task {task} is not waiting for a merge approval"
            )))
        }
    }

    /// Add a task notice to conversation `session` and tell its clients,
    /// once it is stored (ADR-0017 Decision 2).
    pub(crate) async fn post_task_notice(&self, session: &str, text: String) {
        self.notice_board().post(session, text).await;
    }

    /// Resolve the configured provider/profile as a core chat backend for
    /// in-process presentation adapters such as the CLI.
    pub async fn backend(
        &self,
        profile_name: Option<&str>,
    ) -> Result<Arc<dyn ChatBackend>, ChatFailure> {
        let resolved = self
            .behaviors
            .resolve_chat_backend(profile_name)
            .await
            .map_err(|error| ChatFailure::from(self.backend_refusal(&error)))?;
        Ok(Arc::new(SamplingChatBackend(resolved.backend)))
    }

    pub async fn complete(
        &self,
        params: ChatCompletionParams,
    ) -> Result<ChatCompletionResult, koteli_protocol::ChatFailure> {
        self.run(params, None)
            .await
            .map(chat_response_from_core)
            .map_err(chat_failure_from_core)
    }

    pub async fn complete_stream(
        &self,
        request_id: u64,
        params: ChatCompletionParams,
        output: mpsc::Sender<ChatCompletionDelta>,
    ) -> Result<ChatCompletionResult, koteli_protocol::ChatFailure> {
        let started = match self.start_session(params).await {
            Ok(started) => started,
            Err(error) => return Err(session_error_to_failure(error)),
        };
        let (session_tx, mut session_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        let attach = self.attach_session(&started.session_id, 0, session_tx);
        let forward = async move {
            while let Some(delta) = session_rx.recv().await {
                if output
                    .send(ChatCompletionDelta {
                        request_id,
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        let (result, ()) = tokio::join!(attach, forward);
        result.map_err(session_error_to_failure)
    }

    /// Start provider execution in a daemon-owned task. The task is
    /// intentionally independent of all client connections.
    ///
    /// Automatic agent-loop continuations for a conversation that has been
    /// interrupted by any client are refused (returning a "conversation
    /// interrupted" failure), so the working agent stops at the session
    /// boundary instead of spawning further turns. A fresh user-initiated
    /// turn clears the interrupted marker and starts normally.
    pub async fn start_session(
        &self,
        params: ChatCompletionParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let conversation_id = params.request_context.conversation_id.clone();
        if continuation_blocked(
            &self.conversation_interrupted,
            conversation_id.as_deref(),
            params.request_context.automatic_continuation,
        )
        .await
        {
            return Err(ChatSessionError::Provider(
                koteli_protocol::ChatFailure::invalid("conversation interrupted"),
            ));
        }

        self.expire_sessions().await;
        let conversation_id = params.request_context.conversation_id.clone();
        let session = Arc::new(ChatSession::new(Uuid::now_v7().to_string(), params.clone()));
        self.sessions.lock().await.insert(
            session.id.clone(),
            SessionEntry {
                session: session.clone(),
                last_access: Instant::now(),
            },
        );
        if let Some(conversation_id) = conversation_id {
            self.conversation_sessions
                .lock()
                .await
                .insert(conversation_id, session.id.clone());
        }

        let service = self.clone();
        let session_id = session.id.clone();
        let session_for_task = session.clone();
        let handle = tokio::spawn(async move {
            let (core_tx, mut core_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
            let completion = service.run(params, Some(core_tx));
            let forward = async {
                while let Some(delta) = core_rx.recv().await {
                    session_for_task
                        .publish(chat_stream_delta_from_core(delta))
                        .await;
                }
            };
            let (result, ()) = tokio::join!(completion, forward);
            let terminal = result
                .map(chat_response_from_core)
                .map_err(chat_failure_from_core);
            session_for_task.finish(terminal).await;
        });
        session.store_task(handle).await;

        Ok(ChatSessionStartResult {
            session_id,
            next_cursor: 0,
            status: ChatSessionStatus::Running,
            joined_task: None,
        })
    }

    /// Run a full conversational agent turn inside the daemon.
    ///
    /// The turn owns tool execution against `params.root`: file writes, shell
    /// commands, and their transaction all happen here, not in the client. The
    /// returned session streams every step and survives the caller's exit.
    ///
    /// The client's `history` replaces the stored conversation, which then
    /// keeps the turn's end (ADR-0015's import, kept for one migration
    /// release).
    pub async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        self.start_agent_turn_from(params, IN_PROCESS).await
    }

    /// [`Self::start_agent_turn`] for the connection labelled `client`, which
    /// the turn's [`ChatAgentEvent::UserMessage`] names.
    pub async fn start_agent_turn_from(
        &self,
        mut params: ChatAgentStartParams,
        client: &str,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        self.remember_model(params.model.as_deref());
        if params.retry.is_none()
            && let Some(record) = self.stored_record(&params.conversation_id).await
        {
            unfinished::restore(&mut params.history, &record, &params.messages);
        }
        self.start_turn(params, TurnSource::Import, client).await
    }

    async fn start_turn(
        &self,
        params: ChatAgentStartParams,
        source: TurnSource,
        client: &str,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        // WHY first: a turn naming a skill there is none of is refused
        // before any model call, the router's included (ADR-0020).
        let skills = Arc::new(self.skills());
        let ran_skill = params
            .skill
            .as_deref()
            .map(|name| skills.run(name))
            .transpose()
            .map_err(ChatSessionError::NoSuchSkill)?;
        let role = turn_role(params.profile.as_deref(), &self.default_agent).map(str::to_owned);
        // WHY: with no agent named, the turn runs on koteli's own prompt and
        // tools, and the router decides which changes are delegated.
        let auto = role.is_none();
        // WHY the remembered model only in auto mode and only with no model
        // named: an agent profile may pin its own model, and a turn that
        // names one chose already (I-082 S9).
        let model = params.model.clone().or_else(|| {
            (auto && params.model_profile.is_none())
                .then(|| self.remembered_model())
                .flatten()
        });
        let mut resolved = match model.as_deref() {
            Some(model) => self
                .resolve_named_model(role.as_deref(), model)
                .await
                .map_err(|message| {
                    ChatSessionError::Provider(koteli_protocol::ChatFailure::invalid(message))
                })?,
            None => self
                .behaviors
                .resolve_chat_backend_for(
                    role.as_deref(),
                    params.model_profile.as_deref(),
                    params.reasoning_effort,
                )
                .await
                .map_err(|error| {
                    ChatSessionError::Provider(koteli_protocol::ChatFailure::from(
                        self.backend_refusal(&error),
                    ))
                })?,
        };
        resolved.context_window = super::models::smaller_window(
            resolved.context_window,
            self.said_context_window(
                model.as_deref(),
                params.model_profile.as_deref().or(role.as_deref()),
            )
            .await,
        );
        let invalid = |message: String| {
            ChatSessionError::Provider(koteli_protocol::ChatFailure::invalid(message))
        };
        let root =
            confined_turn_root(&self.workspace.project_root, &params.root).map_err(invalid)?;
        if let Some(retry) = &params.retry {
            validate_retry(params.history.len(), retry).map_err(invalid)?;
        }
        // WHY the turn's own tools are its whole grant, routed or not
        // (I-087 S1): `decide` took writing away from a `new_task` turn that
        // reached its model, so the model could only delegate even a
        // one-line fix (I-056 S5 built it so).
        let permissions = if auto {
            AUTO_PERMISSIONS
        } else {
            turn_permissions(resolved.permissions)
        };
        let workspace_permissions =
            auto_workspace_permissions(auto, self.workspace.shell_mode, permissions);
        let route = self.route_turn(&params, self.router).await;
        // The daemon caches fetched pages itself rather than per client, in
        // the directory it keeps for this project.
        let web_cache_dir = self
            .workspace
            .state
            .web_cache_dir(&self.workspace.project_root);
        let interactive =
            params
                .interactive_input
                .then_some(koteli_infrastructure::tools::InteractiveTurn {
                    inputs: self.interactive_inputs.clone(),
                    conversation_id: params.conversation_id.clone(),
                });
        // WHY in place unless `run_coding_task` is on (ADR-0025, I-098 S4):
        // its pipeline's workers read the turn's writes through pins, which
        // need the staged commit.
        let in_place = match (self.subagents.run_coding_task, self.workspace.shell_mode) {
            (true, _) => None,
            // WHY no snapshots: an OCI command's changes are known from its
            // copy, and the host runs none of the model's commands.
            (false, AgentShellMode::Oci) => {
                Some(crate::chat_tools::TurnInPlace { snapshots: None })
            }
            (false, _) => Some(crate::chat_tools::TurnInPlace {
                snapshots: (self.snapshots)
                    .for_root(&self.workspace.state, &self.workspace.project_root, &root)
                    .await,
            }),
        };
        // WHY the project root's store and staging directory for every
        // staged turn: the daemon recovers an interrupted commit at start
        // from that one place, wherever in the project the turn was rooted.
        let store_dir = if in_place.is_some() {
            None
        } else {
            Some(
                self.workspace
                    .state
                    .open_store_dir(&self.workspace.project_root)
                    .map_err(|error| invalid(error.to_string()))?,
            )
        };
        // Filled below, once the stored conversation is read under the lock
        // that starts the turn. WHY by the project's paths: a conversation's
        // turns may each run in another directory of the project.
        let seen = SeenFiles::under(
            crate::chat_tools::paths::root_prefix(&self.workspace.project_root, &root)
                .map_err(invalid)?,
        );
        let workspace = turn_workspace(
            &root.to_string_lossy(),
            workspace_permissions,
            self.workspace.shell_mode,
            self.workspace.sandbox.as_ref(),
            TurnBase {
                project_root: Some(self.workspace.project_root.clone()),
                store: ChatWorkspaceStore::Project,
                store_dir,
                staging_root: Some(self.workspace.project_root.clone()),
                pins: if in_place.is_some() {
                    None
                } else {
                    self.turn_pins(&root, &params.conversation_id)
                },
                // WHY the conversation id: it is the session `audit` and the
                // turn's own decisions (confirmations) name.
                audit: Some(
                    DecisionRecorder::new(self.events.bus())
                        .for_session(params.conversation_id.clone()),
                ),
                validation_commands: self.workspace.validation_commands.clone(),
                // WHY (I-087 D1): an auto turn's commands are each confirmed,
                // unless the session allowed them; a named agent's follow
                // its shell's risk check.
                confirm_each_command: auto,
                data_analyze: self
                    .extra_tools
                    .contains(&crate::chat_tools::ExtraTool::DataAnalyze),
                in_place,
                seen: seen.clone(),
            },
            Some(&web_cache_dir),
            interactive,
        )
        .map_err(|error| invalid(error.to_string()))?;
        // Reading the code graph is reading the project, so `read` grants it.
        // WHY only the ones `[tools] extra` names (I-098 A4): a default turn
        // is offered none; explorers keep all four (ADR-0024 Decision 1).
        let extra = &self.extra_tools;
        let offered = |tool: &Arc<dyn koteli_core::tool::Tool>| {
            let name = tool.def().name;
            extra.iter().any(|extra| extra.name() == name)
        };
        let workspace = if workspace_permissions.read {
            code_graph::turn_tools(&self.code_graph, &root, workspace.overlay().clone())
                .into_iter()
                .filter(offered)
                .fold(workspace, TurnWorkspace::with_tool)
        } else {
            workspace
        };
        // WHY the turn's own backend: the profile that answers the turn is
        // the one asked about the image, so a vision model needs no new key.
        let image_tool = image::turn_tool(
            workspace_permissions,
            workspace.overlay().clone(),
            resolved.backend.clone(),
        )
        .filter(offered);
        let create_tool = image::create_turn_tool(
            workspace_permissions,
            workspace.writer(),
            self.workspace.image_generation.as_ref(),
        );
        let command_tools = command_turn_tools(workspace.shell(), &self.workspace.command_tools);
        // WHY with `bash`, as command tools: a server is a program with the
        // user's permissions (ADR-0021 decision 4). The project's servers
        // that wait for approval are named only then too: a turn without
        // `bash` could not use one approved (I-097 S2).
        let (mcp_tools, pending_servers) =
            if workspace.shell().is_some() && !self.workspace.mcp.is_empty() {
                (
                    self.workspace.mcp.turn_tools().await,
                    pending_servers::note(&self.workspace.mcp.pending_names()),
                )
            } else {
                (Vec::new(), None)
            };
        // WHY with `read` and a world: the answer reads the project's
        // recorded history, and without a world there is none (I-079 S3).
        // WHY only with `run_coding_task` (I-098 A4): that history is what
        // delegated tasks record; a default turn's calls were answered with
        // an error or the chat turn that last wrote the file.
        let why_tool = match (&self.router_world, &self.task_ledger) {
            (Some(world), Some(tasks))
                if workspace_permissions.read && self.subagents.run_coding_task =>
            {
                Some(
                    Arc::new(world_why::WorldWhy::new(world.clone(), tasks.clone()))
                        as Arc<dyn koteli_core::tool::Tool>,
                )
            }
            _ => None,
        };
        // WHY with `write`: it changes a file every later session reads, as
        // a write changes the project (ADR-0019).
        let remember_tool = workspace_permissions.write.then(|| {
            Arc::new(remember::Remember::new(
                self.taught_memory(),
                params.conversation_id.clone(),
                workspace.ledger(),
            )) as Arc<dyn koteli_core::tool::Tool>
        });
        // WHY only when the model may load one, and with `read`: with no
        // skill the request is what it was, and loading is reading (ADR-0020).
        let offers_skills = workspace_permissions.read && skills.offered().next().is_some();
        let skill_tool = offers_skills.then(|| {
            Arc::new(skill::SkillTool::new(skills.clone())) as Arc<dyn koteli_core::tool::Tool>
        });
        let workspace = image_tool
            .into_iter()
            .chain(create_tool)
            .chain(command_tools)
            .chain(mcp_tools)
            .chain(why_tool)
            .chain(remember_tool)
            .chain(skill_tool)
            .fold(workspace, TurnWorkspace::with_tool);
        let delegated = coding_task::DelegatedWork::default();
        let progress = coding_task::ProgressSink::default();
        // WHY behind a key (ADR-0024 Decision 6): change agents replace it
        // in a default turn, and a user who relies on it keeps it.
        let offers_coding_task = self.subagents.run_coding_task;
        let delegation = self
            .coding_tasks
            .as_ref()
            .filter(|_| offers_coding_task)
            .and_then(|pipeline| {
                pipeline.tool_for_turn(coding_task::DelegatingTurn {
                    root: root.clone(),
                    permissions,
                    // WHY the role and not the request: `auto` names no profile
                    // a task could run on.
                    profile: role.clone(),
                    // WHY the turn's model: a model picked on a running daemon
                    // must answer the delegated work too, not only the chat
                    // (I-082 F21).
                    model: model.clone(),
                    // WHY only without a named model: the turn answered on the
                    // picked profile's model then, and so must its tasks
                    // (I-083 R1); a named model already won over the profile.
                    model_profile: model
                        .is_none()
                        .then(|| params.model_profile.clone())
                        .flatten(),
                    // WHY: a local model is slower and free per token, so its
                    // tasks get the longer limits (I-083 F31).
                    local_model: resolved.local,
                    overlay: workspace.overlay().clone(),
                    delegated: delegated.clone(),
                    progress: progress.clone(),
                    session: params.conversation_id.clone(),
                })
            });
        // WHY with the delegation tool's authority: a check runs the
        // project's build scripts and tests, as a delegated change's
        // validation does (I-085 D2).
        let checks_tool = match (&self.project_checks, &self.workspace.task_repository_root) {
            // WHY the turn's own executor in place: the checks run where its
            // `bash` runs, in the project with its own build output or in
            // the container, so a check after the model's own build is warm
            // (ADR-0025 Decision 5); its paths are the turn root's.
            (Some((_, config)), Some(_)) if workspace.writes_in_place() => {
                workspace.shell().and_then(|shell| {
                    let checker: Arc<dyn koteli_core::validation::ProjectCheck> = Arc::new(
                        InPlaceProjectCheck::new(config.clone(), shell.clone(), root.clone()),
                    );
                    run_checks::turn_tool(
                        &checker,
                        permissions,
                        &root,
                        &root,
                        workspace.overlay().clone(),
                    )
                })
            }
            (Some((Some(checker), _)), Some(repository)) => run_checks::turn_tool(
                checker,
                permissions,
                repository,
                &root,
                workspace.overlay().clone(),
            ),
            _ => None,
        };
        // WHY `explore` wherever the turn reads and `change` where its own
        // workspace writes and runs commands: an agent works with the turn's
        // tools, an explorer's reading and a change agent's held to its
        // part's files (ADR-0024 Decision 5).
        let explore_tools = workspace_permissions.read.then(|| {
            let mut tools = workspace.part_tools().reading();
            tools.extend(code_graph::turn_tools(
                &self.code_graph,
                &root,
                workspace.overlay().clone(),
            ));
            tools
        });
        let change_tools =
            (workspace_permissions.write && workspace.shell().is_some()).then(|| {
                subagents::ChangeTools {
                    parts: workspace.part_tools(),
                    checks: checks_tool.clone(),
                    coupling: self.behaviors.clone(),
                    coupling_prefix: self.workspace.task_repository_root.as_ref().and_then(
                        |repository| crate::chat_tools::paths::root_prefix(repository, &root).ok(),
                    ),
                    code_graph: self.code_graph.clone(),
                    graph_prefix: crate::chat_tools::paths::root_prefix(
                        self.code_graph.root(),
                        &root,
                    )
                    .ok(),
                }
            });
        // WHY one per turn: the root's usage counts what its agents spent
        // (I-091 S6).
        let tool_spend = Arc::new(koteli_core::tool_loop::ToolSpend::default());
        let agent_tool = (explore_tools.is_some() || change_tools.is_some()).then(|| {
            Arc::new(subagents::AgentTool {
                backend: subagents::guided_backend(
                    resolved.backend.clone(),
                    instructions::project_instructions(&self.workspace.project_root)
                        .into_iter()
                        .chain(self.taught_memory().guidance())
                        .collect(),
                ),
                explore: explore_tools,
                change: change_tools,
                // WHY one at a time on a local model: it answers one request
                // at a time, and agents waiting on it would only time out
                // (ADR-0024 Decision 5).
                at_once: Arc::new(tokio::sync::Semaphore::new(
                    if resolved.local {
                        self.subagents.local_at_once
                    } else {
                        subagents::REMOTE_AT_ONCE
                    }
                    .max(1),
                )),
                progress: progress.clone(),
                max_turns: koteli_core::chat::ChatConfig::default().max_turns,
                context_window: resolved.context_window,
                spend: tool_spend.clone(),
                usage: self.usage.clone(),
                model: resolved.model.clone(),
                running: subagents::RunningChanges::default(),
            }) as Arc<dyn koteli_core::tool::Tool>
        });
        let workspace = checks_tool
            .into_iter()
            .chain(agent_tool)
            .fold(workspace, TurnWorkspace::with_tool);
        // WHY: generated before the tools are sealed, so the turn's undo
        // record carries the id the client will name it by.
        let session_id = Uuid::now_v7().to_string();
        let delegated_flag = delegated.clone();
        // WHY last: every tool the turn has is composed by now, so each one
        // `DEFERRED_TURN_TOOLS` names is held back and named once (I-103 S2).
        let tools = match delegation {
            Some(tool) => workspace.with_tool(tool),
            None => workspace,
        }
        .deferring()
        .into_runtime_with_undo(UndoTarget {
            store: self.undo.clone(),
            conversation_id: params.conversation_id.clone(),
            turn_id: session_id.clone(),
            root: root.clone(),
            delegated: Box::new(move || delegated_flag.committed()),
        });
        let prompt = match resolved.prompt {
            None if auto => Some(AUTO_PROMPT.to_owned()),
            prompt => prompt,
        };
        let config = agent::turn_config(
            &params,
            prompt,
            resolved.context_window,
            self.workspace.auto_compact_threshold,
        );
        let history = agent::TurnHistory {
            messages: params
                .history
                .iter()
                .cloned()
                .map(chat_message_to_core)
                .collect(),
            conversation_id: params.conversation_id.clone(),
            previous_manifest: params.previous_manifest.clone(),
        };
        let note = unfinished::note(&params.history);
        let input = match params.retry.clone() {
            Some(mut retry) => {
                // WHY not for a checkpoint: it continues the very request
                // that has no answer.
                if !retry.prepared.is_empty() {
                    retry.prepared.splice(..0, note);
                }
                agent::AgentTurnInput::Retry(failed_turn_to_core(retry))
            }
            None => agent::AgentTurnInput::Fresh(
                note.into_iter()
                    .chain(params.messages.iter().cloned())
                    .map(chat_message_to_core)
                    .collect(),
            ),
        };
        let model = resolved.model.clone();
        let routing = route
            .as_ref()
            .map(|route| koteli_core::tool::ChatMessage::untrusted_user(route.line(), "router"));
        let context = self.turn_context(&params).await;
        let mut pre_allowed = params.allow_destructive;
        let mut prepared = agent::PreparedAgentTurn::new_guided(
            resolved.backend,
            tools,
            config,
            history,
            input,
            instructions::project_instructions(&self.workspace.project_root)
                .into_iter()
                // WHY after the instructions: what the user taught ranks
                // below them, and above the turn's routing note (ADR-0019).
                .chain(self.taught_memory().guidance())
                // WHY after memory: what to load is reference data, below
                // what the user taught (ADR-0020).
                .chain(offers_skills.then(|| skills.catalog()).flatten())
                // WHY beside the catalog: which servers wait is reference
                // data too (I-097 S2).
                .chain(pending_servers)
                // WHY last of the guidance before routing: the skill the user
                // ran is this request's own instruction (ADR-0020).
                .chain(ran_skill)
                .chain(routing)
                .chain(context)
                .collect(),
        )
        .with_delegated_work(delegated)
        .with_progress_sink(progress)
        .with_tool_spend(tool_spend)
        .with_usage(self.usage.clone(), model)
        .ephemeral(
            route
                .as_ref()
                .is_some_and(|route| route.scope == crate::router::Scope::Ephemeral),
        );

        self.expire_sessions().await;
        let session = Arc::new(
            ChatSession::new(session_id, agent_turn_request(&params)).announcing(TurnAnnouncer {
                events: self.events.clone(),
                session: params.conversation_id.clone(),
                turn_times: self.turn_times.clone(),
            }),
        );
        {
            // WHY: a client can lose sight of its turn — a dropped connection
            // looks like a failure — while the daemon runs it on. A second
            // turn for the conversation would then run the same prompt again,
            // concurrently, against the same workspace.
            // INVARIANT: checked and bound under one lock, so two starts for
            // one conversation cannot both find it idle.
            let mut bindings = self.conversation_sessions.lock().await;
            if let Some(current) = bindings.get(&params.conversation_id)
                && self.agent_turn_running(current).await
            {
                let current = current.clone();
                // WHY released first: joining a task binds no turn, and the
                // runtime calls must not run under the binding lock.
                drop(bindings);
                // WHY no task for a retry: it replays the stored turn, not a
                // message for the turn's delegated work.
                let joined = match &params.retry {
                    Some(_) => None,
                    None => {
                        self.inject(&params.conversation_id, &params.messages, &current)
                            .await?
                    }
                };
                return joined.ok_or(ChatSessionError::TurnInProgress);
            }
            // INVARIANT: recorded under the same lock, so the stored
            // conversation says `running` exactly while a turn is bound.
            let recording = self.begin_recording(&params, &session.id, source).await?;
            seen.restore(recording.seen_files);
            for message in &params.messages {
                if let Some((path, text)) =
                    attached_file(message.source.as_deref(), &message.content)
                {
                    seen.read(Path::new(path), text.as_bytes());
                }
            }
            if recording.destructive_allowed && !params.allow_destructive {
                prepared = prepared.allowing_destructive();
                pre_allowed = true;
            }
            prepared = prepared
                .with_recorder(recording.recorder)
                .with_seen_files(seen)
                .with_unattended(
                    self.unattended.effective(recording.unattended),
                    self.unattended.clone(),
                )
                .with_parked_gates(
                    self.coding_tasks
                        .as_ref()
                        .map(CodingTaskPipeline::approvals),
                );
            self.sessions.lock().await.insert(
                session.id.clone(),
                SessionEntry {
                    session: session.clone(),
                    last_access: Instant::now(),
                },
            );
            bindings.insert(params.conversation_id.clone(), session.id.clone());
        }
        // WHY: published before the turn's task is spawned, so its end can
        // never precede its start on the bus.
        let started = Event::ChatTurnStarted {
            session: params.conversation_id.clone(),
            turn_id: session.id.clone(),
        };
        if let Err(error) = self.events.publish(started).await {
            warn!(turn = %session.id, %error, "could not announce the chat turn's start");
        }
        // WHY recorded once here: with `allow_destructive`, or a session that
        // keeps an earlier "allow for this session", the turn's destructive
        // calls run unasked, so no confirmation records them.
        if pre_allowed {
            use koteli_shared::event::{
                DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
            };
            session
                .announce_decision(SecurityDecision::new(
                    DecisionOutcome::Allowed,
                    DecisionPoint::Confirmation,
                    DecidedBy::Human,
                    "destructive tools",
                    DecisionAction::PreAllow,
                ))
                .await;
        }
        self.conversation_interrupted
            .lock()
            .await
            .remove(&params.conversation_id);

        // WHY first, before the turn's task exists: every client on the
        // conversation shows what was asked, and by which client, before
        // anything the turn does (ADR-0015 Decision 5).
        let asked = match &params.retry {
            Some(retry) => retry.prepared.clone(),
            None => params.messages.clone(),
        };
        session
            .publish_event(ChatAgentEvent::UserMessage {
                messages: asked,
                by_client: client.to_owned(),
            })
            .await;
        let session_id = session.id.clone();
        let pending = self.pending_confirmations.clone();
        let session_for_task = session.clone();
        let timings = unattended::PromptTimings {
            attached: agent::CONFIRMATION_TIMEOUT,
            unattended: self.unattended.settings().unattended_wait,
        };
        // WHY only a task's route: an answer's route says nothing the reply
        // does not, and a notice per turn would crowd the conversation. A
        // task with no targets is left out too: its line is advice to the
        // model, which finds the files, and a delegation shows its task.
        let notice = route
            .filter(crate::router::Route::is_targeted_task)
            .map(|route| {
                (
                    self.notice_board(),
                    params.conversation_id.clone(),
                    route.line(),
                )
            });
        session.store_stop(prepared.stop_handle());
        session.store_progress(prepared.progress_handle());
        session.store_inbox(prepared.inbox_handle());
        let handle = tokio::spawn(async move {
            let ended = agent::run_turn(prepared, session_for_task, pending, timings).await;
            // WHY after the turn: the notice follows the turn it routed in
            // the conversation, where the user reads why it went as it did.
            if let Some((board, conversation, line)) = notice {
                board.post(&conversation, line).await;
            }
            ended
        });
        session.store_task(handle).await;

        Ok(ChatSessionStartResult {
            session_id,
            next_cursor: 0,
            status: ChatSessionStatus::Running,
            joined_task: None,
        })
    }

    /// Answer one confirmation request parked by a running agent turn.
    pub async fn confirm_agent_tool(
        &self,
        params: ChatAgentConfirmParams,
    ) -> ChatAgentConfirmResult {
        self.confirm_agent_tool_from(params, IN_PROCESS).await
    }

    /// [`Self::confirm_agent_tool`] for the connection labelled `client`;
    /// a delivered answer is published as [`ChatAgentEvent::PromptResolved`]
    /// so every other client closes the prompt.
    pub async fn confirm_agent_tool_from(
        &self,
        params: ChatAgentConfirmParams,
        client: &str,
    ) -> ChatAgentConfirmResult {
        let session = self.session(&params.session_id).await.ok();
        // WHY read before answering: the answer lets the turn move on, and
        // the turn then forgets what it waited for.
        let name = session
            .as_ref()
            .and_then(|session| session.awaiting())
            .unwrap_or_default();
        let (id, answer) = (params.confirmation_id.clone(), params.action.clone());
        let result = agent::confirm(&self.pending_confirmations, params).await;
        if result.delivered
            && let Some(session) = session
        {
            // WHY here, not at the tool's result: a delegation's tool runs
            // the whole delegation, and the list would go on saying the
            // answered prompt waits (seen live in I-045 S6).
            session.announce_awaiting(None).await;
            session
                .publish_event(ChatAgentEvent::PromptResolved {
                    id,
                    name,
                    answer: Some(answer),
                    by_client: Some(client.to_owned()),
                })
                .await;
        }
        result
    }

    /// Deliver one line of input to a live interactive `bash` call. Returns
    /// whether the call was still registered and waiting for it. The line is
    /// typed into the command's terminal; nothing about it is stored.
    pub async fn input_agent_tool(&self, params: ChatAgentInputParams) -> ChatAgentInputResult {
        ChatAgentInputResult {
            delivered: self.interactive_inputs.send(
                &params.conversation_id,
                &params.call_id,
                &params.input,
            ),
        }
    }

    /// Take back the file changes of the conversation's turn `session_id`,
    /// which must be its newest turn that left any. Refused while a turn
    /// runs in the conversation.
    pub async fn undo_agent_turn(
        &self,
        params: ChatAgentUndoParams,
    ) -> Result<ChatAgentUndoResult, ChatUndoError> {
        // INVARIANT: held across the undo, so no turn starts in the
        // conversation while its files are taken back.
        let bindings = self.conversation_sessions.lock().await;
        if let Some(current) = bindings.get(&params.conversation_id)
            && self.agent_turn_running(current).await
        {
            return Err(ChatUndoError::TurnInProgress);
        }
        // WHY the working tree unless `run_coding_task` is on: turns then
        // write in place and keep no store (ADR-0025 Decision 2, I-098 S7);
        // a staged turn's undo commits through the project's store and
        // staging root, as its own commit did, since start-up recovery
        // reads only those.
        let in_place = !self.subagents.run_coding_task;
        let outcome = self
            .undo
            .undo_with_base(&params.conversation_id, &params.session_id, |root| {
                if in_place {
                    return Ok(crate::chat_undo::UndoBase {
                        working_tree: true,
                        ..crate::chat_undo::UndoBase::default()
                    });
                }
                Ok(crate::chat_undo::UndoBase {
                    pins: self.turn_pins(root, &params.conversation_id),
                    store_dir: Some(
                        self.workspace
                            .state
                            .open_store_dir(&self.workspace.project_root)
                            .map_err(|error| error.to_string())?,
                    ),
                    staging_root: Some(self.workspace.project_root.clone()),
                    working_tree: false,
                })
            })
            .await?;
        // WHY under the same lock: the conversation must lose the turn
        // before another can start on it. WHY not fatal: the files are back
        // already; a client whose copy differs imports it on its next turn.
        let conversation_trimmed_to = if session_store::valid_id(&params.conversation_id) {
            let store = self.conversations.clone();
            let (id, turn) = (params.conversation_id.clone(), params.session_id.clone());
            match session_api::blocking(move || store.undo_turn(&id, &turn)).await {
                Ok(cut) => cut,
                Err(SessionError::NotFound(_)) => None,
                Err(error) => {
                    warn!(conversation = %params.conversation_id, %error, "could not take the undone turn out of the stored conversation");
                    None
                }
            }
        } else {
            None
        };
        drop(bindings);
        Ok(ChatAgentUndoResult {
            reverted: outcome.reverted,
            delegated_kept: outcome.delegated_kept,
            conversation_trimmed_to,
            not_taken_back: outcome.not_taken_back,
        })
    }

    /// Replay deltas from `cursor`, follow live updates, then return the same
    /// terminal result to every attached client.
    pub async fn attach_session(
        &self,
        session_id: &str,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        self.attach_session_accepting(session_id, cursor, output, &[])
            .await
    }

    /// [`Self::attach_session`], sending the newer events named in
    /// `accepted` (`chat_session.attach`'s `events`).
    pub async fn attach_session_accepting(
        &self,
        session_id: &str,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
        accepted: &[String],
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        let session = self.session(session_id).await?;
        session.attach_accepting(cursor, output, accepted).await
    }

    /// Return retained session state without consuming its stream.
    pub async fn get_session(
        &self,
        session_id: &str,
    ) -> Result<ChatSessionResult, ChatSessionError> {
        let session = self.session(session_id).await?;
        let snapshot = session.snapshot().await;
        let (result, failure) = match snapshot.terminal {
            Some(Ok(result)) => (Some(result), None),
            Some(Err(failure)) => (None, Some(failure)),
            None => (None, None),
        };
        Ok(ChatSessionResult {
            session_id: session.id.clone(),
            status: snapshot.status,
            next_cursor: snapshot.next_cursor,
            oldest_cursor: snapshot.oldest_cursor,
            result,
            failure,
        })
    }

    /// Resolve the newest provider stream associated with one persisted
    /// conversation. Bindings are replaced atomically when the tool loop
    /// starts its next provider request.
    pub async fn resolve_session(
        &self,
        conversation_id: &str,
    ) -> Result<ChatSessionResolveResult, ChatSessionError> {
        let session_id = self
            .conversation_sessions
            .lock()
            .await
            .get(conversation_id)
            .cloned()
            .ok_or(ChatSessionError::NotFound)?;
        let interrupted = self
            .conversation_interrupted
            .lock()
            .await
            .contains(conversation_id);
        let session = self.session(&session_id).await?;
        let snapshot = session.snapshot().await;
        Ok(ChatSessionResolveResult {
            conversation_id: conversation_id.to_owned(),
            session_id: session.id.clone(),
            status: snapshot.status,
            next_cursor: snapshot.next_cursor,
            oldest_cursor: snapshot.oldest_cursor,
            request: session.request.clone(),
            interrupted,
            elapsed_ms: u64::try_from(snapshot.elapsed.as_millis()).ok(),
        })
    }

    pub async fn cancel_session(
        &self,
        conversation_id: &str,
    ) -> Result<ChatSessionCancelledResult, ChatSessionError> {
        let session_id = match self
            .conversation_sessions
            .lock()
            .await
            .get(conversation_id)
            .cloned()
        {
            Some(id) => id,
            None => return Ok(ChatSessionCancelledResult { cancelled: false }),
        };
        // An interrupt of a known conversation always arms the conversation
        // interrupt marker, even if no daemon session is currently running
        // (e.g. the authoring loop is between turns). This guarantees any
        // automatic agent-loop continuation is refused at the next session
        // boundary regardless of timing. A fresh user turn clears the marker.
        self.conversation_interrupted
            .lock()
            .await
            .insert(conversation_id.to_owned());
        let session = match self.session(&session_id).await {
            Ok(session) => session,
            Err(ChatSessionError::NotFound) => {
                return Ok(ChatSessionCancelledResult { cancelled: false });
            }
            Err(error) => return Err(error),
        };
        let cancelled = session.interrupt().await;
        // Interrupting aborts the turn's task before it can clean up after
        // itself, so its parked questions are dropped here instead.
        agent::forget_session(&self.pending_confirmations, &session_id).await;
        // Nor does it store its end: the conversation keeps the history
        // before the turn and the turn as a replay.
        if cancelled {
            self.settle_cancelled(conversation_id).await;
        }
        Ok(ChatSessionCancelledResult { cancelled })
    }

    async fn run(
        &self,
        params: ChatCompletionParams,
        stream: Option<mpsc::Sender<ChatStreamDelta>>,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut params = chat_request_to_core(params);
        // WHY: a client compacts through this profile, which `agents.toml`
        // need not have; the model turns run on answers then (T-506).
        let own_model = params.profile_name.as_deref() == Some(COMPACTOR_PROFILE)
            && !self.behaviors.profiles().contains_key(COMPACTOR_PROFILE);
        let resolved = match self.remembered_model().filter(|_| own_model) {
            Some(model) => self
                .resolve_named_model(None, &model)
                .await
                .map_err(ChatFailure::invalid)?,
            None => self
                .behaviors
                .resolve_chat_backend(params.profile_name.as_deref().filter(|_| !own_model))
                .await
                .map_err(|error| ChatFailure::from(self.backend_refusal(&error)))?,
        };
        let system_prompt =
            effective_system_prompt(resolved.prompt.as_deref(), params.system_prompt.as_deref());
        params.request_context.context_window = resolved.context_window;
        let backend = SamplingChatBackend(resolved.backend);

        match stream {
            Some(stream) => {
                backend
                    .chat_with_context_stream(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                        stream,
                    )
                    .await
            }
            None => {
                backend
                    .chat_with_context(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                    )
                    .await
            }
        }
    }

    /// Stop every running turn because the daemon stops (I-092, D34): each
    /// agent turn keeps its work and stores itself `interrupted`, all within
    /// one [`session::TURN_STOP_GRACE`]; returns how many were running.
    pub async fn stop_running_turns(&self) -> usize {
        let running: Vec<Arc<ChatSession>> = self
            .sessions
            .lock()
            .await
            .values()
            .map(|entry| entry.session.clone())
            .filter(|session| session.status() == ChatSessionStatus::Running)
            .collect();
        let count = running.len();
        let mut stopping = tokio::task::JoinSet::new();
        for session in running {
            stopping.spawn(async move { session.stop_for_shutdown().await });
        }
        while let Some(joined) = stopping.join_next().await {
            if let Err(error) = joined {
                warn!(%error, "stopping a turn for the daemon's stop failed");
            }
        }
        count
    }

    /// Whether `session_id` is an agent turn that has not finished.
    async fn agent_turn_running(&self, session_id: &str) -> bool {
        let Ok(session) = self.session(session_id).await else {
            return false;
        };
        session.request.request_context.purpose == koteli_protocol::CHAT_AGENT_PURPOSE
            && session.status() == ChatSessionStatus::Running
    }

    async fn session(&self, session_id: &str) -> Result<Arc<ChatSession>, ChatSessionError> {
        let mut sessions = self.sessions.lock().await;
        expire_session_entries(&mut sessions);
        let Some(entry) = sessions.get_mut(session_id) else {
            return Err(ChatSessionError::NotFound);
        };
        entry.last_access = Instant::now();
        Ok(entry.session.clone())
    }

    async fn expire_sessions(&self) {
        let mut sessions = self.sessions.lock().await;
        expire_session_entries(&mut sessions);
    }
}

const CHAT_SESSION_TTL: Duration = Duration::from_secs(15 * 60);

/// Returns true when a `start_session` request is an automatic agent-loop
/// continuation that must be refused because the conversation was interrupted
/// by any client. A fresh (non-continuation) user turn clears the marker so
/// the user can resume.
async fn continuation_blocked(
    interrupted: &Mutex<HashSet<String>>,
    conversation_id: Option<&str>,
    automatic_continuation: bool,
) -> bool {
    if automatic_continuation {
        match conversation_id {
            Some(id) => interrupted.lock().await.contains(id),
            None => false,
        }
    } else if let Some(id) = conversation_id {
        interrupted.lock().await.remove(id);
        false
    } else {
        false
    }
}

fn expire_session_entries(sessions: &mut HashMap<String, SessionEntry>) {
    let now = Instant::now();
    sessions.retain(|_, entry| {
        entry.session.status() == ChatSessionStatus::Running
            || now.duration_since(entry.last_access) < CHAT_SESSION_TTL
    });
}

fn session_error_to_failure(error: ChatSessionError) -> koteli_protocol::ChatFailure {
    match error {
        ChatSessionError::Provider(failure) => failure,
        error => koteli_protocol::ChatFailure::invalid(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I-086 D3: only dot-entries leave a project empty; a root that cannot
    /// be read is not taken for an empty one.
    #[test]
    fn a_project_is_empty_when_its_root_holds_only_dot_entries() {
        use crate::router::ProjectState;
        let root = tempfile::tempdir().unwrap();
        assert_eq!(project_state(root.path()), ProjectState::Empty, "nothing");

        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::create_dir(root.path().join(".koteli")).unwrap();
        std::fs::write(root.path().join(".gitignore"), "target\n").unwrap();
        assert_eq!(
            project_state(root.path()),
            ProjectState::Empty,
            "dot-entries only"
        );

        std::fs::write(root.path().join("README.md"), "# tool\n").unwrap();
        assert_eq!(project_state(root.path()), ProjectState::NotEmpty, "a file");

        let with_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(with_dir.path().join("src")).unwrap();
        assert_eq!(
            project_state(with_dir.path()),
            ProjectState::NotEmpty,
            "a directory"
        );

        assert_eq!(
            project_state(&root.path().join("missing")),
            ProjectState::NotEmpty,
            "an unreadable root"
        );
    }

    #[test]
    fn a_turn_runs_auto_unless_it_or_the_daemon_names_an_agent() {
        use koteli_protocol::AUTO_AGENT;
        assert_eq!(turn_role(None, AUTO_AGENT), None);
        assert_eq!(turn_role(Some(AUTO_AGENT), "build"), None);
        assert_eq!(turn_role(None, "build"), Some("build"));
        assert_eq!(turn_role(Some("planner"), AUTO_AGENT), Some("planner"));
    }

    #[test]
    fn an_auto_turn_reads_writes_runs_commands_and_delegates() {
        // WHY the whole set (I-087 S1): the root makes a change itself.
        assert_eq!(
            AUTO_PERMISSIONS,
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            }
        );
        assert!(
            crate::chat_tools::coding_task::delegation_granted(AUTO_PERMISSIONS),
            "auto mode cannot delegate"
        );
    }

    #[test]
    fn an_auto_turn_on_a_daemon_whose_shell_is_off_opens_without_bash_only() {
        let own = auto_workspace_permissions(true, AgentShellMode::Disabled, AUTO_PERMISSIONS);
        assert_eq!(
            own,
            ToolPermissions {
                bash: false,
                ..AUTO_PERMISSIONS
            }
        );
        for mode in [AgentShellMode::Host, AgentShellMode::Oci] {
            assert_eq!(
                auto_workspace_permissions(true, mode, AUTO_PERMISSIONS),
                AUTO_PERMISSIONS,
                "{mode:?}"
            );
        }
        // WHY: a profile that grants `bash` with the shell off still fails
        // to open, as it did, so the operator sees the conflict.
        assert_eq!(
            auto_workspace_permissions(false, AgentShellMode::Disabled, AUTO_PERMISSIONS),
            AUTO_PERMISSIONS
        );
    }

    #[test]
    fn the_auto_prompt_no_longer_hands_every_change_off() {
        // WHY: the model was told both to delegate every change and to make
        // small edits itself (I-087, F3).
        assert!(!AUTO_PROMPT.contains("cannot edit"), "{AUTO_PROMPT}");
        assert!(
            AUTO_PROMPT.contains("Make changes yourself"),
            "{AUTO_PROMPT}"
        );
    }

    /// I-103 S11: told "To check, build, or test the project, call run_checks
    /// or run the command, and answer with what it found", P12 ran 7–24
    /// `bash` checks a run, without it 3–8; the turn still runs commands when
    /// it needs them.
    #[test]
    fn the_auto_prompt_does_not_push_a_turn_to_check() {
        assert!(
            !AUTO_PROMPT.contains("To check, build, or test"),
            "{AUTO_PROMPT}"
        );
        assert!(
            !AUTO_PROMPT.contains("answer with what it found"),
            "{AUTO_PROMPT}"
        );
        assert!(
            AUTO_PROMPT.contains("run commands when you need them"),
            "{AUTO_PROMPT}"
        );
    }

    /// I-103 S17: every request carries the prompt, and a turn loads the
    /// `agent` tool only to use it, so the prompt says when to and leaves how
    /// to the tool's definition.
    #[test]
    fn the_auto_prompt_spends_one_sentence_on_agents() {
        let about_agents: Vec<&str> = AUTO_PROMPT
            .split_inclusive(". ")
            .filter(|sentence| sentence.contains("agent"))
            .collect();
        assert_eq!(about_agents.len(), 1, "{about_agents:?}");
        assert!(
            about_agents[0].contains("the user asks") && about_agents[0].contains("load"),
            "{about_agents:?}"
        );
        // WHY a size: pi's whole system prompt is about 1,000 characters,
        // its tools' guidelines included. With the last sentence (S20) P1's
        // first request is 1,428 tokens, 11 under pi's.
        assert!(AUTO_PROMPT.len() <= 450, "{}", AUTO_PROMPT.len());
        // What the prompt said of using agents, the definition says.
        let tool = crate::chat_tools::agent::definition(crate::chat_tools::agent::AgentKinds {
            explore: true,
            change: true,
        })
        .description;
        for said in [
            "answer from it",
            "from your `prompt` alone, not from this conversation",
            "only when the user asks for agents or when a change has parts that can be made apart",
            "make a small change, or a change of one part, yourself",
        ] {
            assert!(tool.contains(said), "{said:?} is not in {tool}");
        }
    }

    /// I-103 S20: every token of an answer is waited for, and a prompt that
    /// asked for short ones alone, as pi's does, got incomplete ones.
    #[test]
    fn the_auto_prompt_asks_for_short_and_whole_answers() {
        assert!(
            AUTO_PROMPT.contains(
                "Keep your final answer short, but leave out nothing that was asked for."
            ),
            "{AUTO_PROMPT}"
        );
    }

    /// I-103 S9: the prompt and the `agent` tool both send reading to an
    /// explorer only when it would not fit beside the turn (ADR-0024), not
    /// for any question that needs many files read: on P27 an explorer read
    /// for about 300 s and the turn then read the same code again.
    #[test]
    fn reading_goes_to_an_explorer_only_when_it_would_not_fit() {
        let tool = crate::chat_tools::agent::definition(crate::chat_tools::agent::AgentKinds {
            explore: true,
            change: true,
        })
        .description;
        for text in [AUTO_PROMPT, tool.as_str()] {
            assert!(!text.contains("many files read"), "{text}");
            assert!(
                text.contains("more read than fits in your context"),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn continuation_blocked_refuses_interrupted_conversation() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-1"), true).await;
        assert!(blocked);
    }

    #[tokio::test]
    async fn continuation_not_blocked_for_untouched_conversation() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-2"), true).await;
        assert!(!blocked);
    }

    #[tokio::test]
    async fn fresh_user_turn_clears_interrupted_marker() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-1"), false).await;
        assert!(!blocked);
        let remaining = interrupted.lock().await.clone();
        assert!(!remaining.contains("conv-1"));
    }

    #[tokio::test]
    async fn continuation_without_conversation_id_is_never_blocked() {
        let interrupted: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let blocked = continuation_blocked(&interrupted, None, true).await;
        assert!(!blocked);
    }

    #[test]
    fn a_turn_without_a_profile_may_write_but_never_shells_out() {
        let fallback = turn_permissions(None);

        assert!(fallback.read);
        assert!(fallback.write, "interactive chat edits files");
        assert!(fallback.web);
        assert!(
            !fallback.bash,
            "shell is unbounded by confirmation, so it needs a named profile"
        );
    }

    #[test]
    fn a_turn_root_must_stay_inside_the_project() {
        let base = tempfile::tempdir().unwrap();
        let project = base.path().join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(base.path().join("elsewhere")).unwrap();
        std::fs::write(project.join("README.md"), "readme").unwrap();
        let canonical = std::fs::canonicalize(&project).unwrap();
        let text = |path: &Path| path.to_string_lossy().into_owned();

        let accepted = [
            (text(&project), canonical.clone()),
            (text(&project.join("src")), canonical.join("src")),
            // Relative roots resolve against the project, not the daemon's cwd.
            ("src".to_owned(), canonical.join("src")),
            (".".to_owned(), canonical.clone()),
        ];
        for (requested, expected) in accepted {
            assert_eq!(
                confined_turn_root(&project, &requested).as_deref(),
                Ok(expected.as_path()),
                "{requested} must be accepted"
            );
        }

        let refused = [
            text(&base.path().join("elsewhere")),
            // `..` cannot step out once both sides are canonical.
            text(&project.join("..").join("elsewhere")),
            "../elsewhere".to_owned(),
            text(&project.join("missing")),
            // Inside the project but not a directory.
            text(&project.join("README.md")),
        ];
        for requested in refused {
            assert!(
                confined_turn_root(&project, &requested).is_err(),
                "{requested} must be refused"
            );
        }
    }

    /// I-105 S1: a client in a project no daemon serves reaches another
    /// project's, whose refusal is all its user sees.
    #[test]
    fn a_turn_from_another_project_is_told_to_start_a_daemon_there() {
        let base = tempfile::tempdir().unwrap();
        let [served, other] = ["served", "other"].map(|name| {
            let folder = base.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::canonicalize(folder).unwrap()
        });

        let refusal = confined_turn_root(&served, &other.to_string_lossy()).unwrap_err();

        assert_eq!(
            refusal,
            format!(
                "this daemon serves {}, and {} is not in it: start `kotelid` in that folder too",
                served.display(),
                other.display()
            )
        );
    }

    pub(super) fn start_params(root: &Path) -> ChatAgentStartParams {
        ChatAgentStartParams {
            skill: None,
            conversation_id: "conversation".into(),
            root: root.to_string_lossy().into_owned(),
            history: Vec::new(),
            messages: vec![koteli_protocol::ChatMessage::user("hello")],
            retry: None,
            previous_manifest: None,
            profile: None,
            model_profile: None,
            model: None,
            reasoning_effort: None,
            system_prompt: None,
            allow_destructive: false,
            interactive_input: false,
            unattended: None,
        }
    }

    #[test]
    fn turn_config_warns_at_the_configured_compaction_threshold() {
        let params = start_params(Path::new("."));
        let configured = agent::turn_config(&params, None, Some(1_000), 60);
        assert_eq!(configured.auto_compact_threshold, 60);
        assert_eq!(configured.context_window, Some(1_000));

        let default = agent::turn_config(&params, None, None, 80);
        assert_ne!(
            default.auto_compact_threshold,
            configured.auto_compact_threshold
        );
    }

    /// A turn opens with the messages that started it and the client that
    /// sent them; an answer delivered by one client is published for the
    /// others (ADR-0015 Decision 5).
    #[tokio::test]
    async fn the_stream_names_who_asked_and_who_answered() {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();

        let started = chat
            .start_agent_turn_from(start_params(project.path()), "client-7")
            .await
            .unwrap();
        let (output, mut deltas) = mpsc::channel(256);
        chat.attach_session_accepting(&started.session_id, 0, output, &["user_message".into()])
            .await
            .unwrap();
        let first = deltas.recv().await.unwrap();
        assert_eq!(first.cursor, 0);
        match first.event.as_deref() {
            Some(ChatAgentEvent::UserMessage {
                messages,
                by_client,
            }) => {
                assert_eq!(by_client, "client-7");
                assert_eq!(messages[0].content, "hello");
            }
            other => panic!("the turn must open with its message, got {other:?}"),
        }

        // A prompt parked on a running turn, answered by one client.
        let waiting = Arc::new(ChatSession::new(
            "waiting-turn".into(),
            agent_turn_request(&start_params(project.path())),
        ));
        chat.sessions.lock().await.insert(
            waiting.id.clone(),
            SessionEntry {
                session: waiting.clone(),
                last_access: Instant::now(),
            },
        );
        waiting.announce_awaiting(Some("write_file".into())).await;
        let (parked, answered) = tokio::sync::oneshot::channel();
        chat.pending_confirmations
            .lock()
            .await
            .insert((waiting.id.clone(), "call-1".into()), parked);
        let confirm = |id: &str| koteli_protocol::ChatAgentConfirmParams {
            session_id: waiting.id.clone(),
            confirmation_id: id.into(),
            action: koteli_protocol::ChatConfirmationAction::Deny,
        };

        let first_answer = chat
            .confirm_agent_tool_from(confirm("call-1"), "client-8")
            .await;
        let late_answer = chat
            .confirm_agent_tool_from(confirm("call-1"), "client-9")
            .await;

        assert!(first_answer.delivered);
        assert!(!late_answer.delivered, "the first answer wins");
        assert_eq!(
            waiting.awaiting(),
            None,
            "an answered prompt no longer waits"
        );
        assert!(answered.await.is_ok());
        let (output, mut deltas) = mpsc::channel(8);
        waiting
            .finish(Ok(ChatCompletionResult {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            }))
            .await;
        waiting
            .attach_accepting(0, output, &["prompt_resolved".into()])
            .await
            .unwrap();
        let resolutions: Vec<_> = std::iter::from_fn(|| deltas.try_recv().ok())
            .filter_map(|delta| match delta.event.as_deref() {
                Some(ChatAgentEvent::PromptResolved {
                    id,
                    name,
                    answer,
                    by_client,
                }) => Some((id.clone(), name.clone(), answer.clone(), by_client.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            resolutions,
            [(
                "call-1".to_string(),
                "write_file".to_string(),
                Some(koteli_protocol::ChatConfirmationAction::Deny),
                Some("client-8".to_string())
            )],
            "one resolution, by the client whose answer was delivered"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_conversation_takes_one_agent_turn_at_a_time() {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();
        // A turn still running on the conversation — as a client that lost
        // its connection leaves one.
        let running = Arc::new(ChatSession::new(
            "running-turn".into(),
            agent_turn_request(&start_params(project.path())),
        ));
        chat.sessions.lock().await.insert(
            running.id.clone(),
            SessionEntry {
                session: running.clone(),
                last_access: Instant::now(),
            },
        );
        chat.conversation_sessions
            .lock()
            .await
            .insert("conversation".into(), running.id.clone());

        let refused = chat.start_agent_turn(start_params(project.path())).await;

        assert!(
            matches!(refused, Err(ChatSessionError::TurnInProgress)),
            "a second turn must not run beside the first"
        );
        assert!(
            running
                .finish(Ok(ChatCompletionResult {
                    content: String::new(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                }))
                .await
        );
        let started = chat
            .start_agent_turn(start_params(project.path()))
            .await
            .expect("a finished turn frees the conversation");
        assert_ne!(started.session_id, running.id);

        runtime.shutdown().await.unwrap();
    }

    /// A turn whose destructive tools run unasked records that once, with
    /// its conversation; a turn that asks records nothing at its start.
    #[tokio::test]
    async fn a_turn_that_allows_destructive_tools_records_it_once() {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();
        let mut events = application
            .events()
            .subscribe(crate::daemon::EventStreamFilter::All, Some(0))
            .await
            .unwrap();
        let mut params = start_params(project.path());
        params.allow_destructive = true;

        chat.start_agent_turn(params).await.unwrap();

        let mut decisions = Vec::new();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the turn ends")
                .unwrap()
                .expect("the stream stays open");
            match next.record.event {
                Event::SecurityDecision(decision) => decisions.push(decision),
                Event::ChatTurnEnded { .. } => break,
                _ => {}
            }
        }
        assert_eq!(decisions.len(), 1, "{decisions:?}");
        assert_eq!(
            decisions[0].action,
            koteli_shared::event::DecisionAction::PreAllow
        );
        assert_eq!(decisions[0].session.as_deref(), Some("conversation"));

        runtime.shutdown().await.unwrap();
    }

    /// An agent turn announces its start and its end on the bus; a plain
    /// completion, which is not an agent turn, announces nothing.
    #[tokio::test]
    async fn an_agent_turn_announces_its_start_and_end() {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();
        let mut events = application
            .events()
            .subscribe(crate::daemon::EventStreamFilter::All, Some(0))
            .await
            .unwrap();

        let plain = chat
            .start_session(agent_turn_request(&start_params(project.path())))
            .await
            .unwrap();
        let (output, _deltas) = mpsc::channel(64);
        chat.attach_session(&plain.session_id, 0, output)
            .await
            .expect("the plain completion ends");
        let turn = chat
            .start_agent_turn(start_params(project.path()))
            .await
            .unwrap();

        let mut seen = Vec::new();
        while !matches!(seen.last(), Some(Event::ChatTurnEnded { .. })) {
            let next = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the turn ends")
                .unwrap()
                .expect("the stream stays open");
            if matches!(
                next.record.event,
                Event::ChatTurnStarted { .. } | Event::ChatTurnEnded { .. }
            ) {
                seen.push(next.record.event);
            }
        }
        let [
            Event::ChatTurnStarted {
                session: started_session,
                turn_id: started_turn,
            },
            Event::ChatTurnEnded {
                session: ended_session,
                turn_id: ended_turn,
                outcome,
            },
        ] = seen.as_slice()
        else {
            panic!("expected one start then one end, got {seen:?}");
        };
        assert_eq!(started_session, "conversation");
        assert_eq!(ended_session, "conversation");
        assert_eq!(started_turn, &turn.session_id);
        assert_eq!(ended_turn, &turn.session_id);
        assert_eq!(*outcome, koteli_shared::event::ChatTurnOutcome::Completed);

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn undo_waits_for_the_conversation_turn_to_finish() {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();
        std::fs::write(project.path().join("a.txt"), b"after").unwrap();
        chat.undo
            .record(
                "conversation",
                "earlier-turn",
                project.path(),
                vec![koteli_shared::event::FileChange {
                    path: "a.txt".into(),
                    old_hash: Some(koteli_core::repository::content_hash(b"after")),
                    new_content: b"before".to_vec(),
                    change_type: koteli_shared::event::ChangeType::Modify,
                }],
                false,
            )
            .await;
        let running = Arc::new(ChatSession::new(
            "running-turn".into(),
            agent_turn_request(&start_params(project.path())),
        ));
        chat.sessions.lock().await.insert(
            running.id.clone(),
            SessionEntry {
                session: running.clone(),
                last_access: Instant::now(),
            },
        );
        chat.conversation_sessions
            .lock()
            .await
            .insert("conversation".into(), running.id.clone());
        let undo = || ChatAgentUndoParams {
            conversation_id: "conversation".into(),
            session_id: "earlier-turn".into(),
        };

        let refused = chat.undo_agent_turn(undo()).await;
        assert!(matches!(refused, Err(ChatUndoError::TurnInProgress)));
        assert_eq!(
            std::fs::read(project.path().join("a.txt")).unwrap(),
            b"after"
        );

        assert!(
            running
                .finish(Ok(ChatCompletionResult {
                    content: String::new(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                }))
                .await
        );
        let undone = chat.undo_agent_turn(undo()).await.unwrap();
        assert_eq!(undone.reverted, vec!["a.txt"]);
        assert_eq!(
            std::fs::read(project.path().join("a.txt")).unwrap(),
            b"before"
        );
        // WHY: a default daemon's turns write in place, so their undo writes
        // the working tree and keeps no store, in the project or in its
        // runtime directory (I-098 S7).
        assert!(
            !project.path().join(".koteli").exists(),
            "the undo left a store in the project"
        );
        assert!(
            !chat
                .workspace
                .state
                .store_dir(project.path())
                .join("commits.jsonl")
                .exists(),
            "a default daemon's undo committed through the runtime store"
        );

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn only_a_daemon_committing_to_the_project_offers_delegation() {
        use crate::daemon::RepositoryMode;

        // WHY `run_coding_task` too: a default daemon builds no task runtime
        // to delegate to (I-098 S5).
        for (mode, coding, delegates) in [
            (RepositoryMode::Project, true, true),
            (RepositoryMode::Project, false, false),
            (RepositoryMode::Memory, true, false),
        ] {
            let project = tempfile::tempdir().unwrap();
            let mut config = crate::daemon::resolve_daemon_config(
                crate::daemon::DaemonConfigOverrides {
                    repository_mode: Some(mode),
                    llm_provider: Some("mock".into()),
                    ..crate::daemon::DaemonConfigOverrides::default()
                },
                crate::daemon::DaemonFileConfig::default(),
                project.path().to_path_buf(),
            )
            .unwrap();
            config.subagents.run_coding_task = coding;
            let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
                .await
                .unwrap();

            assert_eq!(
                runtime.application().chat().coding_tasks.is_some(),
                delegates,
                "{mode:?}, coding {coding}: an in-memory task would commit where no turn can see it"
            );
            runtime.shutdown().await.unwrap();
        }
    }

    /// WHY: the daemon recovers an interrupted commit at start from the
    /// project root's staging directory and store only. Turns stage only
    /// with `run_coding_task` (ADR-0025).
    #[tokio::test]
    async fn a_staged_turn_rooted_in_a_subdirectory_stages_and_stores_at_the_project_root() {
        let project = tempfile::tempdir().unwrap();
        let sub = project.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig {
                subagents: Some(crate::daemon::config::SubagentsFileConfig {
                    run_coding_task: Some(true),
                    ..Default::default()
                }),
                ..crate::daemon::DaemonFileConfig::default()
            },
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();

        chat.start_agent_turn(start_params(&sub))
            .await
            .expect("a turn rooted in a subdirectory starts");

        assert!(
            !chat.workspace.state.store_dir(&sub).exists(),
            "no store of the subdirectory's own"
        );
        assert!(!sub.join(".koteli").exists());

        let residue = project
            .path()
            .join(".koteli/store/transactions/0192-residue");
        std::fs::create_dir_all(&residue).unwrap();
        let refused = chat
            .start_agent_turn(ChatAgentStartParams {
                skill: None,
                conversation_id: "another".into(),
                ..start_params(&sub)
            })
            .await;

        assert!(
            matches!(&refused, Err(error) if error.to_string().contains("0192-residue")),
            "the turn checks the project root's staging directory: {:?}",
            refused.err().map(|error| error.to_string())
        );
        runtime.shutdown().await.unwrap();
    }

    /// A listener that ignores what it is told.
    struct Unheard;

    #[async_trait::async_trait]
    impl koteli_core::snapshot_pins::CommitListener for Unheard {
        async fn chat_committed(
            &self,
            _session: String,
            _files: Vec<koteli_core::snapshot_pins::CommittedFile>,
        ) {
        }
    }

    /// WHY: task workers read the project on disk, so only a daemon whose
    /// tasks commit there pins its turns' commits, named from its root.
    #[tokio::test]
    async fn only_a_daemon_committing_to_the_project_pins_its_turns() {
        use crate::daemon::RepositoryMode;

        for mode in [RepositoryMode::Project, RepositoryMode::Memory] {
            let project = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(project.path().join("src")).unwrap();
            let mut config = crate::daemon::resolve_daemon_config(
                crate::daemon::DaemonConfigOverrides {
                    repository_mode: Some(mode),
                    llm_provider: Some("mock".into()),
                    ..crate::daemon::DaemonConfigOverrides::default()
                },
                crate::daemon::DaemonFileConfig::default(),
                project.path().to_path_buf(),
            )
            .unwrap();
            // WHY: only the task runtime hears chat commits (I-098 S5).
            config.subagents.run_coding_task = true;
            let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
                .await
                .unwrap();
            let application = runtime.application();
            let root = confined_turn_root(project.path(), "src").unwrap();

            let pins = application.chat().turn_pins(&root, "chat-1");
            match mode {
                RepositoryMode::Project => {
                    let pins = pins.expect("a project daemon pins its turns");
                    assert_eq!(pins.prefix, PathBuf::from("src"));
                    assert_eq!(pins.session, "chat-1");
                    assert!(
                        !pins.registry.set_listener(Arc::new(Unheard)),
                        "the runtime already hears chat commits"
                    );
                }
                RepositoryMode::Memory => assert!(pins.is_none(), "{mode:?}"),
            }
            runtime.shutdown().await.unwrap();
        }
    }

    #[test]
    fn a_retry_must_fit_the_history_it_arrives_with() {
        let retry = |turn_start, checkpoint_len| koteli_protocol::ChatFailedTurn {
            prepared: Vec::new(),
            turn_start,
            checkpoint_len,
            retry_allowed: true,
        };

        for (turn_start, checkpoint_len) in [(0, 0), (2, 2), (1, 3), (3, 3)] {
            assert!(
                validate_retry(3, &retry(turn_start, checkpoint_len)).is_ok(),
                "{turn_start}..{checkpoint_len} fits three messages"
            );
        }
        for (turn_start, checkpoint_len) in [(4, 4), (2, 1), (0, 4), (u64::MAX, u64::MAX)] {
            assert!(
                validate_retry(3, &retry(turn_start, checkpoint_len)).is_err(),
                "{turn_start}..{checkpoint_len} must be refused before the agent slices with it"
            );
        }
    }

    #[test]
    fn a_non_empty_profile_prompt_wins_over_the_caller() {
        let cases = [
            (Some("profile"), Some("caller"), Some("profile")),
            (Some("profile"), None, Some("profile")),
            // Blank means unset, so the caller's prompt still applies.
            (Some(""), Some("caller"), Some("caller")),
            (Some("  \n"), Some("caller"), Some("caller")),
            (None, Some("caller"), Some("caller")),
            (Some(""), None, None),
            (None, None, None),
        ];
        for (profile, caller, expected) in cases {
            assert_eq!(
                effective_system_prompt(profile, caller),
                expected,
                "profile {profile:?}, caller {caller:?}"
            );
        }
    }

    #[test]
    fn a_named_profile_grant_is_used_verbatim() {
        let granted = ToolPermissions {
            read: true,
            write: false,
            bash: true,
            web: false,
        };

        let resolved = turn_permissions(Some(granted));

        assert_eq!(resolved, granted);
    }
}
