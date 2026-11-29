use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::context::LlmCallTelemetry;
use crate::error::SystemError;
use crate::id::{AgentId, CommitId, EventId, InterfaceId, ResourceId, SnapshotId, TaskId, TraitId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Event {
    TaskCreated(TaskId),
    TaskStarted(TaskId),
    TaskCompleted(TaskId, Result<(), SystemError>),
    TaskFailed(TaskId, SystemError),
    TaskBlocked(TaskId, Vec<TaskId>),

    AgentSpawned(AgentId),
    AgentReady(AgentId),
    AgentCompleted(AgentId),
    AgentFailed(AgentId, crate::error::AgentError),

    AgentNodeSpawned {
        id: AgentId,
        parent_id: Option<AgentId>,
        label: String,
        task_id: TaskId,
    },
    AgentNodeThinking {
        id: AgentId,
        task_id: TaskId,
        step: String,
    },
    AgentNodeToolCall {
        id: AgentId,
        task_id: TaskId,
        tool: String,
        args: String,
        result: String,
        /// How long the call ran; absent from older daemons and for a call
        /// that never ran.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    AgentNodeOutput {
        id: AgentId,
        task_id: TaskId,
        summary: String,
    },
    /// One message of a worker's conversation: its task prompt, a model
    /// turn's content, or a message a human sent it.
    AgentNodeMessage {
        id: AgentId,
        task_id: TaskId,
        role: AgentMessageRole,
        content: String,
    },
    /// A worker's steering mode changed.
    AgentNodeControl {
        id: AgentId,
        task_id: TaskId,
        mode: AgentControlMode,
    },
    /// A tool call of a controlled worker waits for, or got, a human's
    /// decision.
    AgentNodeApproval {
        id: AgentId,
        task_id: TaskId,
        call_id: String,
        tool: String,
        args: String,
        state: ApprovalState,
    },

    /// An agent's execution moved from one lifecycle state to another
    /// (ADR-0014); published by the runtime for every legal move.
    AgentLifecycleChanged {
        id: AgentId,
        task_id: TaskId,
        from: crate::lifecycle::LifecycleState,
        to: crate::lifecycle::LifecycleState,
    },

    /// Another task's commit changed files the agent of `task_id` read,
    /// from the version it read, or files that what it read depends on: it
    /// is told to read them again before it finishes, or its own commit
    /// fails `reads_unchanged`.
    TaskStale {
        task_id: TaskId,
        agent_id: AgentId,
        /// The task whose commit changed them.
        by_task: TaskId,
        /// Repository-relative, `/`-separated, sorted; empty when only
        /// `affected` is set.
        paths: Vec<String>,
        /// Files it read that depend on a changed file; absent from older
        /// daemons.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        affected: Vec<ReadDependency>,
    },

    /// A chat turn's commit changed files the agent of `task_id` read, from
    /// the version it read, or files that what it read depends on: the
    /// chat-turn counterpart of [`Event::TaskStale`].
    TaskStaleByChat {
        task_id: TaskId,
        agent_id: AgentId,
        /// The chat session whose turn committed them.
        by_session: String,
        /// Repository-relative, `/`-separated, sorted; empty when only
        /// `affected` is set.
        paths: Vec<String>,
        /// Files it read that depend on a changed file.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        affected: Vec<ReadDependency>,
    },

    /// A change to the world made an assumption the agent of `task_id`
    /// stated out of date (I-077 S3): it is told to read the definition
    /// again and restate or withdraw it, or its commit fails `assumptions`.
    TaskAssumptionInvalidated {
        task_id: TaskId,
        agent_id: AgentId,
        /// `<task>-a<n>`.
        assumption: String,
        /// The entity it is about (`rust:…#kind` or `file:…`).
        entity: String,
        /// The world version whose change invalidated it.
        world_version: u64,
        /// Who made that change (`task <id>`, `chat <session>`, `outside
        /// koteli`), when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },

    /// A chat session's agent turn started: the session's root card
    /// (ADR-0012) is busy. Carries ids only, never chat content.
    ChatTurnStarted {
        /// The conversation id, as tasks name it in `session`.
        session: String,
        /// The daemon chat session that runs the turn.
        turn_id: String,
    },
    /// That turn waits for a human to approve a call of `tool`, or, with no
    /// `tool`, no longer does. Carries the tool's name only, never its
    /// arguments; the turn's end clears it too.
    ChatTurnAwaiting {
        session: String,
        turn_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
    },
    /// That turn ended; published once per started turn.
    ChatTurnEnded {
        session: String,
        turn_id: String,
        outcome: ChatTurnOutcome,
    },
    /// The daemon added a notice to a conversation outside any turn (a task
    /// it resumed at start ended, ADR-0017): clients showing it reload it.
    /// Carries the conversation id only, never the notice.
    ConversationNoticeAdded {
        session: String,
    },

    AIThinkStarted {
        agent_id: AgentId,
        task_id: TaskId,
        model: String,
    },
    AIThinkCompleted {
        agent_id: AgentId,
        task_id: TaskId,
        token_usage: u64,
        latency_ms: u64,
        model: String,
    },
    AIThinkToken {
        agent_id: AgentId,
        task_id: TaskId,
        token: String,
    },
    LLMCallCompleted {
        agent_id: AgentId,
        task_id: TaskId,
        telemetry: LlmCallTelemetry,
    },

    SnapshotCreated(RepoSnapshot),
    ChangeProposed(ChangeProposal),
    CommitAccepted {
        id: CommitId,
        agent: AgentId,
    },
    CommitRejected {
        id: CommitId,
        error: crate::error::RepoError,
    },
    RollbackInitiated(RepoSnapshot),

    BuildStarted(String),
    BuildFailed(String, crate::error::BuildError),
    BuildPassed(String),
    TestPassed(String),
    TestFailed(String, crate::error::BuildError),

    SchemaChanged(TraitId),
    InterfaceChanged(InterfaceId),
    OwnershipChanged(ResourceId),

    LockAcquired(ResourceId, AgentId),
    LockReleased(ResourceId),
    ConflictDetected(Conflict),
    ResourceWarning(crate::error::ResourceError),
    /// A security decision koteli made: a denial, or an allow a human gave
    /// (the audit trail of `docs/core/security-model.md`).
    SecurityDecision(SecurityDecision),
    Tick,
}

impl Event {
    pub fn task_id(&self) -> Option<TaskId> {
        match self {
            Event::TaskCreated(id)
            | Event::TaskStarted(id)
            | Event::TaskCompleted(id, _)
            | Event::TaskFailed(id, _)
            | Event::TaskBlocked(id, _) => Some(*id),
            Event::AgentNodeSpawned { task_id, .. }
            | Event::AgentNodeThinking { task_id, .. }
            | Event::AgentNodeToolCall { task_id, .. }
            | Event::AgentNodeOutput { task_id, .. }
            | Event::AgentNodeMessage { task_id, .. }
            | Event::AgentNodeControl { task_id, .. }
            | Event::AgentNodeApproval { task_id, .. }
            | Event::AgentLifecycleChanged { task_id, .. }
            | Event::TaskStale { task_id, .. }
            | Event::TaskStaleByChat { task_id, .. }
            | Event::TaskAssumptionInvalidated { task_id, .. }
            | Event::AIThinkStarted { task_id, .. }
            | Event::AIThinkCompleted { task_id, .. }
            | Event::AIThinkToken { task_id, .. }
            | Event::LLMCallCompleted { task_id, .. } => Some(*task_id),
            Event::SecurityDecision(decision) => decision.task_id,
            _ => None,
        }
    }

    pub fn agent_id(&self) -> Option<AgentId> {
        match self {
            Event::AgentSpawned(id)
            | Event::AgentReady(id)
            | Event::AgentCompleted(id)
            | Event::AgentFailed(id, _)
            | Event::AgentNodeSpawned { id, .. }
            | Event::AgentNodeThinking { id, .. }
            | Event::AgentNodeToolCall { id, .. }
            | Event::AgentNodeOutput { id, .. }
            | Event::AgentNodeMessage { id, .. }
            | Event::AgentNodeControl { id, .. }
            | Event::AgentNodeApproval { id, .. }
            | Event::AgentLifecycleChanged { id, .. } => Some(*id),
            Event::AIThinkStarted { agent_id, .. }
            | Event::AIThinkCompleted { agent_id, .. }
            | Event::AIThinkToken { agent_id, .. }
            | Event::LLMCallCompleted { agent_id, .. }
            | Event::TaskStale { agent_id, .. }
            | Event::TaskStaleByChat { agent_id, .. }
            | Event::TaskAssumptionInvalidated { agent_id, .. } => Some(*agent_id),
            Event::SecurityDecision(decision) => decision.agent,
            _ => None,
        }
    }

    pub fn format_readable(&self) -> String {
        match self {
            Event::TaskCreated(id) => format!("📋 Task created: {id}"),
            Event::TaskStarted(id) => format!("▶ Task started: {id}"),
            Event::TaskCompleted(id, Ok(())) => format!("✅ Task completed: {id}"),
            // WHY: a completion carrying an error is a failure; rendering it
            // as "completed" painted failed tasks green in the GUI and TUI.
            Event::TaskCompleted(id, Err(err)) => format!("❌ Task failed: {id} — {err}"),
            Event::TaskFailed(id, err) => format!("❌ Task failed: {id} — {err}"),
            Event::TaskBlocked(id, deps) => {
                format!("⏳ Task blocked: {id} (waiting for {} dep(s))", deps.len())
            }
            Event::AgentSpawned(id) => format!("🤖 Agent spawned: {id}"),
            Event::AgentReady(id) => format!("🤖 Agent ready: {id}"),
            Event::AgentCompleted(id) => format!("🤖 Agent completed: {id}"),
            Event::AgentFailed(id, err) => format!("🤖 Agent failed: {id} — {err}"),
            Event::AgentNodeSpawned {
                id,
                parent_id,
                label,
                task_id,
            } => {
                let parent = parent_id.map_or("root".to_string(), |p| p.to_string());
                format!("🔷 Graph node spawned: {id} (\"{label}\") parent={parent} task={task_id}")
            }
            Event::AgentNodeThinking { id, step, .. } => {
                format!("💭 Agent {id} thinking: {step}")
            }
            Event::AgentNodeToolCall { id, tool, .. } => {
                format!("🔧 Agent {id} tool: {tool}")
            }
            Event::AgentNodeOutput { id, summary, .. } => {
                format!("📄 Agent {id} output: {summary}")
            }
            Event::AgentNodeMessage {
                id, role, content, ..
            } => format!("💬 Agent {id} {}: {content}", role.as_str()),
            Event::AgentNodeControl { id, mode, .. } => {
                format!("🎛 Agent {id} is {}", mode.as_str())
            }
            Event::AgentNodeApproval {
                id, tool, state, ..
            } => format!("🛂 Agent {id} tool {tool}: {}", state.as_str()),
            Event::AgentLifecycleChanged { id, from, to, .. } => {
                format!("🔁 Agent {id}: {} -> {}", from.as_str(), to.as_str())
            }
            Event::ChatTurnStarted { session, .. } => {
                format!("💬 Chat session {session}: turn started")
            }
            Event::ChatTurnAwaiting {
                session,
                tool: Some(tool),
                ..
            } => format!("💬 Chat session {session}: waiting for approval of {tool}"),
            Event::ChatTurnAwaiting {
                session,
                tool: None,
                ..
            } => format!("💬 Chat session {session}: approval answered"),
            Event::ChatTurnEnded {
                session, outcome, ..
            } => format!("💬 Chat session {session}: turn {}", outcome.as_str()),
            Event::ConversationNoticeAdded { session } => {
                format!("💬 Chat session {session}: a task notice was added")
            }
            Event::AIThinkStarted {
                agent_id,
                task_id,
                model,
            } => {
                format!("🧠 Agent {agent_id} thinking on {task_id} (model: {model})")
            }
            Event::AIThinkCompleted {
                agent_id,
                task_id,
                token_usage,
                latency_ms,
                model,
            } => {
                format!(
                    "🧠 Agent {agent_id} finished thinking ({token_usage} tokens, {latency_ms}ms, {model}) — task: {task_id}"
                )
            }
            Event::AIThinkToken {
                agent_id: _,
                task_id: _,
                token,
            } => {
                format!("💭 {token}")
            }
            Event::LLMCallCompleted { telemetry, .. } => format!(
                "LLM call completed ({} tokens, purpose: {})",
                telemetry.usage.legacy_total(),
                telemetry.manifest.purpose
            ),
            Event::SnapshotCreated(snap) => format!("📸 Snapshot: {}", snap.id),
            Event::ChangeProposed(proposal) => {
                let files: Vec<&str> = proposal.changes.iter().map(|c| c.path.as_str()).collect();
                let mut s = format!("📝 Changes proposed ({} file(s))", files.len());
                if !files.is_empty() {
                    s.push_str(&format!("\n   Files: {}", files.join(", ")));
                }
                if !proposal.reasoning.is_empty() {
                    s.push_str(&format!("\n   Reasoning: {}", proposal.reasoning));
                }
                s
            }
            Event::CommitAccepted { id, agent } => {
                format!("✔ Commit accepted: {id} (agent: {agent})")
            }
            Event::TaskStale {
                task_id,
                by_task,
                paths,
                affected,
                ..
            } => {
                let mut line = format!("⚠ Task {task_id} read files task {by_task} changed");
                if !paths.is_empty() {
                    line.push_str(&format!(": {}", paths.join(", ")));
                }
                if !affected.is_empty() {
                    line.push_str(&format!("; may affect {}", ReadDependency::list(affected)));
                }
                line
            }
            Event::TaskStaleByChat {
                task_id,
                by_session,
                paths,
                affected,
                ..
            } => {
                let mut line =
                    format!("⚠ Task {task_id} read files a turn of chat {by_session} changed");
                if !paths.is_empty() {
                    line.push_str(&format!(": {}", paths.join(", ")));
                }
                if !affected.is_empty() {
                    line.push_str(&format!("; may affect {}", ReadDependency::list(affected)));
                }
                line
            }
            Event::TaskAssumptionInvalidated {
                task_id,
                entity,
                world_version,
                by,
                ..
            } => {
                let by = by.as_deref().unwrap_or("a change");
                format!(
                    "⚠ Task {task_id} assumed {entity}, which {by} changed at world v{world_version}"
                )
            }
            Event::CommitRejected { id, error } => {
                format!("✘ Commit rejected: {id} — {error}")
            }
            Event::RollbackInitiated(snap) => format!("↩ Rollback to snapshot: {}", snap.id),
            Event::BuildStarted(name) => format!("🔨 Build started: {name}"),
            Event::BuildFailed(name, err) => format!("🔨 Build failed: {name} — {err}"),
            Event::BuildPassed(name) => format!("🔨 Build passed: {name}"),
            Event::TestPassed(name) => format!("✅ Test passed: {name}"),
            Event::TestFailed(name, err) => format!("❌ Test failed: {name} — {err}"),
            Event::SchemaChanged(id) => format!("Schema changed: {id}"),
            Event::InterfaceChanged(id) => format!("Interface changed: {id}"),
            Event::OwnershipChanged(id) => format!("Ownership changed: {id}"),
            Event::LockAcquired(res, agent) => format!("🔒 Lock acquired: {res} by {agent}"),
            Event::LockReleased(res) => format!("🔓 Lock released: {res}"),
            Event::ConflictDetected(c) => format!("⚠ Conflict: {}", c.description),
            Event::ResourceWarning(err) => format!("⚠ Resource warning: {err}"),
            Event::SecurityDecision(decision) => format!("🛡 {}", decision.summary()),
            Event::Tick => String::new(),
        }
    }

    pub fn format_readable_with_reasoning(&self, reasoning: Option<&str>) -> String {
        let base = self.format_readable();
        match reasoning {
            Some(r) if !r.is_empty() => format!("{base}\n   Reasoning: {r}"),
            _ => base,
        }
    }
}

/// Who a worker conversation message came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMessageRole {
    /// The task prompt the worker started from.
    Task,
    /// A model turn's content.
    Assistant,
    /// A message a human sent through steering.
    Human,
}

impl AgentMessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Assistant => "assistant",
            Self::Human => "human",
        }
    }
}

/// How a worker is being steered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentControlMode {
    /// Working on its own.
    Running,
    /// Asked to stop; stops at the next model turn or tool call.
    Interrupting,
    /// Stopped by an interrupt; waits for a human.
    Paused,
    /// A human controls it and it is working on the latest instruction.
    Controlled,
    /// A human controls it and it waits for a message or a tool decision.
    Awaiting,
}

impl AgentControlMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Interrupting => "interrupting",
            Self::Paused => "paused",
            Self::Controlled => "controlled",
            Self::Awaiting => "awaiting",
        }
    }

    /// Whether the worker is waiting for a human.
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Paused | Self::Awaiting)
    }
}

/// How a chat turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatTurnOutcome {
    Completed,
    Failed,
    /// A human interrupted it.
    Interrupted,
}

impl ChatTurnOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}

/// A controlled worker's tool call, before and after a human decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }
}

/// The longest `reason` a [`SecurityDecision`] keeps, in characters.
pub const MAX_DECISION_REASON_CHARS: usize = 512;

/// One security decision, as the audit trail keeps it.
///
/// INVARIANT: never holds file content or tool argument values; `subject`
/// names what was decided on and `reason` says why, both masked like every
/// journaled record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityDecision {
    pub outcome: DecisionOutcome,
    pub point: DecisionPoint,
    pub by: DecidedBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    /// The chat conversation the decision belongs to, for chat turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The path, tool name, or task decided on.
    pub subject: String,
    pub action: DecisionAction,
    /// The policy's error text or the human's reason; empty when none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl SecurityDecision {
    /// A decision with no task, agent, session, or reason yet.
    pub fn new(
        outcome: DecisionOutcome,
        point: DecisionPoint,
        by: DecidedBy,
        subject: impl Into<String>,
        action: DecisionAction,
    ) -> Self {
        Self {
            outcome,
            point,
            by,
            task_id: None,
            agent: None,
            session: None,
            subject: subject.into(),
            action,
            reason: String::new(),
        }
    }

    pub fn with_task(mut self, task_id: TaskId) -> Self {
        self.task_id = Some(task_id);
        self
    }

    pub fn with_agent(mut self, agent: AgentId) -> Self {
        self.agent = Some(agent);
        self
    }

    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// Keep `reason`, cut to [`MAX_DECISION_REASON_CHARS`].
    pub fn with_reason(mut self, reason: impl AsRef<str>) -> Self {
        let reason = reason.as_ref().trim();
        self.reason = match reason.char_indices().nth(MAX_DECISION_REASON_CHARS) {
            Some((end, _)) => format!("{}…", &reason[..end]),
            None => reason.to_owned(),
        };
        self
    }

    /// One line: outcome, point, who decided, action, subject, and reason.
    pub fn summary(&self) -> String {
        let mut line = format!(
            "{} {} by {}: {} {}",
            self.outcome.as_str(),
            self.point.as_str(),
            self.by.as_str(),
            self.action.as_str(),
            self.subject
        );
        if !self.reason.is_empty() {
            line.push_str(&format!(" — {}", self.reason));
        }
        line
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    Allowed,
    Denied,
}

impl DecisionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }
}

/// Where a decision was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionPoint {
    /// A repository capability check.
    Capability,
    /// A write to a file handed off to a child task.
    Handoff,
    /// A child task checked against its parent's authority.
    ChildAuthority,
    /// A destructive chat tool confirmation.
    Confirmation,
    /// A controlled worker's tool call.
    WorkerApproval,
    /// The merge of an unverified high-risk change.
    MergeGate,
    /// A command or program refused by the shell or command policy before
    /// its process started.
    ShellPolicy,
    /// A value the model gave an operator command tool's parameter, refused
    /// before the program ran.
    CommandValue,
    /// A path an agent gave a tool, refused as not a project path.
    ProjectPath,
}

impl DecisionPoint {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capability => "capability",
            Self::Handoff => "handoff",
            Self::ChildAuthority => "child_authority",
            Self::Confirmation => "confirmation",
            Self::WorkerApproval => "worker_approval",
            Self::MergeGate => "merge_gate",
            Self::ShellPolicy => "shell_policy",
            Self::CommandValue => "command_value",
            Self::ProjectPath => "project_path",
        }
    }
}

/// Who made a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecidedBy {
    /// A rule, with no one asked.
    Policy,
    /// A human answering through an authenticated daemon client; it does not
    /// name a person.
    Human,
    /// A human was asked and no answer came: it expired or the turn stopped.
    Unanswered,
}

impl DecidedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::Human => "human",
            Self::Unanswered => "unanswered",
        }
    }
}

/// What was decided on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionAction {
    Read,
    Write,
    Delete,
    Commit,
    Spawn,
    Run,
    Merge,
    /// A confirmation answered "allow once".
    AllowOnce,
    /// A confirmation answered "allow for the session".
    AllowSession,
    /// A confirmation answered "allow in this directory".
    AllowDir,
    /// A confirmation answered with a message to the agent instead.
    AskAgent,
    Deny,
    /// A worker's tool call approved.
    Approve,
    /// A worker released to go on alone; its pending call runs.
    Release,
    /// A turn started with destructive tools allowed without asking.
    PreAllow,
}

impl DecisionAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Delete => "delete",
            Self::Commit => "commit",
            Self::Spawn => "spawn",
            Self::Run => "run",
            Self::Merge => "merge",
            Self::AllowOnce => "allow_once",
            Self::AllowSession => "allow_session",
            Self::AllowDir => "allow_dir",
            Self::AskAgent => "ask_agent",
            Self::Deny => "deny",
            Self::Approve => "approve",
            Self::Release => "release",
            Self::PreAllow => "pre_allow",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSnapshot {
    pub id: SnapshotId,
    pub parent: Option<SnapshotId>,
    pub files: std::collections::HashMap<String, FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeProposal {
    pub id: crate::id::ProposalId,
    pub task_id: TaskId,
    pub agent_id: AgentId,
    pub based_on_snapshot: SnapshotId,
    pub changes: Vec<FileChange>,
    pub reasoning: String,
}

/// Files an attempt read that another task's commit then changed, or that
/// depend on files it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaleRead {
    /// The task whose commit changed them.
    pub by_task: TaskId,
    /// Repository-relative, `/`-separated, sorted; empty when only
    /// `affected` is set.
    pub paths: Vec<String>,
    /// Files the attempt read, unchanged, that name a changed file: what
    /// they rely on may have changed. Sorted; absent from older records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<ReadDependency>,
}

/// An assumption a worker stated that a change to the world made out of
/// date (I-077 S3), as the worker is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidatedAssumption {
    /// `<task>-a<n>`.
    pub id: String,
    /// The entity it is about (`rust:…#kind` or `file:…`).
    pub entity: String,
    /// What the worker assumed.
    pub statement: String,
    /// The world version whose change invalidated it.
    pub world_version: u64,
    /// Who made that change (`task <id>`, `chat <session>`, `outside
    /// koteli`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// An assumption a worker stated whose definition was renamed or moved
/// (I-080 S3): it now names the new id and stays open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenamedAssumption {
    /// `<task>-a<n>`.
    pub id: String,
    /// The entity it was about.
    pub from: String,
    /// The entity it is about now.
    pub to: String,
    pub statement: String,
}

/// Files an attempt read that a chat turn's commit then changed, or that
/// depend on files it changed: the chat-turn counterpart of [`StaleRead`].
///
/// WHY its own type: `StaleRead::by_task` is required in records and on the
/// wire, and a chat turn has no task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStaleRead {
    /// The chat session whose turn committed them.
    pub by_session: String,
    /// Repository-relative, `/`-separated, sorted; empty when only
    /// `affected` is set.
    pub paths: Vec<String>,
    /// Files the attempt read, unchanged, that name a changed file. Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<ReadDependency>,
}

/// A code-graph edge: `path` names `depends_on` (a `use` declaration or a
/// qualified path) at `line`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReadDependency {
    /// The file that was read, repository-relative and `/`-separated.
    pub path: String,
    /// The changed file it names.
    pub depends_on: String,
    /// The 1-based line in `path` of its first use of `depends_on`, or of
    /// `via` when the edge is a chain.
    pub line: usize,
    /// The file between them when `path` reaches `depends_on` through
    /// another file (`path` names `via`, which names `depends_on`); `None`
    /// for a direct edge. Absent from records before I-044 S2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl ReadDependency {
    /// `y.rs:3 uses x.rs`, or `c.rs:7 uses b.rs → a.rs` for a chain.
    pub fn short(&self) -> String {
        match &self.via {
            Some(via) => format!(
                "{}:{} uses {via} → {}",
                self.path, self.line, self.depends_on
            ),
            None => format!("{}:{} uses {}", self.path, self.line, self.depends_on),
        }
    }

    /// `y.rs (uses x.rs at line 3), …`; a chain reads `c.rs (uses b.rs at
    /// line 7, which uses a.rs)`.
    pub fn list(edges: &[Self]) -> String {
        edges
            .iter()
            .map(|edge| match &edge.via {
                Some(via) => format!(
                    "{} (uses {via} at line {}, which uses {})",
                    edge.path, edge.line, edge.depends_on
                ),
                None => format!(
                    "{} (uses {} at line {})",
                    edge.path, edge.depends_on, edge.line
                ),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub old_hash: Option<String>,
    pub new_content: Vec<u8>,
    pub change_type: ChangeType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeType {
    Create,
    Modify,
    Delete,
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conflict {
    pub resource: ResourceId,
    pub agents: Vec<AgentId>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: EventId,
    pub timestamp: DateTime<Utc>,
    pub agent_id: Option<AgentId>,
    pub event: Event,
    pub reasoning: Option<String>,
    pub parent_id: Option<EventId>,
}

/// Display tone of one line produced by [`Event::format_readable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventLineTone {
    Success,
    Failure,
    /// Model reasoning in flight (thinking markers and spinner frames).
    Thinking,
    /// Lifecycle progress: started, created, agents, builds.
    Progress,
    /// Needs a look: warnings, blocked tasks, notes.
    Attention,
    Neutral,
}

/// Classify a formatted event line by its leading marker.
///
/// WHY here: the GUI and TUI each sniffed the markers `format_readable`
/// emits and drifted (one coloured `⏳`/`🧠`, the other spinner frames);
/// the markers are defined in this module, so their meaning is too.
pub fn event_line_tone(line: &str) -> EventLineTone {
    let Some(marker) = line.chars().next() else {
        return EventLineTone::Neutral;
    };
    match marker {
        '✅' | '✔' => EventLineTone::Success,
        '❌' | '✘' => EventLineTone::Failure,
        '🧠' | '💭' | '⠋' | '⠙' | '⠹' | '⠸' | '⠼' | '⠴' | '⠦' | '⠧' | '⠇' | '⠏' => {
            EventLineTone::Thinking
        }
        '▶' | '📋' | '🤖' | '🔨' => EventLineTone::Progress,
        '⚠' | '📝' | '⏳' => EventLineTone::Attention,
        _ => EventLineTone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentControlMode, AgentMessageRole, ApprovalState, ChatTurnOutcome, DecisionPoint, Event,
    };
    use crate::error::SystemError;
    use crate::id::{AgentId, TaskId};

    #[test]
    fn successful_completion_reads_as_completed() {
        let line = Event::TaskCompleted(TaskId::new(), Ok(())).format_readable();
        assert!(line.starts_with("✅ Task completed"), "{line}");
    }

    #[test]
    fn completion_with_an_error_reads_as_failed() {
        let line = Event::TaskCompleted(TaskId::new(), Err(SystemError::Internal("boom".into())))
            .format_readable();
        assert!(line.starts_with("❌ Task failed"), "{line}");
        assert!(line.contains("boom"), "{line}");
    }

    #[test]
    fn formatted_lines_classify_by_their_marker() {
        use super::{EventLineTone, event_line_tone};
        let id = TaskId::new();
        let cases = [
            (Event::TaskCompleted(id, Ok(())), EventLineTone::Success),
            (
                Event::TaskCompleted(id, Err(SystemError::Internal("x".into()))),
                EventLineTone::Failure,
            ),
            (Event::TaskStarted(id), EventLineTone::Progress),
            (Event::TaskCreated(id), EventLineTone::Progress),
            (Event::TaskBlocked(id, vec![]), EventLineTone::Attention),
        ];
        for (event, tone) in cases {
            let line = event.format_readable();
            assert_eq!(event_line_tone(&line), tone, "{line}");
        }
        assert_eq!(event_line_tone("⠋ thinking"), EventLineTone::Thinking);
        assert_eq!(event_line_tone("plain"), EventLineTone::Neutral);
        assert_eq!(event_line_tone(""), EventLineTone::Neutral);
    }

    /// Pins the wire shape clients read from the event stream.
    #[test]
    fn steering_events_keep_their_wire_shape() {
        let id = AgentId::new();
        let task_id = TaskId::new();
        let message = serde_json::to_value(Event::AgentNodeMessage {
            id,
            task_id,
            role: AgentMessageRole::Human,
            content: "hi".into(),
        })
        .unwrap();
        assert_eq!(
            message,
            serde_json::json!({"AgentNodeMessage": {
                "id": id.0.to_string(),
                "task_id": task_id.0.to_string(),
                "role": "human",
                "content": "hi",
            }})
        );
        let control = serde_json::to_value(Event::AgentNodeControl {
            id,
            task_id,
            mode: AgentControlMode::Awaiting,
        })
        .unwrap();
        assert_eq!(control["AgentNodeControl"]["mode"], "awaiting");
        let approval = serde_json::to_value(Event::AgentNodeApproval {
            id,
            task_id,
            call_id: "call_1".into(),
            tool: "write_file".into(),
            args: "{}".into(),
            state: ApprovalState::Denied,
        })
        .unwrap();
        assert_eq!(approval["AgentNodeApproval"]["state"], "denied");
        assert_eq!(approval["AgentNodeApproval"]["call_id"], "call_1");

        let back: Event = serde_json::from_value(control).unwrap();
        assert!(matches!(
            back,
            Event::AgentNodeControl {
                mode: AgentControlMode::Awaiting,
                ..
            }
        ));
    }

    /// Pins every decision point's wire spelling, which the audit trail and
    /// `koteli-cli audit --output json` expose, to its `as_str`.
    #[test]
    fn decision_points_keep_their_wire_spelling() {
        for (point, wire) in [
            (DecisionPoint::Capability, "capability"),
            (DecisionPoint::Handoff, "handoff"),
            (DecisionPoint::ChildAuthority, "child_authority"),
            (DecisionPoint::Confirmation, "confirmation"),
            (DecisionPoint::WorkerApproval, "worker_approval"),
            (DecisionPoint::MergeGate, "merge_gate"),
            (DecisionPoint::ShellPolicy, "shell_policy"),
            (DecisionPoint::CommandValue, "command_value"),
            (DecisionPoint::ProjectPath, "project_path"),
        ] {
            assert_eq!(serde_json::to_value(point).unwrap(), wire);
            assert_eq!(point.as_str(), wire);
            let back: DecisionPoint = serde_json::from_value(wire.into()).unwrap();
            assert_eq!(back, point);
        }
    }

    /// Pins the chat-turn wire shape: ids only, a snake_case outcome, and no
    /// task or agent id, so task and agent filters leave them out.
    #[test]
    fn chat_turn_events_keep_their_wire_shape() {
        let started = Event::ChatTurnStarted {
            session: "conv".into(),
            turn_id: "turn".into(),
        };
        assert_eq!(
            serde_json::to_value(&started).unwrap(),
            serde_json::json!({"ChatTurnStarted": {"session": "conv", "turn_id": "turn"}})
        );
        assert_eq!((started.task_id(), started.agent_id()), (None, None));
        for (outcome, wire) in [
            (ChatTurnOutcome::Completed, "completed"),
            (ChatTurnOutcome::Failed, "failed"),
            (ChatTurnOutcome::Interrupted, "interrupted"),
        ] {
            let ended = serde_json::to_value(Event::ChatTurnEnded {
                session: "conv".into(),
                turn_id: "turn".into(),
                outcome,
            })
            .unwrap();
            assert_eq!(ended["ChatTurnEnded"]["outcome"], wire);
            assert_eq!(outcome.as_str(), wire);
            let back: Event = serde_json::from_value(ended).unwrap();
            assert!(matches!(back, Event::ChatTurnEnded { outcome: o, .. } if o == outcome));
        }
        assert!(
            serde_json::from_value::<Event>(serde_json::json!({"ChatTurnEnded": {
                "session": "conv", "turn_id": "turn", "outcome": "cancelled"
            }}))
            .is_err(),
            "an unknown outcome is refused"
        );

        let awaiting = Event::ChatTurnAwaiting {
            session: "conv".into(),
            turn_id: "turn".into(),
            tool: Some("write_file".into()),
        };
        assert_eq!(
            serde_json::to_value(&awaiting).unwrap(),
            serde_json::json!({"ChatTurnAwaiting": {
                "session": "conv", "turn_id": "turn", "tool": "write_file"
            }})
        );
        assert_eq!((awaiting.task_id(), awaiting.agent_id()), (None, None));
        let answered = Event::ChatTurnAwaiting {
            session: "conv".into(),
            turn_id: "turn".into(),
            tool: None,
        };
        assert_eq!(
            serde_json::to_value(&answered).unwrap(),
            serde_json::json!({"ChatTurnAwaiting": {"session": "conv", "turn_id": "turn"}})
        );
    }

    #[test]
    fn a_tool_call_recorded_before_durations_still_decodes() {
        let (id, task_id) = (AgentId::new(), TaskId::new());
        let old = serde_json::json!({ "AgentNodeToolCall": {
            "id": id, "task_id": task_id, "tool": "read_file", "args": "{}", "result": "ok"
        }});
        let decoded: Event = serde_json::from_value(old.clone()).unwrap();
        assert!(matches!(
            decoded,
            Event::AgentNodeToolCall {
                duration_ms: None,
                ..
            }
        ));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), old);
    }

    #[test]
    fn a_chain_edge_names_its_middle_file_and_a_direct_one_reads_as_before() {
        let direct: super::ReadDependency = serde_json::from_value(
            serde_json::json!({"path": "src/b.rs", "depends_on": "src/a.rs", "line": 2}),
        )
        .unwrap();
        assert_eq!(direct.via, None, "a record before I-044 S2 has no via");
        assert!(serde_json::to_value(&direct).unwrap().get("via").is_none());
        let chain = super::ReadDependency {
            path: "src/c.rs".into(),
            depends_on: "src/a.rs".into(),
            line: 7,
            via: Some("src/b.rs".into()),
        };
        let back: super::ReadDependency =
            serde_json::from_value(serde_json::to_value(&chain).unwrap()).unwrap();
        assert_eq!(back, chain);

        assert_eq!(direct.short(), "src/b.rs:2 uses src/a.rs");
        assert_eq!(chain.short(), "src/c.rs:7 uses src/b.rs → src/a.rs");
        assert_eq!(
            super::ReadDependency::list(&[direct, chain]),
            "src/b.rs (uses src/a.rs at line 2), src/c.rs (uses src/b.rs at line 7, which uses src/a.rs)"
        );
    }

    #[test]
    fn a_stale_read_keeps_its_dependents_and_reads_older_records_without_them() {
        let by_task = TaskId::new();
        let old = serde_json::json!({"by_task": by_task, "paths": ["src/x.rs"]});
        let decoded: super::StaleRead = serde_json::from_value(old.clone()).unwrap();
        assert!(decoded.affected.is_empty());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), old);

        let edge = super::ReadDependency {
            path: "src/y.rs".into(),
            depends_on: "src/x.rs".into(),
            line: 3,
            via: None,
        };
        let stale = super::StaleRead {
            by_task,
            paths: Vec::new(),
            affected: vec![edge.clone()],
        };
        let back: super::StaleRead =
            serde_json::from_value(serde_json::to_value(&stale).unwrap()).unwrap();
        assert_eq!(back, stale);

        let line = Event::TaskStale {
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            by_task,
            paths: Vec::new(),
            affected: vec![edge],
        }
        .format_readable();
        assert!(
            line.ends_with("changed; may affect src/y.rs (uses src/x.rs at line 3)"),
            "{line}"
        );
    }

    #[test]
    fn a_chat_stale_read_names_its_session_and_pins_its_wire_shape() {
        let task_id = TaskId::new();
        let agent_id = AgentId::new();
        let event = Event::TaskStaleByChat {
            task_id,
            agent_id,
            by_session: "chat-1".into(),
            paths: vec!["src/a.rs".into()],
            affected: Vec::new(),
        };
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({"TaskStaleByChat": {
                "task_id": task_id, "agent_id": agent_id,
                "by_session": "chat-1", "paths": ["src/a.rs"]
            }})
        );
        assert_eq!(event.task_id(), Some(task_id));
        assert_eq!(event.agent_id(), Some(agent_id));
        assert_eq!(
            event.format_readable(),
            format!("⚠ Task {task_id} read files a turn of chat chat-1 changed: src/a.rs")
        );

        let record = serde_json::json!({"by_session": "chat-1", "paths": ["src/a.rs"]});
        let decoded: super::ChatStaleRead = serde_json::from_value(record.clone()).unwrap();
        assert!(decoded.affected.is_empty());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), record);
    }
}
