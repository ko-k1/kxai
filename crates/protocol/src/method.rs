use std::fmt;
use std::str::FromStr;

/// Canonical identifiers for every supported daemon RPC operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RpcMethod {
    /// Prove the caller may use this daemon; the first request on every
    /// connection.
    Authenticate,
    /// List task summaries.
    ListTasks,
    /// Fetch one task summary.
    GetTask,
    /// Cancel a task.
    CancelTask,
    /// Retry a terminal task.
    RetryTask,
    /// Answer the merge approval a task waits on from outside any chat
    /// (ADR-0017).
    ApproveTask,
    /// List the project memory (I-054).
    ListMemory,
    /// Remove one item the user taught (I-093 S3).
    RemoveMemory,
    /// List the skills a turn would find (I-095 S3).
    ListSkills,
    /// List the MCP servers and their tools (I-096 S3).
    ListMcp,
    /// Approve a server of the project's `.mcp.json` for its command line
    /// (I-097 S2, ADR-0023); answered by a daemon that lists
    /// [`crate::PROJECT_MCP_SERVERS`].
    ApproveMcp,
    /// Take back the approval of a project's server (I-097 S2); answered by
    /// a daemon that lists [`crate::PROJECT_MCP_SERVERS`].
    RevokeMcp,
    /// List the installed extensions, their skills and servers (I-097 S3,
    /// ADR-0023); answered by a daemon that lists [`crate::EXTENSIONS`].
    ListExtensions,
    /// List who each queued task waits on (I-057 S4).
    TaskWaits,
    /// Check a signed capability grant (I-058 S2).
    GrantVerify,
    /// Run a coding task a paired peer signed for (I-059 S2).
    PeerRunTask,
    /// Ask a paired peer to run a coding task (I-059 S2).
    PeerDelegate,
    /// Read a task a peer asked for, by a signed request (I-059 S3).
    PeerTask,
    /// Read the journal about a peer's tasks, by a signed request (I-059 S3).
    PeerEvents,
    /// Read a task this node asked a paired peer for (I-059 S3).
    PeerTaskOf,
    /// Read the journal a paired peer keeps about this node's tasks (I-059 S3).
    PeerEventsOf,
    /// Read the Semantic World's version and latest steps (I-055).
    WorldStatus,
    /// Read one file's entities and their versions (I-055).
    WorldEntity,
    /// Explain an entity, file, or task by the causes the world keeps
    /// (I-079).
    WorldWhy,
    /// List the models each usable provider serves (I-082 S7).
    ModelList,
    /// List active agents.
    ListAgents,
    /// Stop an active agent.
    KillAgent,
    /// Ask, interrupt, or take control of a running worker.
    AgentSteer,
    /// Read the daemon's agent graph: every card and session.
    GraphSnapshot,
    /// Read one agent of the graph with its whole timeline.
    GraphNode,
    /// List configured agent profiles.
    GetAgentProfiles,
    /// Run a non-streaming chat completion.
    ChatCompletion,
    /// Run a streaming chat completion.
    ChatCompletionStream,
    /// Start a daemon-owned streaming chat session.
    ChatSessionStart,
    /// Attach to a daemon-owned streaming chat session.
    ChatSessionAttach,
    /// Inspect a daemon-owned chat session.
    ChatSessionGet,
    /// Resolve the newest stream bound to a persisted conversation.
    ChatSessionResolve,
    /// Cancel a daemon-owned chat session by conversation id.
    ChatSessionCancel,
    /// Run a full conversational agent turn inside the daemon, streaming
    /// tool calls and confirmations as session deltas.
    ChatAgentStart,
    /// Answer one confirmation request parked by a daemon agent turn.
    ChatAgentConfirm,
    /// Deliver one line of input to a running interactive `bash` call.
    ChatAgentInput,
    /// Take back the file changes of a conversation's last turn.
    ChatAgentUndo,
    /// Store a new, empty conversation in the daemon.
    ConversationCreate,
    /// List the conversations the daemon keeps for its project.
    ConversationList,
    /// Read one stored conversation, a page of messages at a time.
    ConversationGet,
    /// Run a turn on a stored conversation with only its new messages.
    ConversationSend,
    /// Summarize a stored conversation's older turns into one message.
    ConversationCompact,
    /// Retitle a stored conversation.
    ConversationRename,
    /// Delete a stored conversation.
    ConversationDelete,
    /// Set or revoke a stored session's standing permissions.
    ConversationPermissions,
    /// Store a new, empty session (was `conversation.create`).
    SessionCreate,
    /// List the project's sessions (was `conversation.list`).
    SessionList,
    /// Read a page of a session's conversation (was `conversation.get`).
    SessionMessages,
    /// Run a turn on a session with only its new messages (was
    /// `conversation.send`).
    SessionSend,
    /// Summarize a session's older turns (was `conversation.compact`).
    SessionCompact,
    /// Retitle a session (was `conversation.rename`).
    SessionRename,
    /// Delete a session (was `conversation.delete`).
    SessionDelete,
    /// Set or revoke a session's standing permissions (was
    /// `conversation.permissions`).
    SessionPermissions,
    /// Follow a session's run (was `chat_session.attach`).
    SessionAttach,
    /// Cancel a session's running turn (was `chat_session.cancel`).
    SessionCancel,
    /// A run's state: by `run_id` (was `chat_session.get`), or a session's
    /// newest run by `session_id` (was `chat_session.resolve`).
    SessionRun,
    /// Answer a prompt of a session's run (was `chat_agent.confirm`).
    SessionConfirm,
    /// Type a line into a session's running interactive command (was
    /// `chat_agent.input`).
    SessionInput,
    /// Take back a session's last turn (was `chat_agent.undo`).
    SessionUndo,
    /// Run a turn with a client-held history that replaces the session's
    /// conversation (was `chat_agent.start`; kept for the import release).
    SessionImport,
    /// Copy a session into a new one, which a client then sends its first
    /// turn to (I-094, ADR-0022); answered by a daemon that lists
    /// [`crate::SESSION_FORK`].
    SessionFork,
    /// Ask a side question of a session, answered as deltas on its own
    /// request and stored nowhere (I-094, ADR-0022); answered by a daemon
    /// that lists [`crate::SIDE_QUESTIONS`].
    SessionSideQuestion,
    /// Send a message into a session's running turn, which reads it at its
    /// next model call; answered by a daemon that lists
    /// [`crate::TURN_STEERING`].
    SessionSteer,
    /// Fetch a coherent daemon status snapshot.
    DaemonStatus,
    /// Issue a named client token with an expiry (ADR-0016); answered only
    /// on a connection authenticated with the per-start token.
    ClientTokenIssue,
    /// List the client tokens, never their secrets.
    ClientTokenList,
    /// Revoke a client token and close its connections.
    ClientTokenRevoke,
    /// Open a task-scoped transactional workspace.
    WorkspaceOpen,
    /// Invoke one allowed workspace tool.
    WorkspaceCall,
    /// Atomically commit a workspace.
    WorkspaceCommit,
    /// Discard a workspace.
    WorkspaceRollback,
    /// Open an event subscription on the current connection.
    Subscribe,
    /// Close an event subscription.
    Unsubscribe,
}

impl RpcMethod {
    /// Return the stable spelling carried in request envelopes.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Authenticate => "authenticate",
            Self::ListTasks => "list_tasks",
            Self::GetTask => "get_task",
            Self::CancelTask => "cancel_task",
            Self::RetryTask => "retry_task",
            Self::ApproveTask => "approve_task",
            Self::ListMemory => "memory.list",
            Self::RemoveMemory => "memory.remove",
            Self::ListSkills => "skills.list",
            Self::ListMcp => "mcp.list",
            Self::ApproveMcp => "mcp.approve",
            Self::RevokeMcp => "mcp.revoke",
            Self::ListExtensions => "extension.list",
            Self::TaskWaits => "task.waits",
            Self::GrantVerify => "grant.verify",
            Self::PeerRunTask => "peer.run_task",
            Self::PeerDelegate => "peer.delegate",
            Self::PeerTask => "peer.task",
            Self::PeerEvents => "peer.events",
            Self::PeerTaskOf => "peer.task_of",
            Self::PeerEventsOf => "peer.events_of",
            Self::WorldStatus => "world.status",
            Self::WorldEntity => "world.entity",
            Self::WorldWhy => "world.why",
            Self::ModelList => "model.list",
            Self::ListAgents => "list_agents",
            Self::KillAgent => "kill_agent",
            Self::AgentSteer => "agent.steer",
            Self::GraphSnapshot => "graph.snapshot",
            Self::GraphNode => "graph.node",
            Self::GetAgentProfiles => "get_agent_profiles",
            Self::ChatCompletion => "chat_completion",
            Self::ChatCompletionStream => "chat_completion_stream",
            Self::ChatSessionStart => "chat_session.start",
            Self::ChatSessionAttach => "chat_session.attach",
            Self::ChatSessionGet => "chat_session.get",
            Self::ChatSessionResolve => "chat_session.resolve",
            Self::ChatSessionCancel => "chat_session.cancel",
            Self::ChatAgentStart => "chat_agent.start",
            Self::ChatAgentConfirm => "chat_agent.confirm",
            Self::ChatAgentInput => "chat_agent.input",
            Self::ChatAgentUndo => "chat_agent.undo",
            Self::ConversationCreate => "conversation.create",
            Self::ConversationList => "conversation.list",
            Self::ConversationGet => "conversation.get",
            Self::ConversationCompact => "conversation.compact",
            Self::ConversationSend => "conversation.send",
            Self::ConversationRename => "conversation.rename",
            Self::ConversationDelete => "conversation.delete",
            Self::ConversationPermissions => "conversation.permissions",
            Self::SessionCreate => "session.create",
            Self::SessionList => "session.list",
            Self::SessionMessages => "session.messages",
            Self::SessionSend => "session.send",
            Self::SessionCompact => "session.compact",
            Self::SessionRename => "session.rename",
            Self::SessionDelete => "session.delete",
            Self::SessionPermissions => "session.permissions",
            Self::SessionAttach => "session.attach",
            Self::SessionCancel => "session.cancel",
            Self::SessionRun => "session.run",
            Self::SessionConfirm => "session.confirm",
            Self::SessionInput => "session.input",
            Self::SessionUndo => "session.undo",
            Self::SessionImport => "session.import",
            Self::SessionFork => "session.fork",
            Self::SessionSideQuestion => "session.side_question",
            Self::SessionSteer => "session.steer",
            Self::DaemonStatus => "daemon_status",
            Self::ClientTokenIssue => "client_token.issue",
            Self::ClientTokenList => "client_token.list",
            Self::ClientTokenRevoke => "client_token.revoke",
            Self::WorkspaceOpen => "workspace.open",
            Self::WorkspaceCall => "workspace.call",
            Self::WorkspaceCommit => "workspace.commit",
            Self::WorkspaceRollback => "workspace.rollback",
            Self::Subscribe => "subscribe",
            Self::Unsubscribe => "unsubscribe",
        }
    }
}

impl fmt::Display for RpcMethod {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// What to do instead of creating a task directly: only agents create tasks
/// (ADR-0012). Old callers of every removed creation path are told this.
pub const TASKS_COME_FROM_AGENTS: &str = "tasks are created by agents: ask for the work in a \
     chat (the `koteli` TUI, or `koteli-cli ask \"...\"` from a script), and its agent \
     delegates it as tasks";

/// Guidance for a method an earlier protocol had and this one removed. The
/// daemon answers such a call with it for one migration release; after that
/// the method is simply unknown.
pub fn removed_method_guidance(method: &str) -> Option<String> {
    match method {
        "submit_task" => Some(format!("submit_task was removed: {TASKS_COME_FROM_AGENTS}")),
        _ => None,
    }
}

/// The request envelope contained an RPC method unknown to this protocol build.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown RPC method {0:?}")]
pub struct UnknownRpcMethod(pub String);

impl FromStr for RpcMethod {
    type Err = UnknownRpcMethod;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "authenticate" => Ok(Self::Authenticate),
            "list_tasks" => Ok(Self::ListTasks),
            "get_task" => Ok(Self::GetTask),
            "cancel_task" => Ok(Self::CancelTask),
            "retry_task" => Ok(Self::RetryTask),
            "approve_task" => Ok(Self::ApproveTask),
            "memory.list" => Ok(Self::ListMemory),
            "memory.remove" => Ok(Self::RemoveMemory),
            "skills.list" => Ok(Self::ListSkills),
            "mcp.list" => Ok(Self::ListMcp),
            "mcp.approve" => Ok(Self::ApproveMcp),
            "mcp.revoke" => Ok(Self::RevokeMcp),
            "extension.list" => Ok(Self::ListExtensions),
            "task.waits" => Ok(Self::TaskWaits),
            "grant.verify" => Ok(Self::GrantVerify),
            "peer.run_task" => Ok(Self::PeerRunTask),
            "peer.delegate" => Ok(Self::PeerDelegate),
            "peer.task" => Ok(Self::PeerTask),
            "peer.events" => Ok(Self::PeerEvents),
            "peer.task_of" => Ok(Self::PeerTaskOf),
            "peer.events_of" => Ok(Self::PeerEventsOf),
            "world.status" => Ok(Self::WorldStatus),
            "world.entity" => Ok(Self::WorldEntity),
            "world.why" => Ok(Self::WorldWhy),
            "model.list" => Ok(Self::ModelList),
            "list_agents" => Ok(Self::ListAgents),
            "kill_agent" => Ok(Self::KillAgent),
            "agent.steer" => Ok(Self::AgentSteer),
            "graph.snapshot" => Ok(Self::GraphSnapshot),
            "graph.node" => Ok(Self::GraphNode),
            "get_agent_profiles" => Ok(Self::GetAgentProfiles),
            "chat_completion" => Ok(Self::ChatCompletion),
            "chat_completion_stream" => Ok(Self::ChatCompletionStream),
            "chat_session.start" => Ok(Self::ChatSessionStart),
            "chat_session.attach" => Ok(Self::ChatSessionAttach),
            "chat_session.get" => Ok(Self::ChatSessionGet),
            "chat_session.resolve" => Ok(Self::ChatSessionResolve),
            "chat_session.cancel" => Ok(Self::ChatSessionCancel),
            "chat_agent.start" => Ok(Self::ChatAgentStart),
            "chat_agent.confirm" => Ok(Self::ChatAgentConfirm),
            "chat_agent.input" => Ok(Self::ChatAgentInput),
            "chat_agent.undo" => Ok(Self::ChatAgentUndo),
            "conversation.create" => Ok(Self::ConversationCreate),
            "conversation.list" => Ok(Self::ConversationList),
            "conversation.get" => Ok(Self::ConversationGet),
            "conversation.compact" => Ok(Self::ConversationCompact),
            "conversation.send" => Ok(Self::ConversationSend),
            "conversation.rename" => Ok(Self::ConversationRename),
            "conversation.delete" => Ok(Self::ConversationDelete),
            "conversation.permissions" => Ok(Self::ConversationPermissions),
            "session.create" => Ok(Self::SessionCreate),
            "session.list" => Ok(Self::SessionList),
            "session.messages" => Ok(Self::SessionMessages),
            "session.send" => Ok(Self::SessionSend),
            "session.compact" => Ok(Self::SessionCompact),
            "session.rename" => Ok(Self::SessionRename),
            "session.delete" => Ok(Self::SessionDelete),
            "session.permissions" => Ok(Self::SessionPermissions),
            "session.attach" => Ok(Self::SessionAttach),
            "session.cancel" => Ok(Self::SessionCancel),
            "session.run" => Ok(Self::SessionRun),
            "session.confirm" => Ok(Self::SessionConfirm),
            "session.input" => Ok(Self::SessionInput),
            "session.undo" => Ok(Self::SessionUndo),
            "session.import" => Ok(Self::SessionImport),
            "session.fork" => Ok(Self::SessionFork),
            "session.side_question" => Ok(Self::SessionSideQuestion),
            "session.steer" => Ok(Self::SessionSteer),
            "daemon_status" => Ok(Self::DaemonStatus),
            "client_token.issue" => Ok(Self::ClientTokenIssue),
            "client_token.list" => Ok(Self::ClientTokenList),
            "client_token.revoke" => Ok(Self::ClientTokenRevoke),
            "workspace.open" => Ok(Self::WorkspaceOpen),
            "workspace.call" => Ok(Self::WorkspaceCall),
            "workspace.commit" => Ok(Self::WorkspaceCommit),
            "workspace.rollback" => Ok(Self::WorkspaceRollback),
            "subscribe" => Ok(Self::Subscribe),
            "unsubscribe" => Ok(Self::Unsubscribe),
            _ => Err(UnknownRpcMethod(value.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RpcMethod;

    #[test]
    fn method_names_preserve_existing_wire_spellings() {
        for method in [
            RpcMethod::Authenticate,
            RpcMethod::ListTasks,
            RpcMethod::GetTask,
            RpcMethod::CancelTask,
            RpcMethod::RetryTask,
            RpcMethod::ApproveTask,
            RpcMethod::ListMemory,
            RpcMethod::RemoveMemory,
            RpcMethod::ListSkills,
            RpcMethod::ListMcp,
            RpcMethod::ApproveMcp,
            RpcMethod::RevokeMcp,
            RpcMethod::ListExtensions,
            RpcMethod::TaskWaits,
            RpcMethod::GrantVerify,
            RpcMethod::PeerRunTask,
            RpcMethod::PeerDelegate,
            RpcMethod::PeerTask,
            RpcMethod::PeerEvents,
            RpcMethod::PeerTaskOf,
            RpcMethod::PeerEventsOf,
            RpcMethod::WorldStatus,
            RpcMethod::WorldEntity,
            RpcMethod::WorldWhy,
            RpcMethod::ModelList,
            RpcMethod::ListAgents,
            RpcMethod::KillAgent,
            RpcMethod::AgentSteer,
            RpcMethod::GraphSnapshot,
            RpcMethod::GraphNode,
            RpcMethod::GetAgentProfiles,
            RpcMethod::ChatCompletion,
            RpcMethod::ChatCompletionStream,
            RpcMethod::ChatSessionStart,
            RpcMethod::ChatSessionAttach,
            RpcMethod::ChatSessionGet,
            RpcMethod::ChatSessionResolve,
            RpcMethod::ChatSessionCancel,
            RpcMethod::ChatAgentStart,
            RpcMethod::ChatAgentConfirm,
            RpcMethod::ChatAgentUndo,
            RpcMethod::ConversationCreate,
            RpcMethod::ConversationList,
            RpcMethod::ConversationGet,
            RpcMethod::ConversationSend,
            RpcMethod::ConversationCompact,
            RpcMethod::ConversationRename,
            RpcMethod::ConversationDelete,
            RpcMethod::ConversationPermissions,
            RpcMethod::SessionCreate,
            RpcMethod::SessionList,
            RpcMethod::SessionMessages,
            RpcMethod::SessionSend,
            RpcMethod::SessionCompact,
            RpcMethod::SessionRename,
            RpcMethod::SessionDelete,
            RpcMethod::SessionPermissions,
            RpcMethod::SessionAttach,
            RpcMethod::SessionCancel,
            RpcMethod::SessionRun,
            RpcMethod::SessionConfirm,
            RpcMethod::SessionInput,
            RpcMethod::SessionUndo,
            RpcMethod::SessionImport,
            RpcMethod::SessionFork,
            RpcMethod::SessionSideQuestion,
            RpcMethod::SessionSteer,
            RpcMethod::DaemonStatus,
            RpcMethod::ClientTokenIssue,
            RpcMethod::ClientTokenList,
            RpcMethod::ClientTokenRevoke,
            RpcMethod::WorkspaceOpen,
            RpcMethod::WorkspaceCall,
            RpcMethod::WorkspaceCommit,
            RpcMethod::WorkspaceRollback,
            RpcMethod::Subscribe,
            RpcMethod::Unsubscribe,
        ] {
            assert_eq!(method.as_str().parse::<RpcMethod>().unwrap(), method);
        }
    }

    #[test]
    fn task_submission_is_removed_with_guidance() {
        assert!("submit_task".parse::<RpcMethod>().is_err());
        let guidance = super::removed_method_guidance("submit_task").unwrap();
        assert!(
            guidance.contains("tasks are created by agents"),
            "{guidance}"
        );
        assert!(super::removed_method_guidance("list_tasks").is_none());
    }

    /// The release line (`major.minor`) while human task creation was removed,
    /// before any release shipped the removal.
    const REMOVED_AFTER: &str = "0.1";

    /// The release line that ships the removal and its guidance: set when the
    /// first release of that line is cut, as this file's test then says.
    ///
    /// WHY a line, not a version: a pre-release and its final release are one
    /// migration release to a user, so the guidance lasts through `0.2.0-rc.1`
    /// and `0.2.0` and goes at `0.3.0` (decided by the user, I-050 S1).
    const MIGRATION_RELEASE: Option<&str> = Some("0.2");

    /// `major.minor` of a version: `0.2.0-rc.1` and `0.2.0` are both `0.2`.
    fn release_line(version: &str) -> &str {
        let mut dots = version.match_indices('.');
        match (dots.next(), dots.next()) {
            (Some(_), Some((second, _))) => &version[..second],
            _ => version,
        }
    }

    #[test]
    fn a_pre_release_and_its_release_share_a_line() {
        assert_eq!(release_line("0.2.0-rc.1"), "0.2");
        assert_eq!(release_line("0.2.0"), "0.2");
        assert_eq!(release_line("1.10.3"), "1.10");
        assert_eq!(release_line("0"), "0");
    }

    /// WHY a test: the guidance must last exactly one migration release
    /// (`.agents/rules/compatibility.md`), and the next version number is not
    /// known until a release is cut. The release runbook runs the full gate
    /// first, so each version bump stops here until it is acknowledged.
    ///
    /// The Rust paths deprecated in the same unreleased version share its
    /// migration release, so the removal message lists them too.
    #[test]
    fn removed_path_guidance_lasts_one_migration_release() {
        let line = release_line(env!("CARGO_PKG_VERSION"));
        match MIGRATION_RELEASE {
            None => assert_eq!(
                line, REMOVED_AFTER,
                "this release line ships the removal of human task creation: set \
                 MIGRATION_RELEASE in crates/protocol/src/method.rs to Some({line:?})"
            ),
            Some(release) => assert_eq!(
                line, release,
                "the migration release {release} is out: remove the guidance for removed task \
                 creation (`removed_method_guidance` and `TASKS_COME_FROM_AGENTS` here, \
                 `task_creation_removed` in apps/kotelid/src/http.rs, the removed-method \
                 answer in apps/kotelid/src/handler/response.rs, `task create` in \
                 apps/cli/src/commands/task/, their tests) and the Rust paths deprecated with \
                 it (`AgentState` and `Agent` in crates/core/src/agent.rs, `HumanWaitClock` \
                 and `HumanWait` in crates/core/src/message.rs), then this test; see \
                 docs/migrations/2026-10-session-owned-tasks.md"
            ),
        }
    }
}
