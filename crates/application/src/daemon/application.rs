//! Immutable daemon application facade consumed by transport controllers.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use koteli_core::runtime::RuntimeHandle;
use koteli_infrastructure::event_journal::FileEventJournal;
use koteli_protocol::DaemonStatusResult;

use crate::ApplicationBehaviorFactory;
use crate::workspace::WorkspaceService;

use super::tasks::map_runtime_error;
use super::{
    AgentService, ChatService, DaemonApplicationError, EventService, GraphService, ProviderHealth,
    TaskService,
};

#[derive(Clone)]
pub struct DaemonStatusSettings {
    pub project_root: PathBuf,
    pub llm_provider: String,
    pub llm_model: Option<String>,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    /// The agent profile clients start a new conversation with.
    pub default_agent: String,
    /// What models cost; tasks are costed at these when read.
    pub prices: Arc<koteli_core::usage::PriceTable>,
}

/// Why a daemon answers no world request (I-098 S5), in the words its
/// clients use for the lists it keeps empty (I-101 M2).
const NO_WORLD: &str = koteli_protocol::wording::NO_CODING_TASKS;

pub struct DaemonApplication {
    /// The task runtime, built only under `[subagents] run_coding_task =
    /// true` (I-098 S5); without it no task runs and none is listed.
    runtime: Option<RuntimeHandle>,
    tasks: TaskService,
    agents: AgentService,
    chat: ChatService,
    events: EventService,
    graph: GraphService,
    workspaces: WorkspaceService,
    /// Lists usable providers' models (I-082 S7).
    models: Arc<super::ModelCatalogService>,
    provider_health: Arc<ProviderHealth>,
    behaviors: Arc<ApplicationBehaviorFactory>,
    status: DaemonStatusSettings,
    started_at: Instant,
    /// The durable event journal, read for its failed appends; `None` when
    /// events are kept in memory only.
    event_journal: Option<Arc<FileEventJournal>>,
    /// The OTLP trace exporter, when an endpoint is configured (I-042);
    /// dropped with the application, which stops it.
    trace_export: Option<super::TraceExport>,
    /// The project memory (I-054); `None` when state is not kept.
    memory: Option<Arc<dyn koteli_core::memory::MemoryStore>>,
    /// What the user taught (ADR-0019); `None` when no home holds it.
    taught: Option<crate::taught_memory::TaughtMemory>,
    /// The koteli home and project root skills are found from (ADR-0020).
    skill_folders: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// The MCP servers the chat turns run, shared with them (ADR-0021).
    mcp: Option<Arc<koteli_infrastructure::mcp::McpServers>>,
    /// The Semantic World (I-055); `None` when state is not kept.
    world: Option<crate::world::WorldService>,
    /// This daemon's node identity (I-058 S2), made when first needed
    /// (I-098 S5).
    node: Option<crate::peers::DaemonNode>,
    /// Its peer links (I-059 S2); `None` without a home to keep them in.
    peers: Option<crate::peers::PeerService>,
    /// Requests that carry an idempotency key (I-059 S4a); in memory only
    /// without a home.
    idempotency: crate::idempotency::Idempotency,
}

impl DaemonApplication {
    pub(crate) fn new(
        runtime: Option<RuntimeHandle>,
        events: EventService,
        provider_health: Arc<ProviderHealth>,
        behaviors: Arc<ApplicationBehaviorFactory>,
        workspaces: WorkspaceService,
        status: DaemonStatusSettings,
        chat: ChatService,
    ) -> Self {
        // WHY the workspaces' base: it is the project repository, so a
        // merged task's committed files are read where they were committed.
        let tasks = match &runtime {
            Some(runtime) => TaskService::new(runtime.clone()),
            None => TaskService::with_runtime(Arc::new(super::tasks::NoTaskRuntime)),
        }
        .with_repository(workspaces.base())
        .with_plans(behaviors.plans())
        .with_resumes(behaviors.resumes())
        .with_prices(status.prices.clone());
        // WHY here: a conversation's ledger is read from the tasks this
        // service lists (I-069).
        let chat = chat.with_task_ledger(tasks.clone());
        // WHY no key or home here: the bootstrap replaces this with the
        // daemon's resolved provider and its `~/.koteli` logins.
        let models = Arc::new(super::ModelCatalogService::new(
            super::DaemonProvider {
                provider: status.llm_provider.clone(),
                model: status.llm_model.clone(),
                ..super::DaemonProvider::default()
            },
            None,
        ));
        Self {
            models,
            graph: GraphService::start(events.clone(), tasks.clone(), None),
            tasks,
            agents: AgentService::new(runtime.clone(), behaviors.clone()),
            chat,
            runtime,
            events,
            workspaces,
            provider_health,
            behaviors,
            status,
            started_at: Instant::now(),
            event_journal: None,
            trace_export: None,
            memory: None,
            taught: None,
            skill_folders: None,
            mcp: None,
            world: None,
            node: None,
            peers: None,
            idempotency: crate::idempotency::Idempotency::default(),
        }
    }

    /// List the project memory kept in `memory`.
    pub(crate) fn with_memory(mut self, memory: Arc<dyn koteli_core::memory::MemoryStore>) -> Self {
        self.memory = Some(memory);
        self
    }

    /// List and remove what the user taught, kept in `taught`'s files.
    pub(crate) fn with_taught_memory(mut self, taught: crate::taught_memory::TaughtMemory) -> Self {
        self.taught = Some(taught);
        self
    }

    /// List the skills found from `koteli_home` and `project_root`, as a
    /// turn here finds them.
    pub(crate) fn with_skill_folders(
        mut self,
        koteli_home: &std::path::Path,
        project_root: &std::path::Path,
    ) -> Self {
        self.skill_folders = Some((koteli_home.to_path_buf(), project_root.to_path_buf()));
        self
    }

    /// List `servers`, the ones the chat turns run.
    pub(crate) fn with_mcp(mut self, servers: Arc<koteli_infrastructure::mcp::McpServers>) -> Self {
        self.mcp = Some(servers);
        self
    }

    /// Report `node` in status and check grant tokens against it.
    pub(crate) fn with_node(mut self, node: crate::peers::DaemonNode) -> Self {
        self.node = Some(node);
        self
    }

    /// This daemon's node id, its identity made now when none is: a peer's
    /// pairing prints it (I-098 S5).
    pub fn node_for_pairing(&self) -> Result<String, DaemonApplicationError> {
        let node = self.node.as_ref().ok_or_else(|| {
            DaemonApplicationError::NotFound("this daemon has no node identity".into())
        })?;
        node.made().map(|node| node.node_id).map_err(|error| {
            DaemonApplicationError::Internal(format!(
                "this daemon's node identity cannot be made: {error}"
            ))
        })
    }

    /// Answer peer requests and ask peers through `peers`.
    pub(crate) fn with_idempotency(mut self, idempotency: crate::idempotency::Idempotency) -> Self {
        self.idempotency = idempotency;
        self
    }

    /// The keyed requests this daemon ran (I-059 S4a).
    pub fn idempotency(&self) -> &crate::idempotency::Idempotency {
        &self.idempotency
    }

    pub(crate) fn with_peers(mut self, peers: crate::peers::PeerService) -> Self {
        self.peers = Some(peers);
        self
    }

    fn peer_service(&self) -> Result<&crate::peers::PeerService, DaemonApplicationError> {
        self.peers.as_ref().ok_or_else(|| {
            DaemonApplicationError::NotFound(
                "this daemon keeps no peers (no state directory)".into(),
            )
        })
    }

    /// Run the task a peer signed `request` for, on a connection whose client
    /// token is labelled `token_label` (I-059 S2).
    pub async fn peer_run_task(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
        idempotency_key: Option<&str>,
    ) -> Result<koteli_protocol::PeerTaskResult, DaemonApplicationError> {
        let peers = self.peer_service()?;
        // WHY verified before the kept answer is looked up: a repeat must
        // prove the same peer sent it, as the first did (I-059 S4a).
        let request = peers.verify(token_label, request)?;
        let Some(key) = idempotency_key else {
            return peers.run_verified(request).await;
        };
        if !koteli_protocol::valid_idempotency_key(key) {
            return Err(DaemonApplicationError::InvalidInput(
                "invalid idempotency_key: 1 to 128 characters of A-Z a-z 0-9 . _ : -".into(),
            ));
        }
        let scope = format!("peer:{}", request.from_node);
        let method = koteli_protocol::RpcMethod::PeerRunTask.as_str();
        match self.idempotency.begin(&scope, method, key).await {
            crate::idempotency::Begin::Answered(result) => {
                tracing::info!(peer = %request.from_node, "a resent peer task was answered from its first run");
                serde_json::from_value(result)
                    .map_err(|error| DaemonApplicationError::Internal(error.to_string()))
            }
            crate::idempotency::Begin::Run(ticket) => {
                let answer = peers.run_verified(request).await;
                ticket.finish(
                    answer
                        .as_ref()
                        .ok()
                        .and_then(|answer| serde_json::to_value(answer).ok()),
                );
                answer
            }
        }
    }

    /// The ids of `from`'s tasks (session `peer:<from>`) and their sub-tasks.
    async fn peer_tasks(
        &self,
        from: &str,
    ) -> Result<std::collections::HashSet<String>, DaemonApplicationError> {
        Ok(crate::peers::asked_tasks(
            &self.tasks.list_tasks().await?,
            from,
        ))
    }

    /// The task a peer's signed `request` names, when the peer asked for it
    /// (I-059 S3).
    pub async fn peer_read_task(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
    ) -> Result<koteli_protocol::TaskSummary, DaemonApplicationError> {
        let request = self.peer_service()?.verify(token_label, request)?;
        let task_id = request
            .body
            .get("task_id")
            .and_then(|id| id.as_str())
            .unwrap_or_default()
            .to_owned();
        // WHY NotFound, not PermissionDenied, for another's task: a peer
        // must not learn which task ids exist here.
        if !self
            .peer_tasks(&request.from_node)
            .await?
            .contains(&task_id)
        {
            return Err(DaemonApplicationError::NotFound(format!(
                "no task {task_id} of this peer"
            )));
        }
        self.tasks.get_task(super::parse_task_id(&task_id)?).await
    }

    /// The journal records about a peer's tasks from its request's cursor
    /// (I-059 S3).
    pub async fn peer_read_events(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
    ) -> Result<koteli_protocol::PeerEventsResult, DaemonApplicationError> {
        // WHY pages until enough match or the journal ends: the asker's
        // records are a few among everything else this node did.
        const PAGE: usize = 500;
        const MATCHES: usize = 200;
        let request = self.peer_service()?.verify(token_label, request)?;
        let mut cursor = request
            .body
            .get("cursor")
            .and_then(|cursor| cursor.as_u64())
            .unwrap_or(0);
        let ours = self.peer_tasks(&request.from_node).await?;
        let mut records = Vec::new();
        loop {
            let (page, next) = self
                .events
                .records_from(cursor, PAGE)
                .await
                .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
            let read = page.len();
            let base = next - read as u64;
            for (index, record) in page.into_iter().enumerate() {
                if record
                    .event
                    .task_id()
                    .is_some_and(|task| ours.contains(&task.to_string()))
                {
                    records.push(record);
                    if records.len() == MATCHES {
                        return Ok(koteli_protocol::PeerEventsResult {
                            records,
                            next_cursor: base + index as u64 + 1,
                        });
                    }
                }
            }
            cursor = next;
            if read < PAGE {
                return Ok(koteli_protocol::PeerEventsResult {
                    records,
                    next_cursor: next,
                });
            }
        }
    }

    /// Read from a paired peer: its task `params.task_id`, or its journal
    /// about this node's tasks from `params.cursor` (I-059 S3).
    pub async fn peer_read_of(
        &self,
        method: koteli_protocol::RpcMethod,
        params: koteli_protocol::PeerReadParams,
    ) -> Result<serde_json::Value, DaemonApplicationError> {
        let body = serde_json::json!({"task_id": params.task_id, "cursor": params.cursor});
        self.peer_service()?.ask(&params.peer, method, body).await
    }

    /// Ask a paired peer to run a task (I-059 S2).
    pub async fn peer_delegate(
        &self,
        params: koteli_protocol::PeerDelegateParams,
    ) -> Result<koteli_protocol::PeerTaskResult, DaemonApplicationError> {
        self.peer_service()?.delegate(params).await
    }

    /// Whether `token` is a grant this node issued and still honors.
    pub fn verify_grant(
        &self,
        token: &str,
    ) -> Result<koteli_protocol::GrantVerifyResult, DaemonApplicationError> {
        let node = self
            .node
            .as_ref()
            .and_then(crate::peers::DaemonNode::current)
            .ok_or_else(|| {
                DaemonApplicationError::NotFound("this daemon has no node identity".into())
            })?;
        Ok(crate::grants::verify_token(token, &node))
    }

    /// Read the world kept by `world`.
    pub(crate) fn with_world(mut self, world: crate::world::WorldService) -> Self {
        self.world = Some(world);
        self
    }

    /// The world's version and newest steps; version 0 and nothing when the
    /// daemon keeps no state.
    pub async fn world_status(
        &self,
    ) -> Result<koteli_protocol::WorldStatusResult, DaemonApplicationError> {
        let Some(world) = &self.world else {
            return Ok(koteli_protocol::WorldStatusResult::default());
        };
        world
            .status()
            .await
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))
    }

    /// The entities of `target`'s file (an entity id or a path); `NotFound`
    /// when the file cannot be read or no world is kept.
    pub async fn world_entity(
        &self,
        target: &str,
    ) -> Result<koteli_protocol::WorldEntityResult, DaemonApplicationError> {
        let Some(world) = &self.world else {
            return Err(DaemonApplicationError::NotFound(NO_WORLD.into()));
        };
        world
            .entity(target)
            .await
            .map_err(|error| DaemonApplicationError::NotFound(error.to_string()))
    }

    /// The causes the world keeps behind `target` (I-079); `NotFound` when
    /// it names nothing the world tracked or no world is kept.
    pub async fn world_why(
        &self,
        target: &str,
        depth: Option<usize>,
    ) -> Result<koteli_protocol::WorldWhyResult, DaemonApplicationError> {
        let Some(world) = &self.world else {
            return Err(DaemonApplicationError::NotFound(NO_WORLD.into()));
        };
        let facts = self.tasks.facts().await?;
        world
            .why(target, depth, &facts)
            .await
            .map_err(|error| DaemonApplicationError::NotFound(error.to_string()))
    }

    /// The project memory, newest first, narrowed to items resting on
    /// `file` when given; empty when the daemon keeps no state.
    pub async fn list_memory(
        &self,
        file: Option<&str>,
    ) -> Result<koteli_protocol::MemoryListResult, DaemonApplicationError> {
        let taught = self.taught_items().await?;
        let Some(memory) = &self.memory else {
            return Ok(koteli_protocol::MemoryListResult {
                items: Vec::new(),
                taught,
            });
        };
        let base = self.workspaces.base();
        let listed = crate::memory::list_memory(memory.as_ref(), base.as_ref(), file)
            .await
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        Ok(koteli_protocol::MemoryListResult {
            items: listed.into_iter().map(crate::memory::summary).collect(),
            taught,
        })
    }

    /// What the user taught, numbered as `/memory` shows it; none when no
    /// home holds it.
    async fn taught_items(
        &self,
    ) -> Result<Vec<koteli_protocol::TaughtItemSummary>, DaemonApplicationError> {
        let Some(taught) = self.taught.clone() else {
            return Ok(Vec::new());
        };
        // WHY blocking: the files are read under the lock writers take.
        let items = tokio::task::spawn_blocking(move || taught.items())
            .await
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?
            .map_err(DaemonApplicationError::Internal)?;
        Ok(items.into_iter().map(taught_summary).collect())
    }

    /// Remove item `number` of the taught memory while its text is still
    /// `text` (I-093 D21).
    pub async fn remove_memory(
        &self,
        params: koteli_protocol::MemoryRemoveParams,
    ) -> Result<koteli_protocol::MemoryRemoveResult, DaemonApplicationError> {
        use crate::taught_memory::Removal;
        let Some(taught) = self.taught.clone() else {
            return Err(DaemonApplicationError::NotFound(
                "this runtime keeps no taught memory".into(),
            ));
        };
        let number = usize::try_from(params.number)
            .map_err(|_| DaemonApplicationError::InvalidInput("the number is too large".into()))?;
        let removed = tokio::task::spawn_blocking(move || taught.remove(number, &params.text))
            .await
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?
            .map_err(|refusal| match refusal {
                Removal::NoSuchItem(reason) => DaemonApplicationError::NotFound(reason),
                Removal::Changed(reason) => DaemonApplicationError::InvalidInput(reason),
                Removal::Failed(reason) => DaemonApplicationError::Internal(reason),
            })?;
        let summary = taught_summary(removed);
        Ok(koteli_protocol::MemoryRemoveResult {
            scope: summary.scope,
            text: summary.text,
        })
    }

    /// Each configured MCP server with its state and tools, an enabled one
    /// started first as a turn would, then each of the project's
    /// `.mcp.json` servers with where it stands, an approved one started
    /// first (I-097 S2); none for a runtime without servers (I-096 S3).
    pub async fn list_mcp(&self) -> Result<koteli_protocol::McpListResult, DaemonApplicationError> {
        use koteli_infrastructure::mcp::{McpServerState, ProjectServerState};
        let Some(servers) = &self.mcp else {
            return Ok(koteli_protocol::McpListResult::default());
        };
        let summary = |name: String,
                       command: String,
                       state: McpServerState|
         -> koteli_protocol::McpServerSummary {
            let (state, tools, reason) = match state {
                McpServerState::Running(tools) => ("running", tools, None),
                McpServerState::Failed(reason) => ("failed", Vec::new(), Some(reason)),
                McpServerState::Disabled => ("disabled", Vec::new(), None),
            };
            koteli_protocol::McpServerSummary {
                tools: tools
                    .into_iter()
                    .map(
                        |(tool, description, allowed)| koteli_protocol::McpToolSummary {
                            turn_name: koteli_infrastructure::mcp::tool_name(&name, &tool),
                            name: tool,
                            description,
                            allowed,
                        },
                    )
                    .collect(),
                name,
                command,
                state: state.into(),
                source: None,
                args: Vec::new(),
                env: Default::default(),
                cwd: None,
                reason,
            }
        };
        let mut listed: Vec<koteli_protocol::McpServerSummary> = servers
            .summary()
            .await
            .into_iter()
            .map(|(name, command, state)| summary(name, command, state))
            .collect();
        let project = servers.project_summary().await;
        for server in project.servers {
            let mut listed_server = match server.state {
                ProjectServerState::Approved(state) => {
                    summary(server.name.clone(), server.command.clone(), state)
                }
                other => {
                    let (state, reason) = match other {
                        ProjectServerState::Pending => ("pending", None),
                        ProjectServerState::Shadowed => ("shadowed", None),
                        ProjectServerState::HeldByExtension(extension) => (
                            "shadowed",
                            Some(
                                koteli_infrastructure::extensions::NameHolder::Extension(extension)
                                    .reason(&server.name),
                            ),
                        ),
                        ProjectServerState::Skipped(reason) => ("skipped", Some(reason)),
                        ProjectServerState::Approved(_) => unreachable!("matched above"),
                    };
                    koteli_protocol::McpServerSummary {
                        name: server.name.clone(),
                        command: server.command.clone(),
                        state: state.into(),
                        source: None,
                        args: Vec::new(),
                        env: Default::default(),
                        cwd: None,
                        tools: Vec::new(),
                        reason,
                    }
                }
            };
            listed_server.source = Some(koteli_protocol::MCP_SOURCE_PROJECT.to_owned());
            listed_server.args = server.args;
            listed_server.env = server.env;
            listed_server.cwd = server.cwd.map(|cwd| cwd.to_string_lossy().into_owned());
            listed.push(listed_server);
        }
        Ok(koteli_protocol::McpListResult {
            servers: listed,
            project_error: project.error,
        })
    }

    /// Approve the project's `.mcp.json` server `name` for its command line
    /// as the file holds it now; its tools reach the next turn (I-097 S2,
    /// D47).
    pub async fn approve_mcp(
        &self,
        name: &str,
    ) -> Result<koteli_protocol::McpApprovalResult, DaemonApplicationError> {
        let servers = self.mcp_servers()?;
        let changed = servers.approve(name).map_err(approval_error)?;
        tracing::info!(server = %name, changed, "project mcp server approved");
        Ok(koteli_protocol::McpApprovalResult {
            name: name.to_owned(),
            approved: true,
            changed,
        })
    }

    /// Take back the approval of the project's server `name`, stopping it
    /// (I-097 S2).
    pub async fn revoke_mcp(
        &self,
        name: &str,
    ) -> Result<koteli_protocol::McpApprovalResult, DaemonApplicationError> {
        let servers = self.mcp_servers()?;
        let changed = servers.revoke(name).await.map_err(approval_error)?;
        tracing::info!(server = %name, changed, "project mcp server approval revoked");
        Ok(koteli_protocol::McpApprovalResult {
            name: name.to_owned(),
            approved: false,
            changed,
        })
    }

    fn mcp_servers(
        &self,
    ) -> Result<&Arc<koteli_infrastructure::mcp::McpServers>, DaemonApplicationError> {
        self.mcp.as_ref().ok_or_else(|| {
            DaemonApplicationError::InvalidInput(
                "this runtime runs no MCP servers, so it keeps no approvals".into(),
            )
        })
    }

    /// The skills a turn here would find, and those skipped or hidden;
    /// none for a runtime with no home (I-095 S3).
    pub async fn list_skills(
        &self,
    ) -> Result<koteli_protocol::SkillsListResult, DaemonApplicationError> {
        let Some((home, project)) = self.skill_folders.clone() else {
            return Ok(koteli_protocol::SkillsListResult::default());
        };
        // WHY blocking: it reads the skill folders.
        let skills = tokio::task::spawn_blocking(move || {
            crate::skills::SkillFolders::new(&home, &project).find()
        })
        .await
        .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        Ok(crate::skills::summary(&skills))
    }

    /// The extensions installed in the user's koteli home, each with its
    /// skills, its servers' command lines and standing, and the parts not
    /// loaded; none for a runtime with no home (I-097 S3).
    pub async fn list_extensions(
        &self,
    ) -> Result<koteli_protocol::ExtensionListResult, DaemonApplicationError> {
        let Some((home, _)) = self.skill_folders.clone() else {
            return Ok(koteli_protocol::ExtensionListResult::default());
        };
        let mcp = self.mcp.clone();
        let joined =
            |error: tokio::task::JoinError| DaemonApplicationError::Internal(error.to_string());
        // WHY blocking: it reads the extensions' folders.
        let (installed, servers) = tokio::task::spawn_blocking(move || {
            let installed = koteli_infrastructure::extensions::installed(&home);
            // WHY the turns' own server set: the listing then says which
            // names the user's `[mcp_servers]` hold, as a turn decides it.
            let servers = match &mcp {
                Some(mcp) => mcp.extension_servers(&installed),
                None => koteli_infrastructure::extensions::extension_servers(
                    &installed,
                    &Default::default(),
                ),
            };
            (installed, servers)
        })
        .await
        .map_err(joined)?;
        // WHY started first, as `list_mcp` starts the user's: a server that
        // cannot start is then listed failed with why (I-097 S5).
        let states = match &self.mcp {
            Some(mcp) => mcp.extension_states(&servers).await,
            None => Default::default(),
        };
        tokio::task::spawn_blocking(move || {
            crate::extensions::listing(&installed, &servers, &states)
        })
        .await
        .map_err(joined)
    }

    /// Report `journal`'s failed appends ([`Self::journal_failed_appends`]).
    pub(crate) fn with_event_journal(mut self, journal: Option<Arc<FileEventJournal>>) -> Self {
        self.event_journal = journal;
        self
    }

    /// How many events the durable journal failed to append since the
    /// daemon started, each neither stored nor broadcast; `None` without a
    /// durable journal.
    pub fn journal_failed_appends(&self) -> Option<u64> {
        self.event_journal
            .as_ref()
            .map(|journal| journal.failed_appends())
    }

    /// Export traces through `exporter` from now on.
    pub(crate) fn with_trace_export(
        mut self,
        exporter: koteli_infrastructure::otlp::OtlpHttpExporter,
    ) -> Self {
        self.trace_export = Some(super::TraceExport::start(
            self.events.clone(),
            self.tasks.clone(),
            exporter,
        ));
        self
    }

    /// Spans the trace exporter exported and dropped since the daemon
    /// started, `(exported, dropped)`; `None` when no endpoint is configured.
    pub fn trace_span_counts(&self) -> Option<(u64, u64)> {
        self.trace_export.as_ref().map(super::TraceExport::counts)
    }

    /// Keep the agent graph between daemon runs at `path`: start from the
    /// graph stored there, and store it again at shutdown.
    ///
    /// WHY a fresh service: the graph is loaded before its fold starts, so
    /// this replaces the one `new` started, before anything has read it.
    pub(crate) fn with_graph_store(mut self, path: PathBuf) -> Self {
        self.graph = GraphService::start(self.events.clone(), self.tasks.clone(), Some(path));
        self
    }

    pub fn tasks(&self) -> &TaskService {
        &self.tasks
    }

    /// Tests only: start a task as a delegating agent would. Only agents
    /// create tasks (ADR-0012), so no transport or service offers this.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn create_test_task(
        &self,
        request: super::TaskRequest,
    ) -> Result<koteli_shared::id::TaskId, DaemonApplicationError> {
        let task = super::build_task(request)?;
        let runtime = self.runtime.as_ref().ok_or_else(|| {
            DaemonApplicationError::InvalidInput(koteli_protocol::wording::NO_CODING_TASKS.into())
        })?;
        runtime
            .submit_task(task)
            .await
            .map_err(|error| map_runtime_error("create test task", error))
    }

    /// List the models usable providers serve with `catalog`.
    pub(crate) fn with_model_catalog(mut self, catalog: Arc<super::ModelCatalogService>) -> Self {
        self.models = catalog;
        self
    }

    pub fn models(&self) -> &super::ModelCatalogService {
        &self.models
    }

    pub fn agents(&self) -> &AgentService {
        &self.agents
    }

    pub fn chat(&self) -> &ChatService {
        &self.chat
    }

    pub fn events(&self) -> &EventService {
        &self.events
    }

    pub fn graph(&self) -> &GraphService {
        &self.graph
    }

    pub fn workspaces(&self) -> &WorkspaceService {
        &self.workspaces
    }

    pub async fn status(&self) -> Result<DaemonStatusResult, DaemonApplicationError> {
        // WHY zeros without a runtime: no task runs on a default daemon.
        let (total_tasks, running_tasks, queued_tasks) = match &self.runtime {
            Some(runtime) => {
                let snapshot = runtime
                    .snapshot()
                    .await
                    .map_err(|error| map_runtime_error("read daemon status", error))?;
                (
                    snapshot.tasks().len(),
                    snapshot.running_count(),
                    snapshot.queued_count(),
                )
            }
            None => (0, 0, 0),
        };
        let total_events = self.events.next_cursor().await;
        let (llm_provider, llm_model, provider_status) = self.model_status().await;
        let said = match (&llm_provider, &llm_model) {
            (Some(provider), Some(model)) => self.models.context_window(provider, model).await,
            _ => None,
        };
        let node = self
            .node
            .as_ref()
            .and_then(crate::peers::DaemonNode::current);
        Ok(DaemonStatusResult {
            node_id: node.as_ref().map(|node| node.node_id.clone()),
            node_rank: node.as_ref().map(|node| node.rank),
            node_public_key: node.as_ref().map(|node| node.public_key_hex()),
            total_tasks,
            running_tasks,
            queued_tasks,
            total_events: usize::try_from(total_events).unwrap_or(usize::MAX),
            uptime_secs: self.started_at.elapsed().as_secs(),
            subscriber_count: self.events.active_subscriber_count(),
            project_root: Some(self.status.project_root.to_string_lossy().to_string()),
            llm_provider,
            llm_model,
            provider_status: Some(provider_status),
            provider_statuses: self.behaviors.profile_statuses().await,
            context_window: super::models::smaller_window(self.status.context_window, said),
            auto_compact: self.status.auto_compact,
            auto_compact_threshold: Some(self.status.auto_compact_threshold),
            default_agent: Some(self.status.default_agent.clone()),
            features: vec![
                koteli_protocol::SESSION_METHODS.to_owned(),
                koteli_protocol::HEARTBEATS.to_owned(),
                koteli_protocol::SESSION_FORK.to_owned(),
                koteli_protocol::SIDE_QUESTIONS.to_owned(),
                koteli_protocol::TURN_STEERING.to_owned(),
                koteli_protocol::PROJECT_MCP_SERVERS.to_owned(),
                koteli_protocol::EXTENSIONS.to_owned(),
            ],
            // WHY the runtime: it is built only under `[subagents]
            // run_coding_task = true`, and the tasks, agents, and world a
            // client lists come from it (I-098 S5, I-101 M2).
            coding_tasks: Some(self.runtime.is_some()),
        })
    }

    /// The provider, model, and readiness a new turn naming no model meets.
    ///
    /// With a model of its own, the daemon's. With none (I-088): the model
    /// last picked, when auto-mode turns run on it, as `configured`, since
    /// it was not called through the daemon's health; else no provider or
    /// model, and the setup line as it stands now, so a login made since the
    /// daemon started is named (I-088 S2).
    ///
    /// WHY none rather than empty: a client shows a missing provider as "no
    /// model set up", and an empty one as a blank name.
    async fn model_status(
        &self,
    ) -> (
        Option<String>,
        Option<String>,
        koteli_protocol::ProviderStatus,
    ) {
        let mut health = self.provider_health.snapshot().await;
        if !self.status.llm_provider.trim().is_empty() {
            return (
                Some(self.status.llm_provider.clone()),
                self.status.llm_model.clone(),
                health,
            );
        }
        let picked = (self.status.default_agent == koteli_protocol::AUTO_AGENT)
            .then(|| self.chat.remembered_model())
            .flatten();
        if let Some((provider, model)) = picked.as_deref().and_then(|picked| picked.split_once('/'))
        {
            return (
                Some(provider.to_owned()),
                Some(model.to_owned()),
                super::provider_health::initial_status(
                    provider.to_owned(),
                    Some(model.to_owned()),
                    koteli_protocol::ProviderReadinessState::Configured,
                    None,
                    None,
                ),
            );
        }
        health.last_error_message = Some(super::models::no_model_line(
            &self.models.usable_providers(),
        ));
        (None, None, health)
    }

    /// Stop the running chat turns before the daemon stops, each keeping
    /// its work (I-092, D34); returns how many were running.
    pub async fn stop_running_turns(&self) -> usize {
        self.chat.stop_running_turns().await
    }

    pub async fn shutdown(&self) -> Result<(), DaemonApplicationError> {
        if let Some(runtime) = &self.runtime {
            runtime
                .shutdown()
                .await
                .map_err(|error| map_runtime_error("shut down runtime", error))?;
        }
        // WHY after the runtime: its stop settles the agents it cancels, and
        // the graph keeps them settled.
        self.graph.save().await;
        Ok(())
    }
}

/// A taught item as clients read it.
fn taught_summary(item: crate::taught_memory::TaughtItem) -> koteli_protocol::TaughtItemSummary {
    koteli_protocol::TaughtItemSummary {
        number: u32::try_from(item.number).unwrap_or(u32::MAX),
        scope: match item.scope {
            crate::taught_memory::Scope::User => "user",
            crate::taught_memory::Scope::Project => "project",
        }
        .into(),
        text: item.text,
    }
}

/// The category of a refused approval: the user named something the
/// project cannot run, or the approvals could not be kept.
fn approval_error(error: koteli_infrastructure::mcp::McpApprovalError) -> DaemonApplicationError {
    use koteli_infrastructure::mcp::McpApprovalError;
    match error {
        McpApprovalError::Unknown(_) => DaemonApplicationError::NotFound(error.to_string()),
        McpApprovalError::Store(_) => DaemonApplicationError::Internal(error.to_string()),
        McpApprovalError::NoStore
        | McpApprovalError::Unusable { .. }
        | McpApprovalError::Shadowed(_)
        | McpApprovalError::HeldByExtension { .. } => {
            DaemonApplicationError::InvalidInput(error.to_string())
        }
    }
}
