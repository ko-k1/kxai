//! Application-owned composition of interactive chat tools.

pub(crate) mod agent;
pub use agent::change_parts;
pub(crate) mod coding_task;
pub mod image;
pub(crate) mod load_tools;
pub(crate) mod paths;
pub(crate) mod remember;
pub(crate) mod run_checks;
pub(crate) mod skill;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use koteli_agents::SeenFiles;
use koteli_core::audit::DecisionRecorder;
use koteli_core::repository::{Repository, WorkspaceRepository, WorkspaceTurnTransaction};
use koteli_core::snapshot_pins::{PinRegistry, PinningRepository};
use koteli_core::tool::{AgentToolRuntime, Tool, ToolDef, TurnTransaction};
use koteli_core::turn_checks::TurnChecks;
use koteli_core::turn_ledger::{LedgerRepository, LedgerSink, TurnLedger};
use koteli_infrastructure::process::{AgentSandboxConfig, AgentShellMode, OciSandboxRunner};
use koteli_infrastructure::repository::{
    FilesystemRepository, ProjectSnapshots, WorkingTreeRepository, in_git_repository,
};
use koteli_infrastructure::tools::{
    AgentIgnorePolicy, AgentIgnoreRepository, CommandTool, CommandToolConfig, InPlace, KeptOutside,
    WebFetch, WebSearch, WorkspaceBash, WorkspaceExecutor,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::ToolPermissions;

#[derive(Debug, thiserror::Error)]
pub enum ToolSetupError {
    #[error("failed to open project repository: {0}")]
    Repository(String),
    #[error("failed to load agent access policy: {0}")]
    Ignore(String),
    #[error("failed to activate agent shell sandbox: {0}")]
    Sandbox(String),
}

/// Where an interactive chat keeps the objects backing its workspace.
///
/// WHY: this is stated as intent rather than as an injected `Repository`, so
/// choosing an adapter stays an application decision. Callers are terminal
/// adapters; letting them supply a port implementation would make every
/// executable a place where repository semantics are defined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatWorkspaceStore {
    /// Content-addressed objects in a store, giving failure-atomic
    /// multi-file commits and recoverable history. The daemon keeps the
    /// store outside the project.
    #[default]
    Project,
    /// No project-local store: operate on the working tree directly.
    ///
    /// Chatting in a directory is not a request to take ownership of it, so
    /// this leaves no `.koteli` behind. The cost is that commits are applied
    /// file by file and there is no history to roll back to.
    WorkingTreeOnly,
}

/// The daemon's snapshot pins, for a turn whose commit running task workers
/// must not see mid-turn ([stable snapshot reads]).
///
/// [stable snapshot reads]: ../../../docs/core/consistency-model.md
pub(crate) struct ChatPins {
    pub registry: Arc<PinRegistry>,
    /// The chat session the turn belongs to.
    pub session: String,
    /// The turn's root relative to the task workers' repository root.
    pub prefix: PathBuf,
    /// The world that compares a write's definitions with what changed
    /// since the turn read the file (I-061 S3); none without a world.
    pub conflicts: Option<Arc<dyn koteli_core::world::EntityConflicts>>,
}

/// What a turn's workspace commits to: the store, and the daemon's pins
/// when a daemon runs the turn.
pub(crate) struct TurnBase {
    /// The project whose ignore rules hold for the turn, its root or a
    /// directory above it, or `None` for the turn root itself.
    pub project_root: Option<PathBuf>,
    pub store: ChatWorkspaceStore,
    /// Where a [`ChatWorkspaceStore::Project`] store keeps its objects, or
    /// `None` for beside the files, which only a caller that owns the
    /// directory it works in should choose.
    pub store_dir: Option<PathBuf>,
    /// Where a [`ChatWorkspaceStore::Project`] repository stages its
    /// commits: a directory holding the turn root, such as the project root
    /// whose staging directory the daemon recovers at start, or `None` for
    /// the turn root itself.
    pub staging_root: Option<PathBuf>,
    pub pins: Option<ChatPins>,
    /// Where the turn's shell and command tools record policy refusals,
    /// when a daemon runs the turn and keeps the audit trail.
    pub audit: Option<DecisionRecorder>,
    /// The project's validation checks and their command lines: a run of
    /// one in the turn's shell is kept as a check of what the turn commits
    /// (I-081 S3). Used only with `pins`, which hand them to the world.
    pub validation_commands: Vec<(String, String)>,
    /// Whether the turn's `bash` asks before every command, not only before
    /// those its shell's risk check flags (I-087 D1: an auto turn's commands
    /// are each confirmed). An operator's `[[command_tool]]` keeps its own
    /// `destructive` setting.
    pub confirm_each_command: bool,
    /// Whether the turn is offered `data_analyze`, which only
    /// `[tools] extra` asks for (I-098 A4).
    pub data_analyze: bool,
    /// Write in place (ADR-0025): the turn's writes and commands change the
    /// files at its root as they are made, and `/undo` restores them from
    /// what the turn's ledger kept. `None` stages them in an overlay
    /// committed when the turn ends, as `run_coding_task`'s pipeline needs;
    /// `store`, `store_dir`, `staging_root`, and `pins` serve only that.
    pub in_place: Option<TurnInPlace>,
    /// Which version of each file the turn's conversation last read or wrote
    /// (I-103 S12c). A caller that keeps the conversation fills it from the
    /// earlier turns; empty, it covers this turn alone.
    pub seen: SeenFiles,
}

/// What a turn that writes in place needs beyond its root.
pub(crate) struct TurnInPlace {
    /// The root's snapshots, from which a command's changes are known, or
    /// `None` without `git`: then only the file tools' writes are undone.
    pub snapshots: Option<Arc<ProjectSnapshots>>,
}

impl From<ChatWorkspaceStore> for TurnBase {
    fn from(store: ChatWorkspaceStore) -> Self {
        Self {
            project_root: None,
            store,
            store_dir: None,
            staging_root: None,
            pins: None,
            audit: None,
            validation_commands: Vec::new(),
            confirm_each_command: false,
            data_analyze: false,
            in_place: None,
            seen: SeenFiles::default(),
        }
    }
}

/// Build a transactional interactive workspace. File tools and the optional
/// shell tool share one overlay and commit only when the agent turn succeeds.
///
/// `shell_mode` is always the configured one: there is deliberately no variant
/// that infers it, because inferring meant a host shell whenever no sandbox was
/// set, even where the configuration disabled the shell.
pub fn per_agent_runtime_with_shell(
    root_dir: &str,
    permissions: ToolPermissions,
    shell_mode: AgentShellMode,
    sandbox: Option<&AgentSandboxConfig>,
    store: ChatWorkspaceStore,
    web_cache_dir: Option<&Path>,
    interactive: Option<koteli_infrastructure::tools::InteractiveTurn>,
) -> Result<AgentToolRuntime, ToolSetupError> {
    turn_workspace(
        root_dir,
        permissions,
        shell_mode,
        sandbox,
        store.into(),
        web_cache_dir,
        interactive,
    )
    .map(TurnWorkspace::into_runtime)
}

/// One transactional turn's tools and overlay, before its transaction seals
/// them into an [`AgentToolRuntime`].
///
/// WHY: the daemon offers a tool that must read the overlay itself —
/// `run_coding_task` refuses targets the turn has already staged — so
/// composition hands the overlay out before sealing rather than hiding it.
pub(crate) struct TurnWorkspace {
    tools: Vec<Arc<dyn Tool>>,
    overlay: Arc<WorkspaceRepository>,
    /// What the turn's writes go through: the overlay, or, in place, the
    /// working tree with the ledger recording each write.
    writer: Arc<dyn Repository>,
    /// The ledger and the commands' place of a turn that writes in place.
    in_place: Option<(Arc<TurnLedger>, InPlace)>,
    policy: Arc<AgentIgnorePolicy>,
    /// Whether this turn can stage writes. A read-only turn takes no snapshot.
    writable: bool,
    /// The executor behind this turn's `bash`, when the turn has one.
    shell: Option<Arc<WorkspaceExecutor>>,
    /// What an agent's tools are made of, on this turn's overlay.
    parts: PartTools,
}

/// Builds a `bash` that may change only the given files and notes the files
/// it shows whole for the agent it is given to.
type ScopedShell = Arc<dyn Fn(Vec<PathBuf>, KeptOutside, SeenFiles) -> Arc<dyn Tool> + Send + Sync>;

/// What an agent's tools are made of: the root turn's own repository (its
/// overlay, with the turn's write checks) and, when the turn has `bash`, a
/// `bash` on the same overlay (ADR-0024 Decisions 1 and 4).
///
/// WHY the turn's: an agent's writes are the turn's staged writes, so the
/// turn's commit, `/undo`, and a stop that keeps its work cover them; an
/// explorer reads what the turn has staged so far, as the root does.
#[derive(Clone)]
pub(crate) struct PartTools {
    repository: Arc<dyn Repository>,
    audit: Option<DecisionRecorder>,
    shell: Option<ScopedShell>,
}

impl PartTools {
    /// The tools of an agent that may create or change only `files`: the
    /// reading tools, `write_file` and `edit_file` held to `files`, and a
    /// `bash` whose changes are kept only inside them, or, in place, kept
    /// and named in `kept` when outside them (I-098 S7).
    ///
    /// WHY `seen` is the agent's own, never the turn's: an agent has its own
    /// conversation, and what it changes, the turn's has not seen (I-103
    /// S12c).
    pub(crate) fn for_files(
        &self,
        files: &[String],
        kept: &KeptOutside,
        seen: SeenFiles,
    ) -> Vec<Arc<dyn Tool>> {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let mut tools = koteli_agents::conversation_file_tools(
            self.repository.clone(),
            true,
            files.clone(),
            self.audit.clone(),
            seen.clone(),
        );
        if let Some(shell) = &self.shell {
            tools.push(shell(files, kept.clone(), seen));
        }
        tools
    }

    /// An explorer's file tools: `read_file`, `search_files`, and
    /// `grep_code`, the reading tools ADR-0024 Decision 1 names beside the
    /// code-graph tools; never a tool that writes or runs a command.
    pub(crate) fn reading(&self) -> Vec<Arc<dyn Tool>> {
        const READING: [&str; 3] = ["read_file", "search_files", "grep_code"];
        koteli_agents::code_repository_tools_recorded(
            self.repository.clone(),
            true,
            Vec::new(),
            self.audit.clone(),
        )
        .into_iter()
        .filter(|tool| READING.contains(&tool.def().name.as_str()))
        .collect()
    }

    /// `path`'s bytes as the turn sees them now, staged writes included, or
    /// `None` when it does not exist.
    pub(crate) async fn content(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match self.repository.read_file(Path::new(path)).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(koteli_shared::error::RepoError::FileNotFound(_)) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
}

impl TurnWorkspace {
    /// What this turn's tools read the project through: the overlay its
    /// file and shell tools stage into, or, for a turn that writes in place,
    /// a view of the working tree that is never written.
    pub(crate) fn overlay(&self) -> &Arc<WorkspaceRepository> {
        &self.overlay
    }

    /// What a tool that saves a file writes through, so the turn's `/undo`
    /// takes it back as it takes back the file tools' writes.
    pub(crate) fn writer(&self) -> Arc<dyn Repository> {
        self.writer.clone()
    }

    /// The executor this turn's `bash` runs on, or `None` without `bash`.
    /// Whether the turn's writes and commands land in the project as they
    /// are made (ADR-0025 Decision 2).
    pub(crate) fn writes_in_place(&self) -> bool {
        self.in_place.is_some()
    }

    /// The ledger of a turn that writes in place.
    pub(crate) fn ledger(&self) -> Option<Arc<TurnLedger>> {
        self.in_place.as_ref().map(|(ledger, _)| ledger.clone())
    }

    pub(crate) fn shell(&self) -> Option<&Arc<WorkspaceExecutor>> {
        self.shell.as_ref()
    }

    /// What an agent's tools are made of on this turn's overlay.
    pub(crate) fn part_tools(&self) -> PartTools {
        self.parts.clone()
    }

    /// Offer `tool` in this turn as well.
    pub(crate) fn with_tool(mut self, tool: Arc<dyn Tool>) -> Self {
        self.tools.push(tool);
        self
    }

    /// Hold back the tools [`load_tools::DEFERRED_TURN_TOOLS`] names, sending
    /// them only once a `load_tools` call asks (I-103 S2).
    pub(crate) fn deferring(mut self) -> Self {
        self.tools = load_tools::defer(self.tools);
        self
    }

    /// Seal the tools with the transaction that commits the overlay when the
    /// turn succeeds.
    pub(crate) fn into_runtime(self) -> AgentToolRuntime {
        self.seal(None)
    }

    /// [`Self::into_runtime`], keeping what takes the turn back in `undo`
    /// once it commits.
    pub(crate) fn into_runtime_with_undo(self, undo: UndoTarget) -> AgentToolRuntime {
        self.seal(Some(undo))
    }

    fn seal(self, undo: Option<UndoTarget>) -> AgentToolRuntime {
        if let Some((ledger, place)) = self.in_place {
            let undo = undo.map(Arc::new);
            if let Some(undo) = &undo {
                // WHY after each write: what takes the turn back is then on
                // disk before the turn ends, so a killed daemon's turn can be
                // undone after the restart (ADR-0025 Decision 3).
                ledger.set_sink(Arc::new(UndoSink(undo.clone())));
            }
            let transaction = Arc::new(InPlaceTransaction {
                policy: self.policy,
                ledger,
                place,
            });
            return AgentToolRuntime::new(self.tools, Some(transaction));
        }
        let workspace_transaction =
            WorkspaceTurnTransaction::new(self.overlay.clone(), TaskId::new(), AgentId::new());
        let workspace_transaction = if self.writable {
            workspace_transaction
        } else {
            workspace_transaction.without_begin_snapshot()
        };
        let workspace_transaction = Arc::new(workspace_transaction);
        let transaction = Arc::new(ReloadingTransaction {
            policy: self.policy,
            inner: workspace_transaction,
            overlay: self.overlay,
            undo,
        });
        AgentToolRuntime::new(self.tools, Some(transaction))
    }
}

/// A turn that writes in place: its writes are on disk as made, so it has
/// nothing to commit or roll back, only its undo record to keep (ADR-0025
/// Decisions 2–4).
struct InPlaceTransaction {
    policy: Arc<AgentIgnorePolicy>,
    ledger: Arc<TurnLedger>,
    place: InPlace,
}

impl InPlaceTransaction {
    /// Record a command the turn's end dropped and prune the snapshots no
    /// command needs, then keep the undo record.
    async fn settle(&self) {
        self.place.end_turn().await;
        self.ledger.flush().await;
    }
}

#[async_trait]
impl TurnTransaction for InPlaceTransaction {
    async fn begin(&self) -> Result<(), String> {
        self.policy.reload().map_err(|error| error.to_string())
    }

    async fn commit(&self) -> Result<(), String> {
        self.settle().await;
        Ok(())
    }

    /// WHY the same as a commit: a failed or stopped turn's writes stay on
    /// disk (ADR-0025 Decision 4), so its `/undo` must stay too.
    async fn rollback(&self) -> Result<(), String> {
        self.settle().await;
        Ok(())
    }
}

/// Hands each inverse of a turn that writes in place to its undo record.
struct UndoSink(Arc<UndoTarget>);

#[async_trait]
impl LedgerSink for UndoSink {
    async fn changed(&self, undo: koteli_core::turn_ledger::LedgerUndo) {
        let target = &self.0;
        target
            .store
            .record_in_place(
                &target.conversation_id,
                &target.turn_id,
                &target.root,
                undo,
                (target.delegated)(),
            )
            .await;
    }
}

/// Where a committing turn leaves its undo record.
pub(crate) struct UndoTarget {
    pub store: crate::chat_undo::UndoStore,
    pub conversation_id: String,
    pub turn_id: String,
    pub root: std::path::PathBuf,
    /// Whether the turn delegated a coding task, asked at commit.
    pub delegated: Box<dyn Fn() -> bool + Send + Sync>,
}

/// Every built-in tool name a daemon turn can be offered.
///
/// WHY a list: an operator's `[[command_tool]]` must not shadow one of
/// these, and a test keeps it equal to what composition can produce.
pub const BUILT_IN_TURN_TOOLS: &[&str] = &[
    "read_file",
    "search_files",
    "grep_code",
    "data_analyze",
    "edit_file",
    "write_file",
    "web_search",
    "web_fetch",
    "bash",
    "find_symbol",
    "find_references",
    "call_graph",
    "module_graph",
    "describe_image",
    "create_image",
    "run_coding_task",
    "run_checks",
    "remember",
    "agent",
    "load_tools",
];

/// A tool a default turn is not offered, which `[tools] extra` offers again
/// by name (I-098 A4).
///
/// WHY off the default turn: in 168 parity runs these six had 6 calls of
/// 2,942, and their schemas cost about 1,300 tokens a request; no reference
/// harness offers a code-graph, data, or image-description tool by default.
/// `world_why` left with them, but reads only what the old pipeline records,
/// so `[subagents] run_coding_task` brings it back instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtraTool {
    FindSymbol,
    FindReferences,
    CallGraph,
    ModuleGraph,
    DataAnalyze,
    DescribeImage,
}

impl ExtraTool {
    /// The tool's name, as the model is offered it.
    pub fn name(self) -> &'static str {
        match self {
            Self::FindSymbol => "find_symbol",
            Self::FindReferences => "find_references",
            Self::CallGraph => "call_graph",
            Self::ModuleGraph => "module_graph",
            Self::DataAnalyze => "data_analyze",
            Self::DescribeImage => "describe_image",
        }
    }
}

/// The tools `[tools] extra` offers beside the default set.
pub type ExtraTools = std::collections::BTreeSet<ExtraTool>;

/// The operator's command tools for a turn, offered only when the turn has
/// `bash`: they run a program on the same runner, which is what `bash`
/// grants.
pub(crate) fn command_turn_tools(
    shell: Option<&Arc<WorkspaceExecutor>>,
    configs: &[CommandToolConfig],
) -> Vec<Arc<dyn Tool>> {
    let Some(shell) = shell else {
        return Vec::new();
    };
    configs
        .iter()
        .map(|config| Arc::new(CommandTool::new(config.clone(), shell.clone())) as Arc<dyn Tool>)
        .collect()
}

/// One tool a chat turn may be offered, in composition order.
///
/// WHY Phase-1 generalization: turn tool selection was hardcoded `if`
/// branches in `turn_workspace` plus a second copy in `tool_definitions`.
/// `planned_turn_tools` is the one table and `turn_workspace` composes from
/// it; the parity test renders it to names and compares against the runtime.
/// Worker catalogs differ (per-task writable paths), so workers keep
/// composing `code_repository_tools` directly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TurnTool {
    ReadFile,
    SearchFiles,
    GrepCode,
    DataAnalyze,
    EditFile,
    WriteFile,
    WebSearch,
    WebFetch,
    Bash,
}

/// The single table deciding which tools a turn with `permissions` gets.
///
/// A `bash` grant with a disabled shell is omitted here; `turn_workspace`
/// still rejects that combination with `ToolSetupError::Sandbox` instead of
/// silently dropping the granted tool.
pub(crate) fn planned_turn_tools(
    permissions: ToolPermissions,
    shell_mode: AgentShellMode,
    data_analyze: bool,
) -> Vec<TurnTool> {
    let mut planned = Vec::new();
    if permissions.read {
        planned.extend([
            TurnTool::ReadFile,
            TurnTool::SearchFiles,
            TurnTool::GrepCode,
        ]);
        if data_analyze {
            planned.push(TurnTool::DataAnalyze);
        }
    }
    if permissions.write {
        planned.extend([TurnTool::EditFile, TurnTool::WriteFile]);
    }
    if permissions.web {
        planned.extend([TurnTool::WebSearch, TurnTool::WebFetch]);
    }
    if permissions.bash && !matches!(shell_mode, AgentShellMode::Disabled) {
        planned.push(TurnTool::Bash);
    }
    planned
}

/// A turn's audit trail and its log of validation runs, for its shell.
type ShellRecords = (Option<DecisionRecorder>, Option<Arc<TurnChecks>>);

/// `executor`, recording its policy refusals with the audit trail and its
/// runs of the project's validation commands with the check log, when the
/// turn has them.
fn with_audit(executor: WorkspaceExecutor, (audit, checks): &ShellRecords) -> WorkspaceExecutor {
    let executor = match audit {
        Some(recorder) => executor.with_recorder(recorder.clone()),
        None => executor,
    };
    match checks {
        Some(checks) => executor.with_checks(checks.clone()),
        None => executor,
    }
}

/// `bash`, recording as [`with_audit`] does, and noting in `seen` each file
/// a command showed whole, as `read_file` notes the ones it reads (I-103
/// S14).
fn bash_with_audit(
    bash: WorkspaceBash,
    (audit, checks): &ShellRecords,
    seen: SeenFiles,
) -> WorkspaceBash {
    let bash = bash.with_shown(Arc::new(move |path, content| seen.read(path, content)));
    let bash = match audit {
        Some(recorder) => bash.with_recorder(recorder.clone()),
        None => bash,
    };
    match checks {
        Some(checks) => bash.with_checks(checks.clone()),
        None => bash,
    }
}

/// The ledger of a turn that writes in place under `root`: it keeps the
/// files' dates for `/undo`, but not in a git repository
/// ([`in_git_repository`]).
fn turn_ledger(root: &Path) -> TurnLedger {
    if in_git_repository(root) {
        return TurnLedger::new();
    }
    let files = WorkingTreeRepository::new(root.to_path_buf());
    TurnLedger::with_file_dates(Arc::new(move |path| files.file_date(path)))
}

/// Compose one turn's workspace without sealing it; see
/// [`per_agent_runtime_with_shell`] for the rules.
pub(crate) fn turn_workspace(
    root_dir: &str,
    permissions: ToolPermissions,
    shell_mode: AgentShellMode,
    sandbox: Option<&AgentSandboxConfig>,
    base: TurnBase,
    web_cache_dir: Option<&Path>,
    interactive: Option<koteli_infrastructure::tools::InteractiveTurn>,
) -> Result<TurnWorkspace, ToolSetupError> {
    let TurnBase {
        project_root,
        store,
        store_dir,
        staging_root,
        pins,
        audit,
        validation_commands,
        confirm_each_command,
        data_analyze,
        in_place,
        seen,
    } = base;
    let in_place = in_place.map(|in_place| (Arc::new(turn_ledger(Path::new(root_dir))), in_place));
    // WHY none in place: pins hold a commit back from running task workers
    // and hand it to the world (C1), and a turn that writes in place has no
    // commit; its path runs without `run_coding_task`'s workers.
    let pins = if in_place.is_some() { None } else { pins };
    // WHY only with pins: they are what hands a commit to the world.
    let checks = (pins.is_some() && !validation_commands.is_empty())
        .then(|| Arc::new(TurnChecks::new(validation_commands)));
    let base: Arc<dyn Repository> = match store {
        // WHY the working tree in place: each write lands as it is made
        // (ADR-0025 Decision 2), with no store or staging behind it.
        _ if in_place.is_some() => Arc::new(WorkingTreeRepository::new(root_dir.into())),
        ChatWorkspaceStore::Project => Arc::new(
            match store_dir {
                Some(store_dir) => {
                    FilesystemRepository::try_create_with_store(root_dir.into(), store_dir, None)
                }
                None => FilesystemRepository::try_create(root_dir.into(), None),
            }
            .and_then(|repository| match &staging_root {
                Some(staging_root) => repository.with_staging_root(staging_root),
                None => Ok(repository),
            })
            .map_err(|error| ToolSetupError::Repository(error.to_string()))?,
        ),
        ChatWorkspaceStore::WorkingTreeOnly => {
            Arc::new(WorkingTreeRepository::new(root_dir.into()))
        }
    };
    // WHY under the ignore filter: the pins must hold every byte the commit
    // replaces, and the filter only narrows what the turn may touch.
    let conflict_check = pins.as_ref().and_then(|pins| {
        pins.conflicts
            .clone()
            .map(|conflicts| (conflicts, pins.prefix.clone()))
    });
    let base: Arc<dyn Repository> = match pins {
        Some(pins) => {
            let pinning =
                PinningRepository::for_chat(base, pins.registry, pins.session, pins.prefix);
            Arc::new(match &checks {
                Some(checks) => pinning.with_checks(checks.clone()),
                None => pinning,
            })
        }
        None => base,
    };
    let policy = Arc::new(
        AgentIgnorePolicy::load_in(
            project_root.as_deref().unwrap_or(Path::new(root_dir)),
            Path::new(root_dir),
        )
        .map_err(|error| ToolSetupError::Ignore(error.to_string()))?,
    );
    let filtered: Arc<dyn Repository> = Arc::new(AgentIgnoreRepository::new(base, policy.clone()));
    let workspace = Arc::new(WorkspaceRepository::new(filtered.clone()));
    let writer: Arc<dyn Repository> = match &in_place {
        Some((ledger, _)) => Arc::new(LedgerRepository::new(filtered.clone(), ledger.clone())),
        None => workspace.clone(),
    };
    let place = in_place.as_ref().map(|(ledger, in_place)| {
        InPlace::new(
            PathBuf::from(root_dir),
            ledger.clone(),
            in_place.snapshots.clone(),
        )
    });
    // WHY checked at the write: the turn's model can read the file again and
    // redo its edit; at the turn's end only the whole turn could fail.
    let tool_repository: Arc<dyn Repository> = match conflict_check {
        Some((conflicts, prefix)) => Arc::new(EntityCheckedRepository {
            workspace: workspace.clone(),
            live: filtered,
            conflicts,
            prefix,
        }),
        None => writer.clone(),
    };
    let part_repository = tool_repository.clone();
    let planned = planned_turn_tools(permissions, shell_mode, data_analyze);
    let has = |tool: TurnTool| planned.contains(&tool);
    let writable_paths = if has(TurnTool::WriteFile) {
        vec![std::path::PathBuf::from(".")]
    } else {
        Vec::new()
    };
    // WHY recorded: a daemon turn's file tools record the agent paths they
    // refuse (`project_path`) to the same trail as its shell.
    let mut tools = koteli_agents::conversation_file_tools(
        tool_repository,
        has(TurnTool::ReadFile),
        writable_paths,
        audit.clone(),
        seen.clone(),
    );
    // WHY by name, as `PartTools::reading` keeps its tools: the reading set
    // is the workers' too, and they keep `data_analyze` (I-098 A4).
    if !has(TurnTool::DataAnalyze) {
        tools.retain(|tool| tool.def().name != ExtraTool::DataAnalyze.name());
    }
    let part_audit = audit.clone();
    if has(TurnTool::WebSearch) {
        tools.extend(web_tools(true, web_cache_dir));
    }
    let mut shell = None;
    let mut scoped_shell: Option<ScopedShell> = None;
    let records: ShellRecords = (audit, checks.clone());
    if permissions.bash {
        match shell_mode {
            AgentShellMode::Disabled => {
                return Err(ToolSetupError::Sandbox(
                    "bash permission requires [agent_shell].mode = \"host\" or \"oci\"".into(),
                ));
            }
            AgentShellMode::Oci => {
                let config = sandbox.ok_or_else(|| {
                    ToolSetupError::Sandbox(
                        "[agent_sandbox].image is required for OCI shell mode".into(),
                    )
                })?;
                let runner = OciSandboxRunner::detect(config)
                    .map_err(|error| ToolSetupError::Sandbox(error.to_string()))?;
                // WHY with the place when the turn writes in place: what a
                // command changes in its copy is written to the project when
                // it ends (ADR-0025 Decision 1), since an in-place turn never
                // commits its overlay.
                let executor = match &place {
                    Some(place) => WorkspaceExecutor::oci_in_place(
                        workspace.clone(),
                        policy.clone(),
                        runner.clone(),
                        place.clone(),
                    ),
                    None => {
                        WorkspaceExecutor::oci(workspace.clone(), policy.clone(), runner.clone())
                    }
                };
                let oci_bash = {
                    let (workspace, policy, place) =
                        (workspace.clone(), policy.clone(), place.clone());
                    move || match &place {
                        Some(place) => WorkspaceBash::oci_in_place(
                            workspace.clone(),
                            policy.clone(),
                            runner.clone(),
                            place.clone(),
                        ),
                        None => {
                            WorkspaceBash::new(workspace.clone(), policy.clone(), runner.clone())
                        }
                    }
                };
                shell = Some(with_audit(executor, &records));
                tools.push(Arc::new(bash_with_audit(oci_bash(), &records, seen)));
                let records = records.clone();
                scoped_shell = Some(Arc::new(
                    move |files: Vec<PathBuf>, _: KeptOutside, seen| {
                        Arc::new(
                            bash_with_audit(oci_bash(), &records, seen).with_write_scope(files),
                        ) as Arc<dyn Tool>
                    },
                ));
            }
            AgentShellMode::Host if let Some(place) = place.clone() => {
                shell = Some(with_audit(
                    WorkspaceExecutor::in_place(workspace.clone(), policy.clone(), place.clone()),
                    &records,
                ));
                tools.push(Arc::new(bash_with_audit(
                    WorkspaceBash::in_place(
                        workspace.clone(),
                        policy.clone(),
                        place.clone(),
                        interactive.clone(),
                    ),
                    &records,
                    seen,
                )));
                let (workspace, policy, records) =
                    (workspace.clone(), policy.clone(), records.clone());
                // WHY never interactive: as `host_scoped_shell`'s.
                scoped_shell = Some(Arc::new(
                    move |files: Vec<PathBuf>, kept: KeptOutside, seen| {
                        Arc::new(
                            bash_with_audit(
                                WorkspaceBash::in_place(
                                    workspace.clone(),
                                    policy.clone(),
                                    place.clone(),
                                    None,
                                ),
                                &records,
                                seen,
                            )
                            .with_write_scope(files)
                            .with_kept_outside(kept),
                        ) as Arc<dyn Tool>
                    },
                ));
            }
            AgentShellMode::Host => match &interactive {
                Some(turn) => {
                    shell = Some(with_audit(
                        WorkspaceExecutor::untrusted_host(workspace.clone(), policy.clone()),
                        &records,
                    ));
                    tools.push(Arc::new(bash_with_audit(
                        WorkspaceBash::untrusted_host_interactive(
                            workspace.clone(),
                            policy.clone(),
                            turn.clone(),
                        ),
                        &records,
                        seen,
                    )));
                    scoped_shell = Some(host_scoped_shell(&workspace, &policy, &records));
                }
                None => {
                    shell = Some(with_audit(
                        WorkspaceExecutor::untrusted_host(workspace.clone(), policy.clone()),
                        &records,
                    ));
                    tools.push(Arc::new(bash_with_audit(
                        WorkspaceBash::untrusted_host(workspace.clone(), policy.clone()),
                        &records,
                        seen,
                    )));
                    scoped_shell = Some(host_scoped_shell(&workspace, &policy, &records));
                }
            },
        }
    }
    if confirm_each_command {
        tools = tools
            .into_iter()
            .map(|tool| -> Arc<dyn Tool> {
                if tool.def().name == "bash" {
                    Arc::new(ConfirmEachCall(tool))
                } else {
                    tool
                }
            })
            .collect();
    }
    // WHY confirmed as the turn's are: an agent's commands run with the
    // same authority (ADR-0024 Decision 4).
    let scoped_shell = match (scoped_shell, confirm_each_command) {
        (Some(inner), true) => Some(
            Arc::new(move |files: Vec<PathBuf>, kept: KeptOutside, seen| {
                Arc::new(ConfirmEachCall(inner(files, kept, seen))) as Arc<dyn Tool>
            }) as ScopedShell,
        ),
        (scoped, _) => scoped,
    };
    Ok(TurnWorkspace {
        tools,
        overlay: workspace,
        writer,
        in_place: in_place
            .zip(place)
            .map(|((ledger, _), place)| (ledger, place)),
        policy,
        writable: permissions.write,
        shell: shell.map(Arc::new),
        parts: PartTools {
            repository: part_repository,
            audit: part_audit,
            shell: scoped_shell,
        },
    })
}

/// A host `bash` builder whose changes are kept only inside the files it is
/// given. WHY never interactive: an agent's command has no terminal a user
/// types into; its prompts would wait unanswered.
fn host_scoped_shell(
    workspace: &Arc<WorkspaceRepository>,
    policy: &Arc<AgentIgnorePolicy>,
    records: &ShellRecords,
) -> ScopedShell {
    let (workspace, policy, records) = (workspace.clone(), policy.clone(), records.clone());
    Arc::new(move |files: Vec<PathBuf>, _: KeptOutside, seen| {
        Arc::new(
            bash_with_audit(
                WorkspaceBash::untrusted_host(workspace.clone(), policy.clone()),
                &records,
                seen,
            )
            .with_write_scope(files),
        ) as Arc<dyn Tool>
    })
}

/// A tool whose every call asks for confirmation, whatever the tool's own
/// risk check says, and that otherwise is the tool it wraps.
///
/// WHY a wrapper, not a `bash` setting: whether a turn's commands are each
/// confirmed is the turn's policy (an auto turn's are, I-087 D1), not the
/// shell's; the same `bash` runs a `build` turn's commands by its risk
/// check.
struct ConfirmEachCall(Arc<dyn Tool>);

#[async_trait]
impl Tool for ConfirmEachCall {
    fn def(&self) -> ToolDef {
        self.0.def()
    }

    fn concurrency(&self) -> koteli_core::tool::ToolConcurrency {
        self.0.concurrency()
    }

    fn call_concurrency(&self, args: &serde_json::Value) -> koteli_core::tool::ToolConcurrency {
        self.0.call_concurrency(args)
    }

    fn requires_confirmation(&self, _args: &serde_json::Value) -> bool {
        true
    }

    async fn call(&self, args: serde_json::Value) -> koteli_core::tool::ToolResult {
        self.0.call(args).await
    }

    async fn repeat_hint(&self, args: &serde_json::Value) -> Option<String> {
        self.0.repeat_hint(args).await
    }

    async fn invoke(&self, call: &koteli_core::tool::ToolCall) -> koteli_core::tool::ToolResult {
        self.0.invoke(call).await
    }

    async fn invoke_streaming(
        &self,
        call: &koteli_core::tool::ToolCall,
        output: Option<Arc<dyn koteli_core::tool::ToolOutputSink>>,
    ) -> koteli_core::tool::ToolResult {
        self.0.invoke_streaming(call, output).await
    }
}

struct ReloadingTransaction {
    policy: Arc<AgentIgnorePolicy>,
    inner: Arc<WorkspaceTurnTransaction>,
    overlay: Arc<WorkspaceRepository>,
    undo: Option<UndoTarget>,
}

/// A chat turn's overlay whose `.rs` writes are refused when a definition
/// they change also changed since the turn read the file (I-061 S3), as a
/// task's commit is refused (I-055 S4).
struct EntityCheckedRepository {
    workspace: Arc<WorkspaceRepository>,
    /// The project as it is now, under the turn's ignore filter.
    live: Arc<dyn Repository>,
    conflicts: Arc<dyn koteli_core::world::EntityConflicts>,
    /// The turn's root below the project root, which entity ids are under.
    prefix: PathBuf,
}

impl EntityCheckedRepository {
    async fn check(
        &self,
        path: &std::path::Path,
        ours: &[u8],
    ) -> Result<(), koteli_shared::error::RepoError> {
        if path.extension().is_none_or(|extension| extension != "rs") {
            return Ok(());
        }
        let Some(base) = self.workspace.read_base(path)? else {
            return Ok(());
        };
        let current = match self.live.read_file(path).await {
            Ok(current) => current,
            Err(koteli_shared::error::RepoError::FileNotFound(_)) => Vec::new(),
            Err(error) => return Err(error),
        };
        if current == base {
            return Ok(());
        }
        let project_path = self.prefix.join(path).to_string_lossy().replace('\\', "/");
        let conflicts = self
            .conflicts
            .conflicts(&project_path, &base, ours, &current)
            .await;
        if conflicts.is_empty() {
            return Ok(());
        }
        tracing::info!(path = %project_path, conflicts = conflicts.len(), "a chat turn's write was refused: a definition it changes also changed since it read the file");
        Err(koteli_shared::error::RepoError::MergeConflict {
            path: path.to_path_buf(),
            details: format!(
                "{}; read the file again and redo your edit on what it holds now",
                conflicts.join("; ")
            ),
        })
    }
}

#[async_trait::async_trait]
impl Repository for EntityCheckedRepository {
    async fn read_file(
        &self,
        path: &std::path::Path,
    ) -> Result<Vec<u8>, koteli_shared::error::RepoError> {
        self.workspace.read_file(path).await
    }

    async fn file_len(
        &self,
        path: &std::path::Path,
    ) -> Result<Option<u64>, koteli_shared::error::RepoError> {
        self.workspace.file_len(path).await
    }

    async fn write_file(
        &self,
        path: &std::path::Path,
        content: &[u8],
    ) -> Result<(), koteli_shared::error::RepoError> {
        self.check(path, content).await?;
        self.workspace.write_file(path, content).await
    }

    async fn snapshot(
        &self,
        scope: &[PathBuf],
    ) -> Result<koteli_shared::event::RepoSnapshot, koteli_shared::error::RepoError> {
        self.workspace.snapshot(scope).await
    }

    async fn empty_snapshot(
        &self,
    ) -> Result<koteli_shared::event::RepoSnapshot, koteli_shared::error::RepoError> {
        self.workspace.empty_snapshot().await
    }

    async fn propose_change(
        &self,
        proposal: koteli_shared::event::ChangeProposal,
    ) -> Result<(), koteli_shared::error::RepoError> {
        self.workspace.propose_change(proposal).await
    }

    async fn commit(
        &self,
        proposal_id: koteli_shared::id::ProposalId,
    ) -> Result<koteli_shared::id::CommitId, koteli_shared::error::RepoError> {
        self.workspace.commit(proposal_id).await
    }

    async fn rollback(
        &self,
        snapshot: koteli_shared::event::RepoSnapshot,
    ) -> Result<(), koteli_shared::error::RepoError> {
        self.workspace.rollback(snapshot).await
    }

    async fn exists(
        &self,
        path: &std::path::Path,
    ) -> Result<bool, koteli_shared::error::RepoError> {
        self.workspace.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, koteli_shared::error::RepoError> {
        self.workspace.glob(pattern).await
    }

    async fn diff(
        &self,
        from: &koteli_shared::id::SnapshotId,
        to: &koteli_shared::id::SnapshotId,
    ) -> Result<Vec<koteli_shared::event::FileChange>, koteli_shared::error::RepoError> {
        self.workspace.diff(from, to).await
    }
}

#[async_trait]
impl TurnTransaction for ReloadingTransaction {
    async fn begin(&self) -> Result<(), String> {
        self.policy.reload().map_err(|error| error.to_string())?;
        self.inner.begin().await
    }

    async fn commit(&self) -> Result<(), String> {
        let Some(undo) = &self.undo else {
            return self.inner.commit().await;
        };
        // WHY: before the commit, while the base still holds the bytes the
        // turn replaces.
        let inverse = self
            .overlay
            .inverse_of_pending()
            .await
            .map_err(|error| error.to_string())?;
        self.inner.commit().await?;
        undo.store
            .record(
                &undo.conversation_id,
                &undo.turn_id,
                &undo.root,
                inverse,
                (undo.delegated)(),
            )
            .await;
        Ok(())
    }

    async fn rollback(&self) -> Result<(), String> {
        self.inner.rollback().await
    }
}

/// Definitions of the tools a turn granted `permissions` is offered.
///
/// For a client that estimates its context but never runs the tools — the
/// daemon runs them. They are built as a default turn's, in place over the
/// working tree with a host shell: probing a sandbox, creating a store, or
/// opening snapshots only to read definitions would be waste. A daemon adds more tools
/// to its turns, so they are counted too: `agent` under `read`, `run_checks`
/// for a grant that writes and runs commands, and `remember` under `write`.
/// What only the daemon's settings offer is not counted: `create_image`
/// (`[image]`), `run_coding_task` and `world_why` (`[subagents]
/// run_coding_task`), and the tools `[tools] extra` names.
pub fn tool_definitions(
    root_dir: &str,
    permissions: ToolPermissions,
) -> Result<Vec<ToolDef>, ToolSetupError> {
    composed_definitions(root_dir, permissions).map(load_tools::sent_definitions)
}

/// [`tool_definitions`] before any is held back: every tool the turn has.
fn composed_definitions(
    root_dir: &str,
    permissions: ToolPermissions,
) -> Result<Vec<ToolDef>, ToolSetupError> {
    // WHY in place, with no snapshots: a default turn's tools are what a
    // client counts (I-098 S4), and opening snapshots only to read
    // definitions would run `git`.
    let runtime = turn_workspace(
        root_dir,
        permissions,
        AgentShellMode::Host,
        None,
        TurnBase {
            in_place: Some(TurnInPlace { snapshots: None }),
            ..ChatWorkspaceStore::WorkingTreeOnly.into()
        },
        None,
        None,
    )
    .map(TurnWorkspace::into_runtime)?;
    Ok(runtime
        .tools()
        .iter()
        .map(|tool| tool.def())
        .chain(
            Some(agent::AgentKinds {
                explore: permissions.read,
                change: coding_task::delegation_granted(permissions),
            })
            .filter(|kinds| kinds.any())
            .map(agent::definition),
        )
        .chain(coding_task::delegation_granted(permissions).then(run_checks::definition))
        .chain(permissions.write.then(remember::definition))
        .collect())
}

/// Read-only web access, enabled only when the profile grants network egress.
///
/// `web_fetch` caches responses in `cache_dir`, so paging through a long page
/// and re-reading it later cost one request. The directory belongs to whoever
/// composed the tools — the daemon's project store, or a client's own session
/// store — and `None` disables the cache rather than guessing a location: a
/// client must never bring a project `.koteli` into being by reading a page.
fn web_tools(enabled: bool, cache_dir: Option<&Path>) -> Vec<Arc<dyn Tool>> {
    if !enabled {
        return Vec::new();
    }
    let fetch = match cache_dir {
        Some(dir) => WebFetch::with_cache(dir),
        None => WebFetch::new(),
    };
    vec![Arc::new(WebSearch::new()) as Arc<dyn Tool>, Arc::new(fetch)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I-099 S3: a size passes through the entity check, as a read does.
    #[tokio::test]
    async fn a_size_is_told_through_the_entity_checked_repository() {
        use koteli_infrastructure::repository::InMemoryRepository;
        use koteli_infrastructure::world_store::FileWorldStore;
        let home = tempfile::tempdir().unwrap();
        let live = Arc::new(InMemoryRepository::new());
        live.write_file(Path::new("notes.md"), b"old")
            .await
            .unwrap();
        let store = Arc::new(FileWorldStore::new(home.path().join("runtime")));
        let world = crate::world::WorldService::new(store.clone(), store, live.clone());
        let checked = EntityCheckedRepository {
            workspace: Arc::new(WorkspaceRepository::new(live.clone())),
            live,
            conflicts: Arc::new(world),
            prefix: PathBuf::new(),
        };

        assert_eq!(
            checked.file_len(Path::new("notes.md")).await.unwrap(),
            Some(3)
        );
    }

    /// T-511: a turn that writes in place keeps a file's date from before
    /// its write, but in a git repository.
    #[tokio::test]
    async fn a_turns_ledger_knows_the_files_dates_outside_a_git_repository() {
        let root = tempfile::tempdir().unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let file = std::fs::File::create(root.path().join("a.txt")).unwrap();
        file.set_modified(old).unwrap();
        let folder = root.path().join("folder");
        std::fs::create_dir(&folder).unwrap();

        assert_eq!(
            turn_ledger(root.path()).date_of(Path::new("a.txt")),
            Some(old)
        );
        assert_eq!(turn_ledger(root.path()).date_of(Path::new("none")), None);
        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::write(folder.join("b.txt"), b"b").unwrap();
        assert_eq!(turn_ledger(root.path()).date_of(Path::new("a.txt")), None);
        assert_eq!(turn_ledger(&folder).date_of(Path::new("b.txt")), None);
    }

    /// I-099 S3: a chat turn's `grep_code` over a real working tree never
    /// reads a file over its size limit, so a large file that sorts first
    /// neither holds its bytes in memory nor spends the read budget, and the
    /// search reaches the code after it.
    #[tokio::test]
    async fn a_turns_search_skips_an_oversized_file_unread() {
        let root = tempfile::tempdir().unwrap();
        let big = std::fs::File::create(root.path().join("a.bin")).unwrap();
        big.set_len(64 * 1024 * 1024 + 1).unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/b.rs"), "// needle\n").unwrap();
        let runtime = runtime_with(
            &root,
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: false,
            },
            AgentShellMode::Host,
        );
        let grep = runtime
            .iter()
            .find(|tool| tool.def().name == "grep_code")
            .expect("a read-only turn has grep_code");

        let result = grep.call(serde_json::json!({ "pattern": "needle" })).await;

        let koteli_core::tool::ToolResult::Text(text) = result else {
            panic!("expected text, got {result:?}");
        };
        assert_eq!(
            text,
            "1 match; searched 1 of 2 files:\nsrc/b.rs:1: // needle\n1 file not searched: a.bin (over the 1048576-byte limit)."
        );
    }

    #[tokio::test]
    async fn a_chat_write_of_a_definition_changed_since_the_turn_read_it_is_refused() {
        use koteli_infrastructure::repository::InMemoryRepository;
        use koteli_infrastructure::world_store::FileWorldStore;
        let home = tempfile::tempdir().unwrap();
        let live = Arc::new(InMemoryRepository::new());
        let read = "pub fn add() {}\npub fn sub() {}\n";
        live.write_file(Path::new("src/lib.rs"), read.as_bytes())
            .await
            .unwrap();
        live.write_file(Path::new("notes.md"), b"old")
            .await
            .unwrap();
        let store = Arc::new(FileWorldStore::new(home.path().join("runtime")));
        let world = crate::world::WorldService::new(store.clone(), store, live.clone());
        let workspace = Arc::new(WorkspaceRepository::new(live.clone()));
        let checked = EntityCheckedRepository {
            workspace: workspace.clone(),
            live: live.clone(),
            conflicts: Arc::new(world),
            prefix: PathBuf::new(),
        };
        checked.read_file(Path::new("src/lib.rs")).await.unwrap();
        checked.read_file(Path::new("notes.md")).await.unwrap();
        // Another task's commit changes `add` after the turn read the file.
        live.write_file(
            Path::new("src/lib.rs"),
            b"pub fn add() { let _ = 1; }\npub fn sub() {}\n",
        )
        .await
        .unwrap();
        live.write_file(Path::new("notes.md"), b"moved")
            .await
            .unwrap();

        let both = checked
            .write_file(
                Path::new("src/lib.rs"),
                b"pub fn add() { let _ = 2; }\npub fn sub() {}\n",
            )
            .await;
        let other = checked
            .write_file(
                Path::new("src/lib.rs"),
                b"pub fn add() {}\npub fn sub() { let _ = 3; }\n",
            )
            .await;
        let markdown = checked.write_file(Path::new("notes.md"), b"mine").await;

        match both {
            Err(koteli_shared::error::RepoError::MergeConflict { details, .. }) => {
                assert!(details.contains("add"), "{details}");
                assert!(
                    details
                        .ends_with("read the file again and redo your edit on what it holds now"),
                    "{details}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert!(
            other.is_ok(),
            "only `sub` changed on the turn's side: {other:?}"
        );
        assert!(markdown.is_ok(), "not a .rs file");
    }

    #[tokio::test]
    async fn a_chat_write_to_a_file_that_did_not_move_is_not_checked() {
        use koteli_infrastructure::repository::InMemoryRepository;
        let live = Arc::new(InMemoryRepository::new());
        live.write_file(Path::new("src/lib.rs"), b"pub fn add() {}\n")
            .await
            .unwrap();
        struct Refusing;
        #[async_trait::async_trait]
        impl koteli_core::world::EntityConflicts for Refusing {
            async fn conflicts(&self, _: &str, _: &[u8], _: &[u8], _: &[u8]) -> Vec<String> {
                vec!["always".into()]
            }
        }
        let workspace = Arc::new(WorkspaceRepository::new(live.clone()));
        let checked = EntityCheckedRepository {
            workspace,
            live,
            conflicts: Arc::new(Refusing),
            prefix: PathBuf::new(),
        };
        checked.read_file(Path::new("src/lib.rs")).await.unwrap();
        checked
            .live
            .write_file(Path::new("notes.md"), b"old")
            .await
            .unwrap();
        checked.read_file(Path::new("notes.md")).await.unwrap();
        checked
            .live
            .write_file(Path::new("notes.md"), b"moved")
            .await
            .unwrap();
        assert!(
            checked
                .write_file(Path::new("notes.md"), b"mine")
                .await
                .is_ok(),
            "only .rs files are compared"
        );

        assert!(
            checked
                .write_file(Path::new("src/lib.rs"), b"pub fn add() { 1; }\n")
                .await
                .is_ok()
        );
    }

    /// Compose the live interactive runtime over a throwaway working tree.
    ///
    /// WHY: `WorkingTreeOnly` keeps a permission assertion from also creating a
    /// `.koteli/store`, and these tests assert which tools a profile receives,
    /// not how the repository persists.
    fn runtime_with(
        root: &tempfile::TempDir,
        permissions: ToolPermissions,
        shell_mode: AgentShellMode,
    ) -> AgentToolRuntime {
        per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            permissions,
            shell_mode,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        )
        .unwrap()
    }

    fn tool_names(runtime: &AgentToolRuntime) -> Vec<String> {
        runtime.iter().map(|tool| tool.def().name).collect()
    }

    /// Render the planned table to tool names; the parity test's expectation.
    ///
    /// WHY here and not in production: production composes `Tool` objects
    /// from `TurnTool` identity (`planned.contains`), never from strings.
    /// Names exist only to compare against runtime `def().name`s.
    fn planned_names(permissions: ToolPermissions, shell_mode: AgentShellMode) -> Vec<String> {
        planned_turn_tools(permissions, shell_mode, false)
            .iter()
            .map(|tool| {
                match tool {
                    TurnTool::ReadFile => "read_file",
                    TurnTool::SearchFiles => "search_files",
                    TurnTool::GrepCode => "grep_code",
                    TurnTool::DataAnalyze => "data_analyze",
                    TurnTool::EditFile => "edit_file",
                    TurnTool::WriteFile => "write_file",
                    TurnTool::WebSearch => "web_search",
                    TurnTool::WebFetch => "web_fetch",
                    TurnTool::Bash => "bash",
                }
                .to_string()
            })
            .collect()
    }

    #[test]
    fn action_capable_tools_are_destructive_by_default() {
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime_with(
            &root,
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
            AgentShellMode::Host,
        );

        for tool in runtime.iter() {
            let def = tool.def();
            let action_capable = matches!(def.name.as_str(), "edit_file" | "write_file" | "bash");
            assert_eq!(
                def.is_destructive, action_capable,
                "{} destructiveness must match its ability to act",
                def.name
            );
        }
    }

    #[test]
    fn read_only_profiles_receive_no_write_or_bash_tools() {
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime_with(
            &root,
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: true,
            },
            AgentShellMode::Host,
        );
        let names = tool_names(&runtime);

        assert!(names.iter().any(|name| name == "read_file"));
        assert!(!names.iter().any(|name| name == "write_file"));
        assert!(!names.iter().any(|name| name == "edit_file"));
        assert!(!names.iter().any(|name| name == "bash"));
    }

    #[test]
    fn no_read_profile_receives_no_file_tools() {
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime_with(
            &root,
            ToolPermissions {
                read: false,
                write: false,
                bash: false,
                web: false,
            },
            AgentShellMode::Host,
        );

        assert!(tool_names(&runtime).is_empty());
    }

    #[test]
    fn bash_permission_without_a_shell_mode_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let outcome = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: false,
            },
            AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
            None,
        );

        let Err(error) = outcome else {
            panic!("bash permission without a shell mode must be rejected");
        };
        assert!(matches!(error, ToolSetupError::Sandbox(_)), "{error}");
    }

    #[test]
    fn web_tools_follow_the_web_permission() {
        let root = tempfile::tempdir().unwrap();
        let granted = runtime_with(
            &root,
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: true,
            },
            AgentShellMode::Host,
        );
        let denied = runtime_with(
            &root,
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: false,
            },
            AgentShellMode::Host,
        );

        assert!(tool_names(&granted).contains(&"web_search".to_string()));
        assert!(tool_names(&granted).contains(&"web_fetch".to_string()));
        assert!(
            !tool_names(&denied)
                .iter()
                .any(|name| name.starts_with("web_"))
        );
    }

    /// I-103 S2: a client counts what a turn's first request sends, the
    /// held-back tools named in `load_tools` and not sent in full.
    #[test]
    fn definitions_count_held_back_tools_only_in_the_loader() {
        let root = tempfile::tempdir().unwrap();
        let defs = tool_definitions(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
        )
        .unwrap();
        let names: Vec<&str> = defs.iter().map(|def| def.name.as_str()).collect();
        for held in [
            "search_files",
            "web_search",
            "web_fetch",
            "run_checks",
            "remember",
            "agent",
        ] {
            assert!(!names.contains(&held), "{held} sent in full: {names:?}");
        }
        let loader = defs
            .iter()
            .find(|def| def.name == load_tools::LOAD_TOOLS_TOOL)
            .unwrap_or_else(|| panic!("no loader: {names:?}"));
        assert!(
            loader.description.contains("- remember: keep a line"),
            "{}",
            loader.description
        );
        // I-103 S17: no turn outside the scenarios that ask for agents
        // called it in 142 runs, and its definition was a third of them all.
        assert!(
            loader
                .description
                .contains("- agent: hand work to agents that run beside this turn"),
            "{}",
            loader.description
        );
    }

    #[test]
    fn definitions_offer_explore_where_reads_and_change_where_writes_and_commands_are_granted() {
        let root = tempfile::tempdir().unwrap();
        let root_text = root.path().to_string_lossy();
        let grant = |read, write, bash| ToolPermissions {
            read,
            write,
            bash,
            web: false,
        };
        // The kinds the `agent` definition offers, or `None` without it.
        let kinds = |read, write, bash| {
            composed_definitions(&root_text, grant(read, write, bash))
                .unwrap()
                .into_iter()
                .find(|def| def.name == agent::AGENT_TOOL)
                .map(|def| def.input_schema["properties"]["kind"]["enum"].clone())
        };
        let coding_task_defs = composed_definitions(&root_text, grant(true, true, true))
            .unwrap()
            .into_iter()
            .filter(|def| def.name == coding_task::CODING_TASK_TOOL)
            .count();

        assert_eq!(
            kinds(true, true, true),
            Some(serde_json::json!(["explore", "change"]))
        );
        assert_eq!(
            coding_task_defs, 0,
            "run_coding_task is offered only under [subagents] run_coding_task (ADR-0024 Decision 6)"
        );
        // A change agent writes and runs commands, so write alone is not
        // enough, and neither is execute alone; an explorer only reads.
        assert_eq!(
            kinds(true, true, false),
            Some(serde_json::json!(["explore"]))
        );
        assert_eq!(
            kinds(true, false, true),
            Some(serde_json::json!(["explore"]))
        );
        assert_eq!(
            kinds(true, false, false),
            Some(serde_json::json!(["explore"]))
        );
        assert_eq!(kinds(false, false, false), None);
        assert!(
            !tool_names(&runtime_with(
                &root,
                grant(true, true, true),
                AgentShellMode::Host
            ))
            .contains(&agent::AGENT_TOOL.to_owned()),
            "composition alone never runs it; only a daemon turn adds it"
        );
    }

    /// I-098 S4: a client counts the `bash` a default turn is offered, the
    /// one that runs in the project.
    #[test]
    fn definitions_describe_the_bash_of_a_turn_in_the_project() {
        let root = tempfile::tempdir().unwrap();
        let bash = tool_definitions(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: false,
            },
        )
        .unwrap()
        .into_iter()
        .find(|def| def.name == "bash")
        .expect("bash is offered");
        assert!(
            bash.description
                .starts_with("Run a shell command in the project directory"),
            "{}",
            bash.description
        );
    }

    /// I-098 A4: the client counts the default set; the tools only
    /// `[tools] extra` offers are the daemon's to add.
    #[test]
    fn definitions_count_no_tool_only_tools_extra_offers() {
        let root = tempfile::tempdir().unwrap();
        let root_text = root.path().to_string_lossy();
        let names: Vec<String> = tool_definitions(
            &root_text,
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
        )
        .unwrap()
        .into_iter()
        .map(|def| def.name)
        .collect();

        for extra in [
            ExtraTool::FindSymbol,
            ExtraTool::FindReferences,
            ExtraTool::CallGraph,
            ExtraTool::ModuleGraph,
            ExtraTool::DataAnalyze,
            ExtraTool::DescribeImage,
        ] {
            assert!(!names.iter().any(|name| name == extra.name()), "{names:?}");
        }
        assert!(names.iter().any(|name| name == "read_file"), "{names:?}");
    }

    #[test]
    fn built_in_names_are_every_tool_a_daemon_turn_can_offer() {
        let mut composable: Vec<String> = planned_names(
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
            AgentShellMode::Host,
        );
        // WHY: `[tools] extra` offers it beside the planned set.
        composable.push(ExtraTool::DataAnalyze.name().to_owned());
        composable.extend(
            crate::code_graph::definitions()
                .into_iter()
                .map(|def| def.name),
        );
        composable.push(image::definition().name);
        composable.push("create_image".into());
        composable.push(coding_task::CODING_TASK_TOOL.to_owned());
        composable.push(run_checks::RUN_CHECKS_TOOL.to_owned());
        composable.push(remember::REMEMBER_TOOL.to_owned());
        composable.push(agent::AGENT_TOOL.to_owned());
        // WHY: a daemon turn adds it when it holds a tool back (I-103 S2).
        composable.push(load_tools::LOAD_TOOLS_TOOL.to_owned());
        composable.sort();
        let mut listed: Vec<String> = BUILT_IN_TURN_TOOLS
            .iter()
            .map(|name| (*name).into())
            .collect();
        listed.sort();

        assert_eq!(listed, composable);
    }

    #[test]
    fn command_tools_come_only_with_bash() {
        let root = tempfile::tempdir().unwrap();
        let configs = [CommandToolConfig {
            name: "convert_units".into(),
            description: "Convert units.".into(),
            program: "python3".into(),
            args: vec!["{value}".into()],
            parameters: [("value".to_owned(), "A quantity".to_owned())].into(),
            timeout_secs: None,
            destructive: None,
        }];
        let offered = |bash| {
            let workspace = turn_workspace(
                &root.path().to_string_lossy(),
                ToolPermissions {
                    read: true,
                    write: true,
                    bash,
                    web: false,
                },
                AgentShellMode::Host,
                None,
                ChatWorkspaceStore::WorkingTreeOnly.into(),
                None,
                None,
            )
            .unwrap();
            command_turn_tools(workspace.shell(), &configs)
                .iter()
                .map(|tool| tool.def().name)
                .collect::<Vec<_>>()
        };

        assert_eq!(offered(true), ["convert_units"]);
        assert!(offered(false).is_empty());
    }

    #[test]
    fn catalog_matches_runtime_for_permission_matrix() {
        let root = tempfile::tempdir().unwrap();
        let matrix = [
            (true, true, true, true),
            (true, true, false, true),
            (true, false, false, true),
            (true, false, false, false),
            (false, true, false, true),
            (false, false, false, false),
        ];
        for (read, write, bash, web) in matrix {
            let permissions = ToolPermissions {
                read,
                write,
                bash,
                web,
            };
            let runtime = runtime_with(&root, permissions, AgentShellMode::Host);
            let mut expected = planned_names(permissions, AgentShellMode::Host);
            expected.sort();
            let mut actual = tool_names(&runtime);
            actual.sort();
            assert_eq!(
                actual, expected,
                "catalog must match runtime for {permissions:?}"
            );
        }
    }

    #[test]
    fn web_tools_are_read_only_and_need_no_confirmation() {
        for tool in web_tools(true, None) {
            let def = tool.def();

            assert!(!def.is_destructive, "{} must not be destructive", def.name);
            assert!(!tool.requires_confirmation(&serde_json::json!({})));
        }
    }

    #[test]
    fn host_shell_marks_risky_confirmations_with_warning() {
        let root = tempfile::tempdir().unwrap();
        let runtime = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
            AgentShellMode::Host,
            None,
            ChatWorkspaceStore::Project,
            None,
            None,
        )
        .unwrap();
        let bash = runtime
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap()
            .def();

        assert!(bash.is_destructive);
        assert!(bash.description.contains("UNTRUSTED HOST COMMAND"));
        assert!(
            bash.description
                .contains("cannot be detected or rolled back")
        );
        let bash_tool = runtime
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap();
        assert!(!bash_tool.requires_confirmation(&serde_json::json!({
            "command": "cargo test --workspace"
        })));
        assert!(bash_tool.requires_confirmation(&serde_json::json!({
            "command": "rm -rf src"
        })));
    }

    /// I-087 D1: a turn composed to confirm each command asks before every
    /// `bash` call, even one the shell's risk check runs unasked, and its
    /// `bash` is otherwise the same tool; without it the risk check decides.
    #[test]
    fn a_turn_that_confirms_each_command_asks_before_every_bash_call() {
        let compose = |confirm_each_command| {
            let root = tempfile::tempdir().unwrap();
            let workspace = turn_workspace(
                &root.path().to_string_lossy(),
                ToolPermissions {
                    read: true,
                    write: true,
                    bash: true,
                    web: false,
                },
                AgentShellMode::Host,
                None,
                TurnBase {
                    confirm_each_command,
                    ..ChatWorkspaceStore::Project.into()
                },
                None,
                None,
            )
            .unwrap();
            (root, workspace)
        };
        let unasked = serde_json::json!({ "command": "cargo test --workspace" });

        let (_root, confirming) = compose(true);
        let bash = confirming
            .tools
            .iter()
            .find(|tool| tool.def().name == "bash")
            .expect("a bash tool");
        assert!(bash.requires_confirmation(&unasked));
        assert!(bash.def().description.contains("UNTRUSTED HOST COMMAND"));
        let read = confirming
            .tools
            .iter()
            .find(|tool| tool.def().name == "read_file")
            .expect("a read_file tool");
        assert!(
            !read.requires_confirmation(&serde_json::json!({ "path": "a.rs" })),
            "a tool other than bash asks"
        );

        let (_root, classified) = compose(false);
        let bash = classified
            .tools
            .iter()
            .find(|tool| tool.def().name == "bash")
            .expect("a bash tool");
        assert!(!bash.requires_confirmation(&unasked));
    }

    /// I-103 S12c: a turn, staged or in place, does not replace a file one of
    /// its agents changed since it read it; the agent, whose conversation is
    /// its own, writes on over what it wrote itself.
    #[tokio::test]
    async fn a_turn_does_not_replace_what_its_agent_changed_since_it_read_it() {
        use koteli_core::tool::ToolResult;
        let call = async |tools: &[Arc<dyn Tool>], name: &str, args: serde_json::Value| {
            let tool = tools.iter().find(|tool| tool.def().name == name).unwrap();
            tool.call(args).await
        };
        let write = |text: &str| serde_json::json!({ "path": "a.rs", "content": text });
        for in_place in [false, true] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("a.rs"), "one\n").unwrap();
            let workspace = turn_workspace(
                &root.path().to_string_lossy(),
                ToolPermissions::default(),
                AgentShellMode::Disabled,
                None,
                TurnBase {
                    in_place: in_place.then_some(TurnInPlace { snapshots: None }),
                    ..ChatWorkspaceStore::WorkingTreeOnly.into()
                },
                None,
                None,
            )
            .unwrap();
            let agent = workspace.part_tools().for_files(
                &["a.rs".into()],
                &KeptOutside::default(),
                SeenFiles::default(),
            );
            let read = serde_json::json!({ "path": "a.rs" });

            call(&workspace.tools, "read_file", read.clone()).await;
            call(&agent, "read_file", read.clone()).await;
            for text in ["agent's\n", "agent's own\n"] {
                let wrote = call(&agent, "write_file", write(text)).await;
                assert!(matches!(wrote, ToolResult::Text(_)), "{wrote:?}");
            }
            let refused = call(&workspace.tools, "write_file", write("turn's\n")).await;
            assert!(
                matches!(&refused, ToolResult::Error(message) if message.contains("changed since")),
                "in place {in_place}: {refused:?}"
            );
            let kept = workspace.writer().read_file(Path::new("a.rs")).await;
            assert_eq!(kept.unwrap(), b"agent's own\n", "in place {in_place}");

            call(&workspace.tools, "read_file", read).await;
            let wrote = call(&workspace.tools, "write_file", write("turn's\n")).await;
            assert!(matches!(wrote, ToolResult::Text(_)), "{wrote:?}");
        }
    }

    /// I-103 S14: a file a command showed whole counts as read by the
    /// conversation whose command it was, the turn's or an agent's, staged or
    /// in place: `write_file` replaces it, but not once another program has
    /// changed it, though all that is left of it was in what was shown. A
    /// staged turn's commit takes the write over the version last shown.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_a_command_showed_whole_is_replaced_until_it_changes() {
        use koteli_core::tool::ToolResult;
        for in_place in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let put = |name: &str, text: &str| std::fs::write(root.path().join(name), text);
            put("turns.rs", "one\ntwo\n").unwrap();
            put("agents.rs", "one\ntwo\n").unwrap();
            // WHY with snapshots: an agent's command in place needs them.
            let excludes = koteli_infrastructure::tools::policy_text(root.path()).unwrap();
            let snapshots =
                ProjectSnapshots::open(root.path(), &state.path().join("snapshots"), &excludes)
                    .await
                    .unwrap();
            let workspace = turn_workspace(
                &root.path().to_string_lossy(),
                ToolPermissions {
                    bash: true,
                    ..ToolPermissions::default()
                },
                AgentShellMode::Host,
                None,
                TurnBase {
                    in_place: in_place.then(|| TurnInPlace {
                        snapshots: Some(Arc::new(snapshots)),
                    }),
                    ..ChatWorkspaceStore::WorkingTreeOnly.into()
                },
                None,
                None,
            )
            .unwrap();
            let agent = workspace.part_tools().for_files(
                &["agents.rs".into()],
                &KeptOutside::default(),
                SeenFiles::default(),
            );
            let (turn, writer) = (workspace.tools.clone(), workspace.writer());
            let runtime = workspace.into_runtime();
            let transaction = runtime.transaction().unwrap();
            transaction.begin().await.unwrap();
            let call = async |tools: &[Arc<dyn Tool>], name: &str, args: serde_json::Value| {
                let tool = tools.iter().find(|tool| tool.def().name == name).unwrap();
                match tool.call(args).await {
                    ToolResult::Text(text) => text,
                    ToolResult::Error(message) => format!("refused: {message}"),
                }
            };
            for (tools, file) in [(&agent, "agents.rs"), (&turn, "turns.rs")] {
                let write = serde_json::json!({ "path": file, "content": "mine\n" });
                let cat = serde_json::json!({ "command": format!("cat {file}") });
                let of = format!("{file}, in place {in_place}");

                let unread = call(tools, "write_file", write.clone()).await;
                assert!(unread.contains("has not read it"), "{of}: {unread}");

                let shown = call(tools, "bash", cat.clone()).await;
                assert!(shown.contains("one\ntwo"), "{of}: {shown}");
                put(file, "one\n").unwrap();
                let changed = call(tools, "write_file", write.clone()).await;
                assert!(changed.contains("changed since"), "{of}: {changed}");
                let kept = writer.read_file(Path::new(file)).await;
                assert_eq!(kept.unwrap(), b"one\n", "{of}");

                put(file, "one\nthree\n").unwrap();
                call(tools, "bash", cat).await;
                if file == "agents.rs" {
                    let turns = call(&turn, "write_file", write.clone()).await;
                    assert!(turns.contains("has not read it"), "{of}: {turns}");
                }
                let wrote = call(tools, "write_file", write).await;
                assert!(wrote.starts_with("wrote"), "{of}: {wrote}");
            }
            transaction.commit().await.unwrap();
            for file in ["agents.rs", "turns.rs"] {
                let landed = std::fs::read_to_string(root.path().join(file)).unwrap();
                assert_eq!(landed, "mine\n", "{file}, in place {in_place}");
            }
        }
    }

    /// A project turn over `root` that records into `store` as `turn_id`.
    fn undoable_turn(
        root: &tempfile::TempDir,
        store: &crate::chat_undo::UndoStore,
        turn_id: &str,
        delegated: bool,
    ) -> (Arc<WorkspaceRepository>, AgentToolRuntime) {
        let workspace = turn_workspace(
            &root.path().to_string_lossy(),
            ToolPermissions::default(),
            AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::Project.into(),
            None,
            None,
        )
        .unwrap();
        let overlay = workspace.overlay().clone();
        let runtime = workspace.into_runtime_with_undo(UndoTarget {
            store: store.clone(),
            conversation_id: "conversation".into(),
            turn_id: turn_id.into(),
            root: root.path().to_path_buf(),
            delegated: Box::new(move || delegated),
        });
        (overlay, runtime)
    }

    /// Records the chat-turn commits it is told of.
    #[derive(Default)]
    struct HeardCommits(std::sync::Mutex<Vec<(String, Vec<String>)>>);

    #[async_trait]
    impl koteli_core::snapshot_pins::CommitListener for HeardCommits {
        async fn chat_committed(
            &self,
            session: String,
            files: Vec<koteli_core::snapshot_pins::CommittedFile>,
        ) {
            let paths = files.into_iter().map(|file| file.path).collect();
            self.0.lock().unwrap().push((session, paths));
        }
    }

    #[tokio::test]
    async fn a_pinned_turn_in_a_subdirectory_holds_a_running_workers_reads_until_it_advances() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("sub")).unwrap();
        std::fs::write(project.path().join("sub/notes.md"), b"before").unwrap();
        let registry = PinRegistry::new();
        let heard = Arc::new(HeardCommits::default());
        assert!(registry.set_listener(heard.clone()));
        // A task worker reading the project from its root.
        let worker = Arc::new(WorkspaceRepository::new(Arc::new(
            WorkingTreeRepository::new(project.path().to_path_buf()),
        )));
        registry
            .overlays()
            .write()
            .await
            .insert(AgentId::new(), worker.clone());
        let read = |overlay: Arc<WorkspaceRepository>| async move {
            overlay
                .read_file(Path::new("sub/notes.md"))
                .await
                .map(|bytes| String::from_utf8(bytes).unwrap())
                .unwrap()
        };
        assert_eq!(read(worker.clone()).await, "before");

        let workspace = turn_workspace(
            &project.path().join("sub").to_string_lossy(),
            ToolPermissions::default(),
            AgentShellMode::Disabled,
            None,
            TurnBase {
                project_root: None,
                store: ChatWorkspaceStore::WorkingTreeOnly,
                store_dir: None,
                staging_root: None,
                pins: Some(ChatPins {
                    registry,
                    session: "chat-1".into(),
                    prefix: PathBuf::from("sub"),
                    conflicts: None,
                }),
                audit: None,
                validation_commands: Vec::new(),
                confirm_each_command: false,
                data_analyze: false,
                in_place: None,
                seen: SeenFiles::default(),
            },
            None,
            None,
        )
        .unwrap();
        let overlay = workspace.overlay().clone();
        let runtime = workspace.into_runtime();
        let transaction = runtime.transaction().unwrap();
        transaction.begin().await.unwrap();
        overlay
            .write_file(Path::new("notes.md"), b"after")
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        assert_eq!(
            std::fs::read(project.path().join("sub/notes.md")).unwrap(),
            b"after"
        );
        assert_eq!(read(worker.clone()).await, "before", "pinned for the turn");
        assert_eq!(worker.advance().unwrap().read, ["sub/notes.md"]);
        assert_eq!(read(worker).await, "after");
        assert_eq!(
            *heard.0.lock().unwrap(),
            [("chat-1".to_string(), vec!["sub/notes.md".to_string()])]
        );
    }

    /// A daemon turn's `bash` and the executor its command tools share both
    /// record policy refusals with the turn's recorder; a turn without one
    /// records nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_turns_shell_and_command_tools_record_policy_refusals() {
        use koteli_shared::event::{DecisionPoint, Event};

        let bus = Arc::new(koteli_core::event::EventBus::new());
        let decisions = |bus: Arc<koteli_core::event::EventBus>| async move {
            bus.replay(koteli_core::event::EventCursor::new(0))
                .await
                .unwrap()
                .records
                .into_iter()
                .filter_map(|record| match record.event {
                    Event::SecurityDecision(decision) => Some(decision),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let compose = |root: &Path, audit: Option<DecisionRecorder>| {
            turn_workspace(
                &root.to_string_lossy(),
                ToolPermissions {
                    read: true,
                    write: true,
                    bash: true,
                    web: false,
                },
                AgentShellMode::Host,
                None,
                TurnBase {
                    project_root: None,
                    store: ChatWorkspaceStore::WorkingTreeOnly,
                    store_dir: None,
                    staging_root: None,
                    pins: None,
                    audit,
                    validation_commands: Vec::new(),
                    confirm_each_command: false,
                    data_analyze: false,
                    in_place: None,
                    seen: SeenFiles::default(),
                },
                None,
                None,
            )
            .unwrap()
        };
        let root = tempfile::tempdir().unwrap();
        let recorder = DecisionRecorder::new(bus.clone()).for_session("conv-1");
        let workspace = compose(root.path(), Some(recorder));
        let bash = workspace
            .tools
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap()
            .clone();

        let refused = bash
            .call(serde_json::json!({ "command": "mkfs /dev/null" }))
            .await;
        assert!(
            matches!(refused, koteli_core::tool::ToolResult::Error(_)),
            "{refused:?}"
        );
        workspace
            .shell()
            .unwrap()
            .execute(
                koteli_infrastructure::tools::Invocation::Program {
                    program: "cat".into(),
                    args: vec!["../outside".into()],
                },
                None,
                std::time::Duration::from_secs(5),
            )
            .await
            .unwrap_err();

        let recorded = decisions(bus.clone()).await;
        let subjects: Vec<_> = recorded
            .iter()
            .map(|decision| (decision.point, decision.subject.as_str()))
            .collect();
        assert_eq!(
            subjects,
            [
                (DecisionPoint::ShellPolicy, "bash"),
                (DecisionPoint::ShellPolicy, "cat")
            ]
        );
        assert!(
            recorded
                .iter()
                .all(|decision| decision.session.as_deref() == Some("conv-1"))
        );

        let unrecorded = compose(root.path(), None);
        let bash = unrecorded
            .tools
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap()
            .clone();
        bash.call(serde_json::json!({ "command": "mkfs /dev/null" }))
            .await;
        assert_eq!(decisions(bus).await.len(), 2, "no recorder, no record");
    }

    #[tokio::test]
    async fn a_committed_turn_leaves_what_takes_it_back() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("notes.md"), b"before").unwrap();
        let store = crate::chat_undo::UndoStore::default();
        let (overlay, runtime) = undoable_turn(&root, &store, "t1", true);
        let transaction = runtime.transaction().unwrap();
        transaction.begin().await.unwrap();
        overlay
            .write_file(Path::new("notes.md"), b"after")
            .await
            .unwrap();
        overlay
            .write_file(Path::new("made.md"), b"new")
            .await
            .unwrap();
        transaction.commit().await.unwrap();
        assert_eq!(
            std::fs::read(root.path().join("notes.md")).unwrap(),
            b"after"
        );

        let outcome = store.undo("conversation", "t1").await.unwrap();
        assert_eq!(outcome.reverted, vec!["made.md", "notes.md"]);
        assert!(outcome.delegated_kept);
        assert_eq!(
            std::fs::read(root.path().join("notes.md")).unwrap(),
            b"before"
        );
        assert!(!root.path().join("made.md").exists());
    }

    #[tokio::test]
    async fn rolled_back_and_unchanged_turns_leave_no_record() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::chat_undo::UndoStore::default();
        let (overlay, runtime) = undoable_turn(&root, &store, "failed", false);
        let transaction = runtime.transaction().unwrap();
        transaction.begin().await.unwrap();
        overlay
            .write_file(Path::new("draft.md"), b"draft")
            .await
            .unwrap();
        transaction.rollback().await.unwrap();

        let (_overlay, runtime) = undoable_turn(&root, &store, "quiet", false);
        let transaction = runtime.transaction().unwrap();
        transaction.begin().await.unwrap();
        transaction.commit().await.unwrap();

        // A later record would refuse these as older; none exists.
        for turn in ["failed", "quiet"] {
            assert_eq!(
                store.undo("conversation", turn).await.unwrap(),
                crate::chat_undo::UndoOutcome::default()
            );
        }
        assert!(!root.path().join("draft.md").exists());
    }
}
