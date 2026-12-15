//! `run_coding_task`: a daemon chat turn hands a scoped code change to the
//! task pipeline and waits for its outcome.
//!
//! WHY: the turn runs in the process that owns the task runtime, so
//! delegation is an in-process submission, not a client round trip. The
//! outcome is read from the runtime snapshot — the way `CoordinatorAgent`
//! reads its children's — and the lossy event journal only enriches the
//! report handed back to the model.

mod approval;
mod report;

use koteli_shared::context::truncate_chars;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::authority::SpawnLimits;
use koteli_core::chat::ChatEvent;
use koteli_core::repository::WorkspaceRepository;
use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_core::state_delta::{DeltaKind, DeltaLog, EvidenceRef};
use koteli_core::task_policy::{self, Coupling, DelegationRefusal, TargetJoin};
use koteli_core::tool::{Tool, ToolCall, ToolConcurrency, ToolDef, ToolResult};
use koteli_core::validation::{ValidationResult, ValidationStatus};
use koteli_protocol::{EventGap, EventGapReason};
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{
    RiskLevel, Task, TaskBudget, TaskState, ToolPermissions, target_includes_path,
};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{debug, info, warn};

use crate::agent::{PlanLog, ResumePlan, Resumes, ReviewSpend, TargetCoupling};
use crate::chat_tools::coding_task::{self, CodingTaskArgs, tests_as_prose, without_covered};
use crate::chat_tools::paths::{root_prefix, to_inner, to_outer};
use crate::daemon::{
    CursorEvent, EventService, EventServiceError, EventStream, EventStreamFilter, TaskRequest,
    build_task, clone_for_retry,
};
pub use approval::ChatApprovals;
pub(super) use approval::GATE_CONFIRMATION;
use report::{Settled, TaskStory, render, risk_factors};

/// How long a delegation waits before resuming a task that failed because
/// the model provider was unavailable, one entry per resumption.
///
/// WHY in the call: the chat model cannot run `task retry`, and told to,
/// it delegated the same work again from nothing (seen live), losing the
/// checkpoint the failed attempt kept. The resumed task continues from it.
const PROVIDER_COOLDOWNS: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(60),
];

/// Delegations one turn may start.
///
/// WHY: each is a separate model run with its own validation, and a turn
/// that keeps delegating is more likely looping than working.
const MAX_TASKS_PER_TURN: usize = 8;

/// Total-token cap for a delegated task's tool loop.
///
/// WHY: the default task budget (4 000 tokens) caps the whole loop, and a
/// real provider spends that on a single request carrying file context.
const TASK_MAX_TOKENS: u64 = 200_000;

/// Wall-clock budget for a delegated task, queueing and validation included.
///
/// WHY: long enough for a worker run plus the validation build of a
/// mid-sized project; the user can interrupt the turn sooner.
const TASK_MAX_DURATION: Duration = Duration::from_secs(600);

/// [`TASK_MAX_TOKENS`] for a task delegated on a local provider.
///
/// WHY (I-083 F31, the user's choice of 2026-12-02): live, one whole-crate
/// attempt on LM Studio spent the 200 000 tokens; local tokens cost nothing.
const LOCAL_TASK_MAX_TOKENS: u64 = 600_000;

/// [`TASK_MAX_DURATION`] for a task delegated on a local provider.
///
/// WHY (I-083 F31): live, a whole-crate attempt on LM Studio wrote six files
/// in nine minutes and was discarded at 600 s.
const LOCAL_TASK_MAX_DURATION: Duration = Duration::from_secs(1800);

/// How long past its budget a turn waits before cancelling the task itself.
///
/// WHY: the runtime enforces the budget once a task runs, but a task still
/// queued behind busy workers has no deadline of its own.
const WAIT_GRACE: Duration = Duration::from_secs(30);

/// How often the runtime snapshot is read while a delegated task runs.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Longest progress line forwarded to the turn, in characters.
///
/// WHY: `AgentNodeThinking` steps can carry whole paragraphs; the line is a
/// status hint, not content, so it is cut on a character boundary.
const PROGRESS_LINE_CHARS: usize = 200;

/// Minimum gap between two progress lines of one delegation.
///
/// WHY: a coordinator plus workers can emit dozens of events per second, while
/// the chat channel holds 256 deltas and the session replays 4 096. Progress
/// is sampled, not forwarded wholesale.
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Longest a critical line waits for room in a full turn channel.
///
/// WHY: a critical delta must not be dropped like routine progress, but a
/// turn that stopped reading must not stall the wait for its outcome.
const CRITICAL_SEND_LIMIT: Duration = Duration::from_secs(1);

/// How often one delegation reopens its journal stream after a retention gap.
///
/// WHY: a journal evicting faster than the turn reads would otherwise make the
/// follower chase the oldest cursor forever.
const MAX_RESYNCS: usize = 3;

/// Longest the follower reads on once the outcome is known.
///
/// WHY: the runtime records a task merged before it journals the commit, so
/// the commit's evidence can trail the snapshot that ended the wait.
const DRAIN_LIMIT: Duration = Duration::from_millis(200);

/// Whether a turn's delegated work may have reached the workspace.
///
/// WHY: the task pipeline commits a delegated change itself, outside the
/// turn's transaction, so rolling the turn back leaves it in place. A failed
/// turn that delegated work must not be replayed as if nothing had run.
#[derive(Clone, Debug, Default)]
pub(super) struct DelegatedWork(Arc<AtomicBool>);

impl DelegatedWork {
    pub(super) fn record(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(super) fn committed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Where a delegation publishes live progress, when its turn listens.
///
/// WHY: the tool is built before the turn's event channel exists — the channel
/// is created inside `run_turn` — so the sender arrives through shared state
/// instead of the constructor. `DelegatedWork` follows the same pattern in the
/// other direction. Absent by default: callers that never set it keep the old
/// blocking wait, which is also what every existing test does.
#[derive(Clone, Debug, Default)]
pub(super) struct ProgressSink {
    sender: Arc<tokio::sync::Mutex<Option<mpsc::Sender<ChatEvent>>>>,
    /// The tool call the lines belong to, so a client shows each
    /// delegation's progress under its own call when several run at once.
    call_id: Option<String>,
    /// Held while the turn's human is asked something.
    ///
    /// WHY: delegations of one turn may run together, and a client shows one
    /// question at a time; a second would replace the first unanswered.
    asking: Arc<tokio::sync::Mutex<()>>,
    /// Set once the session's human allowed every destructive call: before
    /// the turn, or by answering any of its confirmations so.
    ///
    /// WHY here: the turn and its change agents ask through this sink, and
    /// an allow given to one holds for all (ADR-0024 Decision 4).
    allowed: Arc<std::sync::atomic::AtomicBool>,
}

impl ProgressSink {
    /// Remember the turn's event channel. Called once by `run_turn`.
    pub(super) async fn set(&self, sender: mpsc::Sender<ChatEvent>) {
        *self.sender.lock().await = Some(sender);
    }

    /// This sink, with its lines marked as `call_id`'s.
    pub(super) fn for_call(&self, call_id: &str) -> Self {
        Self {
            call_id: Some(call_id.to_owned()),
            ..self.clone()
        }
    }

    fn progress(&self, task_id: TaskId, text: String) -> ChatEvent {
        ChatEvent::ToolProgress {
            task_id,
            text,
            call_id: self.call_id.clone(),
        }
    }

    /// Offer one progress line to the turn. Never blocks: a full or closed
    /// channel drops the line, and a turn that never set a sink skips it.
    pub(super) async fn publish(&self, task_id: TaskId, text: String) {
        let guard = self.sender.lock().await;
        if let Some(sender) = guard.as_ref() {
            let _ = sender.try_send(self.progress(task_id, text));
        }
    }

    /// Hand one critical line to the turn, waiting up to
    /// [`CRITICAL_SEND_LIMIT`] for room in a full channel.
    async fn publish_now(&self, task_id: TaskId, text: String) {
        let Some(sender) = self.sender().await else {
            return;
        };
        let event = self.progress(task_id, text);
        match tokio::time::timeout(CRITICAL_SEND_LIMIT, sender.send(event)).await {
            Ok(_) => {}
            Err(_) => {
                warn!(task = %task_id, "a critical delegation line was dropped: the turn channel stayed full")
            }
        }
    }

    /// The turn's sender, if one is set.
    ///
    /// WHY a clone: `clear` takes the lock, so it is not held while waiting.
    async fn sender(&self) -> Option<mpsc::Sender<ChatEvent>> {
        self.sender.lock().await.clone()
    }

    /// Note that the session's human allowed every destructive call.
    pub(super) fn allow_session(&self) {
        self.allowed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the session's human allowed every destructive call.
    pub(super) fn session_allowed(&self) -> bool {
        self.allowed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Forget the turn's event channel.
    ///
    /// WHY: the channel stays open while any sender lives, and the forward
    /// loop ends only at end-of-stream. Called when the turn future finishes —
    /// every delegation of the turn, concurrent ones included, has returned
    /// by then — so a retained clone can never wedge the join with the
    /// forwarder.
    pub(super) async fn clear(&self) {
        *self.sender.lock().await = None;
    }

    /// Whether a sender is currently published.
    #[cfg(test)]
    pub(super) fn is_set(&self) -> bool {
        self.sender
            .try_lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }
}

/// A delegated task as one runtime snapshot saw it.
#[derive(Clone, Debug)]
pub(super) struct TaskReading {
    pub(super) state: TaskState,
    /// Agents running the task right now: its worker, or its coordinator
    /// while the children run.
    pub(super) agents: Vec<AgentId>,
    /// Tasks owned by the agents the read asked about or saw running.
    pub(super) children: Vec<ChildReading>,
    /// The checks the system ran on the task's latest validated attempt.
    pub(super) checks: Vec<ValidationResult>,
    /// The two attempts that failed the same way, when the system stopped
    /// the retries for it (I-034 S2).
    pub(super) stopped: Option<(usize, usize)>,
}

/// One sub-task a coordinator split a delegated task into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildReading {
    pub(super) id: TaskId,
    /// Repository-relative targets, `/`-separated: one plan step's group.
    pub(super) targets: Vec<String>,
    pub(super) state: TaskState,
    /// The checks the system ran on the sub-task's latest validated attempt.
    pub(super) checks: Vec<ValidationResult>,
}

/// The unfinished tasks among `tasks` that conversation `session`
/// delegated, and their descendants, each with its worker in `agents` when
/// one runs (I-063 S2).
pub(super) fn running_of(
    tasks: &std::collections::HashMap<TaskId, Task>,
    agents: &std::collections::HashMap<AgentId, TaskId>,
    session: &str,
) -> Vec<super::injection::RunningTask> {
    let mut ours: HashSet<TaskId> = tasks
        .values()
        .filter(|task| task.session.as_deref() == Some(session))
        .map(|task| task.id)
        .collect();
    // WHY descendants: a coordinator's workers run on its child tasks.
    loop {
        let before = ours.len();
        for task in tasks.values() {
            if task.parent.is_some_and(|parent| ours.contains(&parent)) {
                ours.insert(task.id);
            }
        }
        if ours.len() == before {
            break;
        }
    }
    tasks
        .values()
        .filter(|task| ours.contains(&task.id) && !task.state.is_terminal())
        .map(|task| super::injection::RunningTask {
            task_id: task.id,
            targets: task
                .target_paths()
                .iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect(),
            agent: agents
                .iter()
                .find(|(_, running)| **running == task.id)
                .map(|(agent, _)| *agent),
            created_at: task.created_at,
        })
        .collect()
}

/// The runtime operations delegation needs.
///
/// WHY: a narrow seam, so tests script task outcomes without a scheduler.
#[async_trait]
pub(super) trait CodingTaskRuntime: Send + Sync {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError>;
    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError>;
    /// Read `task_id` and the children owned by `owners` from one snapshot.
    async fn read_task(
        &self,
        task_id: TaskId,
        owners: &HashSet<AgentId>,
    ) -> Result<TaskReading, RuntimeError>;

    /// The unfinished tasks conversation `session` delegated, and their descendants,
    /// each with its worker when one runs (I-063 S2); none by default.
    async fn running_tasks(&self, _session: &str) -> Vec<super::injection::RunningTask> {
        Vec::new()
    }

    /// Hand `text` to the running worker `agent` as a steering ask.
    async fn ask(&self, _agent: AgentId, _text: String) -> Result<(), RuntimeError> {
        Err(RuntimeError::Unavailable)
    }

    /// Send `steer` to the running worker `agent` (I-074 S2).
    async fn steer(
        &self,
        _agent: AgentId,
        _steer: koteli_shared::message::AgentSteer,
    ) -> Result<(), RuntimeError> {
        Err(RuntimeError::Unavailable)
    }

    /// What the unfinished tasks of `domain` spent in their finished
    /// attempts (I-073 S2); none by default.
    async fn running_spend(
        &self,
        _domain: &str,
        _named: &koteli_core::scheduler::NamedDomains,
    ) -> Vec<koteli_core::usage::AttemptUsage> {
        Vec::new()
    }
}

#[async_trait]
impl CodingTaskRuntime for RuntimeHandle {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
        RuntimeHandle::submit_task(self, task).await
    }

    async fn running_tasks(&self, session: &str) -> Vec<super::injection::RunningTask> {
        let Ok(snapshot) = self.snapshot().await else {
            return Vec::new();
        };
        running_of(snapshot.tasks(), snapshot.running_agents(), session)
    }

    async fn running_spend(
        &self,
        domain: &str,
        named: &koteli_core::scheduler::NamedDomains,
    ) -> Vec<koteli_core::usage::AttemptUsage> {
        let Ok(snapshot) = self.snapshot().await else {
            return Vec::new();
        };
        snapshot
            .tasks()
            .values()
            .filter(|task| !task.state.is_terminal())
            .filter(|task| named.domain_of(task).as_deref() == Some(domain))
            .filter_map(|task| snapshot.timing(task.id))
            .flat_map(|timing| {
                timing
                    .attempts
                    .iter()
                    .filter_map(|attempt| attempt.usage.clone())
            })
            .collect()
    }

    async fn steer(
        &self,
        agent: AgentId,
        steer: koteli_shared::message::AgentSteer,
    ) -> Result<(), RuntimeError> {
        self.send_to_agent(agent, koteli_shared::message::Message::Steer(steer))
            .await
    }

    async fn ask(&self, agent: AgentId, text: String) -> Result<(), RuntimeError> {
        self.send_to_agent(
            agent,
            koteli_shared::message::Message::Steer(koteli_shared::message::AgentSteer::Ask {
                text,
            }),
        )
        .await
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        RuntimeHandle::cancel_task(self, task_id).await
    }

    async fn read_task(
        &self,
        task_id: TaskId,
        owners: &HashSet<AgentId>,
    ) -> Result<TaskReading, RuntimeError> {
        let snapshot = self.snapshot().await?;
        let state = snapshot
            .task(task_id)
            .map(|task| task.state)
            .ok_or(RuntimeError::TaskNotFound(task_id))?;
        let agents: Vec<AgentId> = snapshot
            .running_agents()
            .iter()
            .filter(|(_, running)| **running == task_id)
            .map(|(agent, _)| *agent)
            .collect();
        let mut children: Vec<ChildReading> = snapshot
            .tasks()
            .values()
            .filter(|task| {
                task.owner
                    .is_some_and(|owner| owners.contains(&owner) || agents.contains(&owner))
                    || descends_from(snapshot.tasks(), task, task_id)
            })
            .map(|task| ChildReading {
                id: task.id,
                targets: task
                    .writable_paths()
                    .iter()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .collect(),
                state: task.state,
                checks: snapshot.checks(task.id).to_vec(),
            })
            .collect();
        children.sort_by(|left, right| left.targets.cmp(&right.targets));
        Ok(TaskReading {
            state,
            agents,
            children,
            checks: snapshot.checks(task_id).to_vec(),
            // WHY only when retries ended: the same attempts on a task still
            // retrying, or merged, are no stop.
            stopped: (state == TaskState::RetryExhausted)
                .then(|| snapshot.timing(task_id))
                .flatten()
                .and_then(|timing| koteli_core::re_evaluation::no_progress(&timing.attempts)),
        })
    }
}

/// The report line naming the attempts a provider outage failed and the
/// one the report describes.
fn outages_line(outages: &[TaskId], last: TaskId) -> String {
    let chain: Vec<String> = outages
        .iter()
        .chain(std::iter::once(&last))
        .map(TaskId::to_string)
        .collect();
    format!(
        "Resumed by the system after the model provider was unavailable {}: {}; the outcome above is the last attempt's.",
        match outages.len() {
            1 => "once".to_owned(),
            count => format!("{count} times"),
        },
        chain.join(" → ")
    )
}

/// `text` with `line` inserted after its first line.
fn with_second_line(text: String, line: &str) -> String {
    match text.split_once('\n') {
        Some((head, rest)) => format!("{head}\n{line}\n{rest}"),
        None => format!("{text}\n{line}"),
    }
}

/// Whether `task` sits below `ancestor` in the runtime's parent chains.
///
/// WHY by parent, not only by owner: a sub-agent's own children belong to
/// an agent the delegation never saw running, yet the task answers for
/// them too (Roadmap 4.1).
fn descends_from(tasks: &HashMap<TaskId, Task>, task: &Task, ancestor: TaskId) -> bool {
    std::iter::successors(task.parent, |id| tasks.get(id).and_then(|task| task.parent))
        // INVARIANT: the runtime links a child only to an earlier task, so a
        // chain never loops; the bound just keeps a corrupt map finite.
        .take(SpawnLimits::MAX_DEPTH)
        .any(|id| id == ancestor)
}

/// How long a delegation waits, and how often it looks.
#[derive(Clone, Copy, Debug)]
struct WaitLimits {
    /// When a call gives up on its task and cancels it.
    deadline: Duration,
    poll: Duration,
}

impl Default for WaitLimits {
    fn default() -> Self {
        Self {
            deadline: TASK_MAX_DURATION + WAIT_GRACE,
            poll: POLL_INTERVAL,
        }
    }
}

/// A domain spend limit with what it needs to be checked (I-073 S2).
#[derive(Clone)]
struct SpendGate {
    limits: koteli_core::domain_spend::SpendLimits,
    prices: koteli_core::usage::PriceTable,
    log: Arc<dyn koteli_core::execution::UsageLog>,
    /// The names a domain is known by (I-073 S3).
    named: koteli_core::scheduler::NamedDomains,
}

/// The task pipeline daemon chat turns delegate coding work to.
#[derive(Clone)]
pub struct CodingTaskPipeline {
    runtime: Arc<dyn CodingTaskRuntime>,
    events: EventService,
    /// The directory task targets are relative to: the task repository root.
    repository_root: PathBuf,
    limits: WaitLimits,
    /// Where the completion gate finds the human to ask for each delegation.
    approvals: ChatApprovals,
    /// The plans the behavior factory compiled for each task.
    plans: PlanLog,
    /// The tokens each task's independent reviews spent.
    reviews: ReviewSpend,
    /// Where a resumed task finds the checkpoint of the attempt it resumes.
    resumes: Resumes,
    /// See [`PROVIDER_COOLDOWNS`].
    provider_cooldowns: Vec<Duration>,
    /// Whether an elevated or high-risk Rust task gets a Tester step
    /// (`[tester] enabled`, I-052 S2).
    tester: bool,
    /// What a domain may spend, the prices that weigh it, and the log of
    /// finished tasks' spend (I-073 S2).
    spend: Option<SpendGate>,
    /// Whether a chat turn's delegation of one file or one coupled group is
    /// refused (I-087 S3).
    guard: bool,
    /// Where the guard reads the targets' coupling: the behavior factory's,
    /// which plans each task. Without it only the build structure joins
    /// targets.
    coupling: Option<Arc<dyn TargetCoupling>>,
}

/// The test file a Tester writes for `task`, when it gets one: its risk is
/// elevated or high and a target is a `.rs` file of a library crate under
/// `root` (integration tests can only use a library) (I-052 S2).
pub(super) fn tester_target(root: &Path, task: &Task) -> Option<String> {
    if task.brief.risk.level < RiskLevel::Elevated {
        return None;
    }
    let short: String = task
        .id
        .to_string()
        .trim_start_matches("task-")
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(8)
        .collect();
    task.writable_paths().iter().find_map(|path| {
        let target = path.to_string_lossy().replace('\\', "/");
        if !target.ends_with(".rs") {
            return None;
        }
        let src = koteli_core::reference_coupling::rust_crate_src(&target)?;
        let crate_dir = match src.as_str() {
            "src" => String::new(),
            other => format!("{}/", other.strip_suffix("/src")?),
        };
        let library = root.join(&crate_dir).join("src/lib.rs");
        let manifest = root.join(&crate_dir).join("Cargo.toml");
        (library.is_file() && manifest.is_file())
            .then(|| format!("{crate_dir}tests/koteli_{short}.rs"))
    })
}

/// The turn a delegation tool is built for.
pub(super) struct DelegatingTurn {
    /// The confined turn root.
    pub(super) root: PathBuf,
    pub(super) permissions: ToolPermissions,
    /// The turn's profile; its tasks run on the same model.
    pub(super) profile: Option<String>,
    /// The model (`provider/model`) the turn ran on, when it named or
    /// remembered one; its tasks run on it too (I-082 F21).
    pub(super) model: Option<String>,
    /// The profile whose model the turn answered on, when one was picked as
    /// the model; its tasks run on that model too (I-083 R1).
    pub(super) model_profile: Option<String>,
    /// Whether the turn's model runs on a local provider, so its tasks get
    /// the longer limits (I-083 F31).
    pub(super) local_model: bool,
    /// The overlay the turn's file tools write into.
    pub(super) overlay: Arc<WorkspaceRepository>,
    pub(super) delegated: DelegatedWork,
    /// Where the delegation streams progress while it waits.
    pub(super) progress: ProgressSink,
    /// The conversation the turn belongs to; its tasks belong to it too
    /// (ADR-0012).
    pub(super) session: String,
}

impl CodingTaskPipeline {
    /// The unfinished tasks chat `session` delegated (I-063 S2).
    pub(crate) async fn running_tasks(&self, session: &str) -> Vec<super::injection::RunningTask> {
        self.runtime.running_tasks(session).await
    }

    /// Hand `text` to `task`'s running worker `agent` as a steering ask,
    /// kept with the task first so a worker resumed after a restart still
    /// gets it (I-059 S4b).
    pub(crate) async fn ask_worker(
        &self,
        task: TaskId,
        agent: AgentId,
        text: &str,
    ) -> Result<(), String> {
        if let Some(store) = self.resumes.store()
            && let Err(error) = store.append_ask(task, text).await
        {
            warn!(task = %task, %error, "an injected ask was not kept; it reaches the running worker but not one resumed after a restart");
        }
        self.runtime
            .ask(agent, text.to_owned())
            .await
            .map_err(|error| error.to_string())
    }

    /// Pause, resume, or redirect `task`'s running worker `agent` from chat
    /// (I-074 S2). A pause is kept with the task first, so a worker resumed
    /// after a restart is still paused (I-072 S3), and a resume forgets it.
    pub(crate) async fn steer_worker(
        &self,
        task: TaskId,
        agent: AgentId,
        control: &super::injection::Control,
    ) -> Result<(), String> {
        use super::injection::Control;
        use koteli_core::execution::ControlRequest;
        use koteli_shared::message::AgentSteer;
        let (kept, steer) = match control {
            Control::Redirect(text) => {
                return self
                    .ask_worker(
                        task,
                        agent,
                        &format!("The human redirects this task: {text}"),
                    )
                    .await;
            }
            Control::Pause => (Some(ControlRequest::Interrupt), AgentSteer::Interrupt),
            Control::Resume => (None, AgentSteer::Release),
        };
        if let Some(store) = self.resumes.store()
            && let Err(error) = store.set_control(task, kept).await
        {
            warn!(task = %task, %error, "a chat control request was not kept; it steers the running worker but not one resumed after a restart");
        }
        self.runtime
            .steer(agent, steer)
            .await
            .map_err(|error| error.to_string())
    }

    /// Delegate through `runtime`, whose task repository is rooted at
    /// `repository_root`.
    pub fn new(runtime: RuntimeHandle, events: EventService, repository_root: PathBuf) -> Self {
        Self::with_runtime(Arc::new(runtime), events, repository_root)
    }

    pub(super) fn with_runtime(
        runtime: Arc<dyn CodingTaskRuntime>,
        events: EventService,
        repository_root: PathBuf,
    ) -> Self {
        Self {
            runtime,
            events,
            repository_root,
            limits: WaitLimits::default(),
            approvals: ChatApprovals::default(),
            plans: PlanLog::default(),
            reviews: ReviewSpend::default(),
            resumes: Resumes::default(),
            provider_cooldowns: PROVIDER_COOLDOWNS.to_vec(),
            tester: false,
            spend: None,
            guard: true,
            coupling: None,
        }
    }

    /// Read the delegation guard's coupling from `coupling`, the one each
    /// task's plan is compiled from (I-087 S3).
    pub(crate) fn with_coupling(mut self, coupling: Arc<dyn TargetCoupling>) -> Self {
        self.coupling = Some(coupling);
        self
    }

    /// Refuse a delegation whose domain spent its `limits` (I-073 S2), as
    /// read from `log` and priced by `prices`.
    pub fn with_spend_limits(
        mut self,
        limits: koteli_core::domain_spend::SpendLimits,
        prices: koteli_core::usage::PriceTable,
        log: Arc<dyn koteli_core::execution::UsageLog>,
        named: koteli_core::scheduler::NamedDomains,
    ) -> Self {
        self.spend = limits.any().then_some(SpendGate {
            named,
            limits,
            prices,
            log,
        });
        self
    }

    /// Give elevated and high-risk Rust tasks a Tester step when `enabled`
    /// (`[tester] enabled`, I-052 S2).
    pub fn with_tester(mut self, enabled: bool) -> Self {
        self.tester = enabled;
        self
    }

    /// Resume a task a provider outage failed from the checkpoints in
    /// `resumes`, the ones `task retry` uses.
    pub fn with_resumes(mut self, resumes: Resumes) -> Self {
        self.resumes = resumes;
        self
    }

    /// Register each delegation's human with `approvals`, the completion
    /// gate the runtime's workflow asks.
    pub fn with_approvals(mut self, approvals: ChatApprovals) -> Self {
        self.approvals = approvals;
        self
    }

    /// Report each delegation's plan from `plans`, which the behavior
    /// factory writes.
    pub fn with_plans(mut self, plans: PlanLog) -> Self {
        self.plans = plans;
        self
    }

    /// Report each delegation's review tokens from `reviews`, which the
    /// reviewer writes.
    pub fn with_reviews(mut self, reviews: ReviewSpend) -> Self {
        self.reviews = reviews;
        self
    }

    /// The delegation tool for one turn, or `None` when it may not delegate.
    ///
    /// Presence is authorization: a turn is offered the tool only when its
    /// grant allows delegation (write and execute, see
    /// [`coding_task::delegation_granted`]) and it is rooted inside the task
    /// repository, where a task can name its files.
    /// The merge approvals, which also hold the gates parked for a
    /// conversation's next turn.
    pub(super) fn approvals(&self) -> ChatApprovals {
        self.approvals.clone()
    }

    pub(super) fn tool_for_turn(&self, turn: DelegatingTurn) -> Option<Arc<dyn Tool>> {
        if !coding_task::delegation_granted(turn.permissions) {
            return None;
        }
        let prefix = match root_prefix(&self.repository_root, &turn.root) {
            Ok(prefix) => prefix,
            Err(reason) => {
                info!("run_coding_task is not offered: {reason}");
                return None;
            }
        };
        Some(Arc::new(RunCodingTask {
            pipeline: self.clone(),
            root: turn.root,
            prefix,
            profile: turn.profile,
            model: turn.model,
            model_profile: turn.model_profile,
            local_model: turn.local_model,
            overlay: turn.overlay,
            delegated: turn.delegated,
            progress: turn.progress,
            session: turn.session,
            started: AtomicUsize::new(0),
            guarded: self.guard,
        }))
    }

    /// Run `args` (as `run_coding_task` takes them) for a paired peer, whose
    /// requests belong to `session` (`peer:<node>`), as if this daemon's own
    /// chat agent delegated it: the same plan, checks, review, and
    /// approvals (I-059 S2). The delegation report, or why it failed.
    ///
    /// WHY a delegation and not a submitted task: only agents create tasks
    /// (ADR-0012), and a peer is the asking node's agent.
    pub(crate) async fn run_for_peer(
        &self,
        overlay: Arc<WorkspaceRepository>,
        session: String,
        args: &Value,
    ) -> Result<String, String> {
        let tool = RunCodingTask {
            pipeline: self.clone(),
            root: self.repository_root.clone(),
            prefix: String::new(),
            profile: None,
            model: None,
            model_profile: None,
            local_model: false,
            overlay,
            delegated: DelegatedWork::default(),
            progress: ProgressSink::default(),
            session,
            started: AtomicUsize::new(0),
            // WHY unguarded: the guard tells a turn to make the change
            // itself, and a peer's agent cannot edit this daemon's files.
            guarded: false,
        };
        tool.delegate_with(args, &ProgressSink::default()).await
    }

    /// Wait for `task_id` to end, cancelling it if the deadline passes first.
    ///
    /// The task's state deltas stream into the turn while it waits (see
    /// [`DeltaFollower`]); a lost or lagged journal only thins them, never the
    /// outcome, which still comes from the runtime snapshot.
    ///
    /// `extra` lengthens the wait for a task whose own time limit is longer
    /// than [`TASK_MAX_DURATION`] (I-083 F31).
    async fn settle(
        &self,
        task_id: TaskId,
        start_cursor: u64,
        progress: &ProgressSink,
        extra: Duration,
    ) -> (Settled, Followed) {
        let mut follower = DeltaFollower::open(&self.events, task_id, start_cursor, progress).await;
        let settled = self.wait(task_id, &mut follower, progress, extra).await;
        follower.drain(&self.events, progress).await;
        (settled, follower.finish())
    }

    async fn wait(
        &self,
        task_id: TaskId,
        follower: &mut DeltaFollower,
        progress: &ProgressSink,
        extra: Duration,
    ) -> Settled {
        let mut owners = HashSet::new();
        let mut last = None;
        let mut deadline = Instant::now() + self.limits.deadline + extra;
        // When the task was last seen suspended for an unavailable provider.
        let mut suspended_since: Option<Instant> = None;
        let mut poll = tokio::time::interval(self.limits.poll);
        poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = poll.tick() => {}
                () = tokio::time::sleep_until(deadline) => break,
                frame = follower.recv(), if follower.is_open() => {
                    follower.on_frame(frame, &self.events, progress).await;
                    continue;
                }
            }
            match self.runtime.read_task(task_id, &owners).await {
                Ok(reading) => {
                    owners.extend(reading.agents.iter().copied());
                    follower.learn(&reading);
                    // WHY: the runtime retries a suspended task on its own
                    // (ADR-0017 Decision 4); the time it waits for the
                    // provider must not run this wait out and cancel it.
                    let now = Instant::now();
                    if reading.state == TaskState::Suspended {
                        match suspended_since.replace(now) {
                            Some(seen) => deadline += now - seen,
                            None => {
                                progress
                                    .publish_now(
                                        task_id,
                                        "suspended: the model provider is unavailable; the task tries again every minute for up to 30 minutes".to_owned(),
                                    )
                                    .await;
                            }
                        }
                    } else {
                        suspended_since = None;
                    }
                    if reading.state.is_terminal() {
                        let reading = self
                            .final_reading(task_id, owners)
                            .await
                            .filter(|reread| reread.state.is_terminal())
                            .unwrap_or(reading);
                        follower.learn(&reading);
                        return Settled::Finished(reading);
                    }
                    last = Some(reading);
                }
                Err(error) => {
                    return Settled::Lost {
                        error: error.to_string(),
                        last,
                    };
                }
            }
        }

        let cancelled = self.runtime.cancel_task(task_id).await;
        let reread = self.final_reading(task_id, owners).await;
        match cancelled {
            Ok(()) => Settled::Cancelled {
                last: reread.or(last),
            },
            // It ended between the last read and the cancellation.
            Err(RuntimeError::TaskAlreadyTerminal { .. }) => match reread {
                Some(reading) if reading.state.is_terminal() => Settled::Finished(reading),
                reading => Settled::Lost {
                    error: "it ended while being cancelled".into(),
                    last: reading.or(last),
                },
            },
            Err(RuntimeError::CommitInProgress(_)) => Settled::Committing {
                last: reread.or(last),
            },
            Err(error) => Settled::Lost {
                error: format!("cancelling it failed: {error}"),
                last: reread.or(last),
            },
        }
    }

    /// Read `task_id` once more, asking for the children of every agent known
    /// to have run it.
    ///
    /// WHY: a coordinator shows in the snapshot only while it runs, and a
    /// quick split can finish before the first poll sees it. The journal
    /// keeps the dispatch record naming each agent a task was given, and the
    /// children are found by that owner.
    async fn final_reading(
        &self,
        task_id: TaskId,
        polled: HashSet<AgentId>,
    ) -> Option<TaskReading> {
        let dispatched = self
            .events
            .task_history(task_id)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                Event::AgentNodeSpawned {
                    id, task_id: ran, ..
                } if ran == task_id => Some(id),
                _ => None,
            });
        let owners: HashSet<AgentId> = polled.into_iter().chain(dispatched).collect();
        self.runtime.read_task(task_id, &owners).await.ok()
    }

    /// What the journal retained about `task_id` and its sub-tasks.
    async fn story(&self, task_id: TaskId, children: &[ChildReading]) -> TaskStory {
        let mut story = TaskStory::default();
        story.absorb(None, &self.events.task_history(task_id).await);
        for child in children {
            story.absorb(
                Some(child.targets.as_slice()),
                &self.events.task_history(child.id).await,
            );
        }
        story
    }
}

/// What one delegation's deltas left for its report.
#[derive(Debug, Default)]
pub(super) struct Followed {
    /// Distinct evidence the runtime journaled, in the order it was heard.
    pub(super) evidence: Vec<EvidenceRef>,
    /// Every critical line, in order.
    pub(super) critical: Vec<String>,
    /// Journal events lost to retention gaps.
    pub(super) missed: u64,
}

/// The tasks and agents whose journal records concern one delegation.
///
/// WHY agents too: a commit names the agent that made it, not its task, so
/// the agents seen running the delegation's tasks carry its evidence.
#[derive(Debug)]
struct Relevance {
    tasks: HashSet<TaskId>,
    agents: HashSet<AgentId>,
}

impl Relevance {
    fn new(task_id: TaskId) -> Self {
        Self {
            tasks: HashSet::from([task_id]),
            agents: HashSet::new(),
        }
    }

    /// Whether `record` concerns the delegation, learning the agents that run
    /// its tasks.
    fn concerns(&mut self, record: &EventRecord) -> bool {
        let agent = record
            .agent_id
            .or_else(|| record.event.agent_id())
            .or(match record.event {
                Event::CommitAccepted { agent, .. } => Some(agent),
                _ => None,
            });
        match record.event.task_id() {
            Some(task) if self.tasks.contains(&task) => {
                self.agents.extend(agent);
                true
            }
            Some(_) => false,
            None => agent.is_some_and(|agent| self.agents.contains(&agent)),
        }
    }
}

/// Turns one delegation's journal records into state deltas for its turn
/// (ADR-0013, AO5).
///
/// WHY: the turn is the delegation's root. Routine progress is sampled at
/// [`PROGRESS_MIN_INTERVAL`] and says how many lines it folded; a critical
/// delta — a failure, rejection, rollback, conflict, or denial — goes out at
/// once, so a failed attempt that is retried is still heard. A step — an
/// agent's lifecycle change, a check or commit kept as evidence, the task's
/// completion — also goes out at once, since folding them left a client
/// only the first step of a delegation (I-082 F10). A retention gap
/// reopens the stream at the oldest retained event and says what was missed.
struct DeltaFollower {
    task_id: TaskId,
    stream: Option<EventStream>,
    /// The cursor the stream delivers next; every cursor arrives in order.
    next: u64,
    log: DeltaLog,
    relevance: Relevance,
    /// Minimum gap between two routine lines: [`PROGRESS_MIN_INTERVAL`].
    interval: Duration,
    last_progress: Option<Instant>,
    folded: usize,
    critical: Vec<String>,
    resyncs: usize,
}

impl DeltaFollower {
    async fn open(
        events: &EventService,
        task_id: TaskId,
        start_cursor: u64,
        progress: &ProgressSink,
    ) -> Self {
        let mut follower = Self {
            task_id,
            stream: None,
            next: start_cursor,
            log: DeltaLog::new(start_cursor),
            relevance: Relevance::new(task_id),
            interval: PROGRESS_MIN_INTERVAL,
            last_progress: None,
            folded: 0,
            critical: Vec::new(),
            resyncs: 0,
        };
        match events
            .subscribe(EventStreamFilter::All, Some(start_cursor))
            .await
        {
            Ok(stream) => follower.stream = Some(stream),
            Err(EventServiceError::Gap(gap)) => follower.resync(gap, events, progress).await,
            Err(error) => warn!(task = %task_id, "delegation progress unavailable: {error}"),
        }
        follower
    }

    fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    async fn recv(&mut self) -> Result<Option<CursorEvent>, EventServiceError> {
        self.stream
            .as_mut()
            .expect("the follower's arm is guarded by is_open")
            .recv()
            .await
    }

    /// Follow the sub-tasks a snapshot shows.
    fn learn(&mut self, reading: &TaskReading) {
        self.relevance
            .tasks
            .extend(reading.children.iter().map(|child| child.id));
        self.relevance.agents.extend(reading.agents.iter().copied());
    }

    async fn on_frame(
        &mut self,
        frame: Result<Option<CursorEvent>, EventServiceError>,
        events: &EventService,
        progress: &ProgressSink,
    ) {
        match frame {
            Ok(Some(event)) => self.take(event, progress).await,
            Ok(None) => self.stream = None,
            Err(EventServiceError::Gap(gap)) => self.resync(gap, events, progress).await,
            Err(error) => {
                warn!(task = %self.task_id, "delegation progress stopped: {error}");
                self.stream = None;
            }
        }
    }

    async fn take(&mut self, event: CursorEvent, progress: &ProgressSink) {
        self.next = event.cursor.saturating_add(1);
        if !self.relevance.concerns(&event.record) {
            return;
        }
        let Some(delta) = self.log.admit(event.cursor, &event.record.event) else {
            return;
        };
        debug!(
            task = %self.task_id,
            seq = delta.seq,
            version = delta.version,
            base = delta.base,
            kind = ?delta.kind,
            "delegation state delta"
        );
        let Some(line) = progress_line(&event.record) else {
            return;
        };
        if delta.kind == DeltaKind::Critical {
            self.critical.push(line.clone());
            progress
                .publish_now(self.task_id, format!("critical: {line}"))
                .await;
            return;
        }
        let due = is_step(&event.record.event, delta.kind)
            || self
                .last_progress
                .is_none_or(|sent| sent.elapsed() >= self.interval);
        if !due {
            self.folded += 1;
            return;
        }
        let text = match std::mem::take(&mut self.folded) {
            0 => line,
            folded => format!("{line} (+{folded} folded)"),
        };
        progress.publish(self.task_id, text).await;
        self.last_progress = Some(Instant::now());
    }

    /// Reopen the stream at the oldest retained event after a retention gap.
    async fn resync(&mut self, gap: EventGap, events: &EventService, progress: &ProgressSink) {
        self.stream = None;
        if gap.reason != EventGapReason::HistoryUnavailable
            || !gap.resync_required
            || self.resyncs >= MAX_RESYNCS
        {
            warn!(task = %self.task_id, ?gap, "delegation progress stopped at a journal gap");
            return;
        }
        self.resyncs += 1;
        let resume = gap.oldest_available_cursor.max(self.next);
        match events.subscribe(EventStreamFilter::All, Some(resume)).await {
            Ok(stream) => {
                let missed = self.log.resynced(self.next, resume);
                self.stream = Some(stream);
                self.next = resume;
                progress
                    .publish(
                        self.task_id,
                        format!(
                            "progress resynced: {missed} earlier events were no longer retained"
                        ),
                    )
                    .await;
            }
            Err(error) => {
                warn!(task = %self.task_id, "delegation progress could not resync: {error}");
            }
        }
    }

    /// Read on, briefly, up to the journal's current end.
    async fn drain(&mut self, events: &EventService, progress: &ProgressSink) {
        let end = events.next_cursor().await;
        let deadline = Instant::now() + DRAIN_LIMIT;
        while self.is_open() && self.next < end {
            match tokio::time::timeout_at(deadline, self.recv()).await {
                Ok(frame) => self.on_frame(frame, events, progress).await,
                Err(_) => break,
            }
        }
    }

    fn finish(self) -> Followed {
        Followed {
            evidence: self.log.evidence().to_vec(),
            critical: self.critical,
            missed: self.log.missed(),
        }
    }
}

/// One display line for a delegated task's event, or `None` when the event is
/// noise ([`koteli_core::state_delta::classify`]).
///
/// WHY: per-token and telemetry events would flood the turn at dozens per
/// second. What remains — thinking steps, tool calls, outputs, commits,
/// build and test results, terminal states — is what a watcher wants to see.
/// Whether a delta is a step of the delegation a client must see, never
/// folded: an agent's lifecycle change, evidence, or the task's completion.
fn is_step(event: &Event, kind: DeltaKind) -> bool {
    kind == DeltaKind::Evidence
        || matches!(
            event,
            Event::AgentLifecycleChanged { .. } | Event::TaskCompleted(..)
        )
}

fn progress_line(record: &EventRecord) -> Option<String> {
    koteli_core::state_delta::classify(&record.event)?;
    let line = truncate_chars(&record.event.format_readable(), PROGRESS_LINE_CHARS);
    (!line.is_empty()).then_some(line)
}

/// Whether delegating `target` reaches `path`: the path itself, or anything
/// under it.
///
/// WHY: judged component by component rather than by the target's form. A
/// bare name can mean a directory that exists only in this turn's overlay,
/// which the disk check that adds its `/` cannot see; the task could then
/// create a file of that name and block the turn's commit of the files under
/// it.
fn reaches(target: &str, path: &Path) -> bool {
    target == "." || path.starts_with(Path::new(target))
}

/// A repository-relative `target` as the turn names it; a target outside the
/// turn root is shown as the repository names it.
fn in_turn<'a>(prefix: &str, target: &'a str) -> &'a str {
    to_inner(prefix, target).unwrap_or(target)
}

/// What the turn's model hears when the delegation guard refuses its call:
/// the files and what joins them, as the turn names them, and what to do
/// instead (I-087 S3).
fn undivided_report(refusal: &DelegationRefusal, prefix: &str) -> String {
    let named = |file: &str| format!("`{}`", in_turn(prefix, file));
    let what = match refusal {
        DelegationRefusal::OneFile(file) => {
            format!("its only target, {}, is one file", named(file))
        }
        DelegationRefusal::OneGroup { files, joins } => {
            let files: Vec<String> = files.iter().map(|file| named(file)).collect();
            let joins: Vec<String> = joins
                .iter()
                .map(|join| {
                    TargetJoin {
                        from: in_turn(prefix, &join.from).to_owned(),
                        to: in_turn(prefix, &join.to).to_owned(),
                        kind: join.kind,
                    }
                    .to_string()
                })
                .collect();
            format!(
                "its targets {} must change together ({})",
                files.join(", "),
                joins.join("; ")
            )
        }
    };
    format!(
        "the coding task was refused: {what}, so one agent would make the whole change from \
         your description alone. Make it yourself in this turn with the file tools; delegate \
         only a change whose files form two or more groups that do not use each other."
    )
}

/// Repository-relative `targets` as the turn names them, `, `-joined.
fn all_in_turn(prefix: &str, targets: &[String]) -> String {
    targets
        .iter()
        .map(|target| in_turn(prefix, target))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `run_coding_task` bound to one turn.
struct RunCodingTask {
    pipeline: CodingTaskPipeline,
    root: PathBuf,
    /// The turn root inside the task repository, `/`-joined; empty when the
    /// turn is rooted at the repository root.
    prefix: String,
    profile: Option<String>,
    /// The turn's model, which the tasks it delegates run on.
    model: Option<String>,
    /// The turn's picked profile, whose model those tasks run on.
    model_profile: Option<String>,
    local_model: bool,
    overlay: Arc<WorkspaceRepository>,
    delegated: DelegatedWork,
    /// Where progress lines stream while the delegation waits.
    progress: ProgressSink,
    /// The conversation whose turn delegates.
    session: String,
    /// Delegations this turn has started.
    started: AtomicUsize,
    /// Whether a delegation of one file or one coupled group is refused
    /// (I-087 S3).
    guarded: bool,
}

#[async_trait]
impl Tool for RunCodingTask {
    /// WHY shared: each call submits an independent task; tasks whose
    /// targets overlap wait for each other at dispatch.
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        coding_task::definition()
    }

    async fn call(&self, args: Value) -> ToolResult {
        self.delegate(&args, &self.progress).await
    }

    /// WHY: the call's id marks its progress lines, so a client shows each
    /// of several concurrent delegations under its own call.
    async fn invoke(&self, call: &ToolCall) -> ToolResult {
        self.delegate(&call.args, &self.progress.for_call(&call.id))
            .await
    }
}

impl RunCodingTask {
    async fn delegate(&self, args: &Value, progress: &ProgressSink) -> ToolResult {
        match self.delegate_with(args, progress).await {
            Ok(report) => ToolResult::Text(report),
            Err(report) => ToolResult::Error(report),
        }
    }

    async fn delegate_with(&self, args: &Value, progress: &ProgressSink) -> Result<String, String> {
        let mut args = CodingTaskArgs::parse(args)?;
        let targets = self
            .with_entry_file(
                self.with_directory_form(args.targets.clone(), &args.description)
                    .await,
                &args.description,
            )
            .await;
        let targets = without_covered(targets);
        self.refuse_undivided(&targets).await?;
        if self.all_new(&targets).await {
            args.acceptance_criteria =
                tests_as_prose(std::mem::take(&mut args.acceptance_criteria));
        }
        self.refuse_staged(&targets)?;
        let mut task = self.task_for(&args, &targets)?;
        self.refuse_spent_domain(&task).await?;
        let brief = task.brief.clone();
        self.reserve()?;
        let started_at = Instant::now();
        let mut cooldowns = self.pipeline.provider_cooldowns.iter();
        // The attempts a provider outage failed, oldest first; the last one
        // is what the current attempt resumes.
        let mut outages: Vec<TaskId> = Vec::new();
        loop {
            let retry_base = task.clone();
            let (task_id, settled, story) = self
                .attempt(task, outages.last().copied(), progress)
                .await?;
            let failed = matches!(&settled, Settled::Finished(reading) if reading.state == TaskState::Failed);
            // WHY a split task too: its sub-tasks staged their changes, so
            // nothing of it landed and the resumed coordinator re-plans from
            // the project as it was; but not one with a step that failed its
            // checks or committed on its own (`TaskStory::resumable_outage`).
            if failed
                && story.resumable_outage(settled.children())
                && started_at.elapsed() < self.pipeline.limits.deadline
                && let Some(&delay) = cooldowns.next()
            {
                info!(task = %task_id, wait_ms = delay.as_millis() as u64, "delegated task failed on a provider outage; resuming it");
                progress
                    .publish_now(
                        task_id,
                        format!(
                            "the model provider was unavailable; resuming the task in {}s",
                            delay.as_secs()
                        ),
                    )
                    .await;
                tokio::time::sleep(delay).await;
                outages.push(task_id);
                task = clone_for_retry(retry_base);
                continue;
            }
            let report = render(
                &settled,
                task_id,
                &targets,
                &brief,
                &self.prefix,
                &story,
                self.pipeline.limits.deadline,
            );
            return match outages.is_empty() {
                true => report,
                false => {
                    let line = outages_line(&outages, task_id);
                    report
                        .map(|text| with_second_line(text, &line))
                        .map_err(|text| with_second_line(text, &line))
                }
            };
        }
    }

    /// Submit `task`, resuming `resumes`'s checkpoint when given, and follow
    /// it until it settles.
    async fn attempt(
        &self,
        task: Task,
        resumes: Option<TaskId>,
        progress: &ProgressSink,
    ) -> Result<(TaskId, Settled, TaskStory), String> {
        let extra =
            Duration::from_secs(task.budget.max_duration_secs).saturating_sub(TASK_MAX_DURATION);
        // WHY before submission: a sub-task can reach the gate before this
        // call sees the task start. Dropped when the delegation returns.
        let _approver = self
            .pipeline
            .approvals
            .register(task.id, &self.session, progress.clone());
        // Captured before submission, so the progress subscription below sees
        // every event the task will publish — including its dispatch.
        let start_cursor = self.pipeline.events.next_cursor().await;
        let retry_id = task.id;
        let plan = match resumes {
            Some(original) => {
                self.pipeline
                    .resumes
                    .prepare(original, retry_id, false)
                    .await
            }
            None => ResumePlan::None,
        };
        let targets: Vec<String> = task
            .writable_paths()
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        let task_id = match self.pipeline.runtime.submit_task(task).await {
            Ok(task_id) => task_id,
            Err(error) => {
                return Err(match resumes {
                    None => {
                        self.started.fetch_sub(1, Ordering::AcqRel);
                        format!("the coding task was not started: {error}")
                    }
                    Some(original) => {
                        self.pipeline.resumes.abandoned(retry_id);
                        format!(
                            "Coding task {original} failed because the model provider was \
                             unavailable, and its resumption was not started: {error}"
                        )
                    }
                });
            }
        };
        match resumes {
            None => info!(task = %task_id, ?targets, "chat turn delegated a coding task"),
            Some(original) => {
                self.pipeline.resumes.submitted(original).await;
                info!(task = %task_id, resumes = %original, plan = ?plan, "delegation resumed a coding task");
                if let Some(note) = plan.note() {
                    progress.publish_now(task_id, note).await;
                }
            }
        }

        let guard = CancelOnDrop {
            runtime: self.pipeline.runtime.clone(),
            task_id,
            armed: true,
        };
        let (settled, followed) = self
            .pipeline
            .settle(task_id, start_cursor, progress, extra)
            .await;
        if matches!(settled, Settled::Lost { .. }) {
            // WHY: a call that lost sight of its task abandons it, which is
            // what the guard is for; every other outcome saw the task end or
            // cancelled it already.
            drop(guard);
        } else {
            guard.disarm();
        }
        if settled.may_have_committed() {
            self.delegated.record();
        }
        info!(task = %task_id, outcome = settled.label(), "delegated coding task settled");

        let mut story = self.pipeline.story(task_id, settled.children()).await;
        story.follow(followed);
        // WHY take the children's review tokens too: the delegation is their
        // only reader, and the log is bounded, not pruned. Plans stay: task
        // status shows them later, and their log's bound evicts them.
        let mut review_tokens = self.pipeline.reviews.take(task_id);
        for child in settled.children() {
            review_tokens = review_tokens.saturating_add(self.pipeline.reviews.take(child.id));
        }
        story.plan(self.pipeline.plans.get(task_id));
        story.reviewed(review_tokens);
        Ok((task_id, settled, story))
    }

    /// Whether none of `targets` exists yet: the delegation makes new code.
    async fn all_new(&self, targets: &[String]) -> bool {
        for target in targets {
            let path = self.root.join(target.trim_end_matches('/'));
            if target == "." || tokio::fs::metadata(path).await.is_ok() {
                return false;
            }
        }
        !targets.is_empty()
    }

    /// Give a directory named without `/` its directory form, so the task
    /// grants what the model meant rather than a file of that name: an
    /// existing directory, or a target that does not exist, has no file
    /// extension, and whose `description` names paths under it.
    ///
    /// WHY the new one (I-083 R4): a model delegated a new project as
    /// `jump` while its description named `jump/Cargo.toml`, and every write
    /// under it was refused until the attempt's budget ran out. A script
    /// named `jump` stays a file: its description names nothing under it.
    async fn with_directory_form(&self, targets: Vec<String>, description: &str) -> Vec<String> {
        let mut resolved = Vec::with_capacity(targets.len());
        for target in targets {
            let metadata = tokio::fs::metadata(self.root.join(&target)).await;
            let new_directory = metadata.is_err()
                && !target.rsplit('/').next().unwrap_or(&target).contains('.')
                && description.contains(&format!("{target}/"));
            let names_directory = target != "."
                && !target.ends_with('/')
                && (metadata.is_ok_and(|metadata| metadata.is_dir()) || new_directory);
            resolved.push(if names_directory {
                format!("{target}/")
            } else {
                target
            });
        }
        resolved
    }

    /// `targets` with the crate's entry file added for each `Cargo.toml`
    /// whose crate has none on disk and none among the targets:
    /// `src/lib.rs` when `description` names it, else `src/main.rs`.
    ///
    /// WHY (I-083 F34, the user's choice of 2026-12-03): live, a task whose
    /// only target was a new `Cargo.toml` failed every check ("can't find
    /// bin") because its worker could not write the source the manifest
    /// needs; one worker now writes a crate that can build.
    async fn with_entry_file(&self, mut targets: Vec<String>, description: &str) -> Vec<String> {
        let manifests: Vec<String> = targets
            .iter()
            .filter(|target| *target == "Cargo.toml" || target.ends_with("/Cargo.toml"))
            .cloned()
            .collect();
        for manifest in manifests {
            let crate_dir = manifest.strip_suffix("Cargo.toml").unwrap_or_default();
            let entries = [
                format!("{crate_dir}src/main.rs"),
                format!("{crate_dir}src/lib.rs"),
            ];
            let mut has_entry = false;
            for entry in &entries {
                has_entry |= tokio::fs::metadata(self.root.join(entry)).await.is_ok()
                    || targets
                        .iter()
                        .any(|target| target_includes_path(target, Path::new(entry)));
            }
            if has_entry {
                continue;
            }
            let [main, lib] = entries;
            targets.push(if description.contains(&lib) {
                lib
            } else {
                main
            });
        }
        targets
    }

    /// Refuse `targets` (as the turn names them, with the entry file a
    /// manifest gets) that are one file or one coupled group (I-087 S3).
    ///
    /// WHY: such a change runs on one worker that sees only the
    /// description, while this turn, which writes (delegating takes the
    /// `write` grant), can make it with the conversation in hand. WHY the
    /// plan's coupling: what the guard accepts as separate groups is what
    /// the plan splits.
    async fn refuse_undivided(&self, targets: &[String]) -> Result<(), String> {
        if !self.guarded {
            return Ok(());
        }
        let outer: Vec<String> = targets
            .iter()
            .map(|target| to_outer(&self.prefix, target))
            .collect();
        let coupling = match &self.pipeline.coupling {
            Some(source) if outer.len() > 1 => source.coupling(&outer).await,
            _ => Coupling::unknown(),
        };
        let Some(refusal) = task_policy::delegation_refusal(&outer, &coupling) else {
            return Ok(());
        };
        info!(targets = ?outer, ?refusal, "a delegation was refused: its change is one agent's");
        Err(undivided_report(&refusal, &self.prefix))
    }

    /// Refuse targets covering a path this turn has already staged.
    ///
    /// WHY: a staged path reads back from the turn's overlay while the task
    /// works from, and commits to, the files on disk. The turn's own commit
    /// would then conflict on that path and roll the whole turn back.
    fn refuse_staged(&self, targets: &[String]) -> Result<(), String> {
        let staged = self
            .overlay
            .staged_paths()
            .map_err(|error| format!("could not read this turn's changes: {error}"))?;
        for target in targets {
            if let Some(path) = staged.iter().find(|path| reaches(target, path)) {
                return Err(format!(
                    "`{target}` covers {}, which this turn already changed. A coding task \
                     starts from the committed files, so its commit would collide with this \
                     turn's; finish that file with the file tools, or delegate before editing it.",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// Refuse a high-risk task that names no acceptance criteria.
    ///
    /// WHY: adaptive orchestration detects missing requirements instead of
    /// guessing them (ADR-0013). Where a mistake touches security or
    /// persisted data, the model must say what "done" means before a worker
    /// is spent on it; elsewhere the description alone is enough.
    fn refuse_unspecified_high_risk(&self, task: &Task) -> Result<(), String> {
        let risk = &task.brief.risk;
        if risk.level < RiskLevel::High || !task.brief.acceptance_criteria.is_empty() {
            return Ok(());
        }
        Err(format!(
            "this is a high-risk task ({}), so it needs `acceptance_criteria`: list the \
             checkable statements that must hold when the change is done, then call \
             {} again.",
            risk_factors(risk, &self.prefix),
            coding_task::CODING_TASK_TOOL
        ))
    }

    /// Refuse `task` when its domain spent its limit (I-073 S2).
    ///
    /// WHY before submission: a spent domain frees only as its spend ages out,
    /// so a queued task would hold the delegating turn for hours; refused,
    /// the chat can tell the human at once. A log that cannot be read
    /// refuses nothing: the limit is a guard, not a gate on reading it.
    async fn refuse_spent_domain(&self, task: &Task) -> Result<(), String> {
        let Some(gate) = &self.pipeline.spend else {
            return Ok(());
        };
        let Some(domain) = gate.named.domain_of(task) else {
            return Ok(());
        };
        let records = match gate.log.read().await {
            Ok(logged) => logged.records,
            Err(error) => {
                warn!(%error, %domain, "the usage log could not be read; the domain's spend limit is not checked");
                return Ok(());
            }
        };
        let running = self
            .pipeline
            .runtime
            .running_spend(&domain, &gate.named)
            .await;
        let spent = koteli_core::domain_spend::spent(
            &domain,
            &records,
            &running,
            &gate.limits,
            &gate.prices,
            chrono::Utc::now(),
        );
        match koteli_core::domain_spend::refusal(&domain, &spent, &gate.limits) {
            Some(reason) => {
                info!(%domain, tokens = spent.tokens, micro_usd = spent.micro_usd, "a delegation was refused: its domain spent its limit");
                Err(format!(
                    "the coding task was refused: {reason}. Tell the human; another domain's \
                     work can still be delegated."
                ))
            }
            None => Ok(()),
        }
    }

    fn task_for(&self, args: &CodingTaskArgs, targets: &[String]) -> Result<Task, String> {
        let params = TaskRequest {
            profile: self.profile.clone(),
            model: self.model.clone(),
            model_profile: self.model_profile.clone(),
            acceptance_criteria: args.acceptance_criteria.clone(),
            constraints: args.constraints.clone(),
            ..TaskRequest::new(
                args.description.as_str(),
                targets.iter().map(|target| to_outer(&self.prefix, target)),
                args.kind.as_str(),
            )
        };
        let mut task =
            build_task(params).map_err(|error| format!("the coding task was refused: {error}"))?;
        self.refuse_unspecified_high_risk(&task)?;
        // WHY a target of the task: every scope a step is held to comes from
        // the task, so the Tester's file must be one of its targets; the
        // policy then runs it as the last step (I-052 S2).
        if self.pipeline.tester
            && let Some(test_file) = tester_target(&self.pipeline.repository_root, &task)
        {
            info!(task = %task.id, test_file, "the task gets a Tester step");
            task.context_refs.push(koteli_shared::task::ContextRef {
                kind: koteli_shared::task::ContextKind::File,
                id: test_file,
                scope: koteli_shared::task::Scope::ReadWrite,
            });
        }
        let (max_tokens, max_duration) = if self.local_model {
            (LOCAL_TASK_MAX_TOKENS, LOCAL_TASK_MAX_DURATION)
        } else {
            (TASK_MAX_TOKENS, TASK_MAX_DURATION)
        };
        Ok(Task {
            budget: TaskBudget {
                max_tokens,
                max_duration_secs: max_duration.as_secs(),
                ..task.budget
            },
            session: Some(self.session.clone()),
            ..task
        })
    }

    fn reserve(&self) -> Result<(), String> {
        self.started
            .try_update(Ordering::AcqRel, Ordering::Acquire, |started| {
                (started < MAX_TASKS_PER_TURN).then_some(started + 1)
            })
            .map(|_| ())
            .map_err(|_| {
                format!(
                    "this turn already started {MAX_TASKS_PER_TURN} coding tasks; continue in a new turn"
                )
            })
    }
}

/// Cancels a delegated task the call stopped watching: the call was dropped
/// mid-wait, or lost sight of the task.
///
/// WHY: interrupting a chat turn aborts its task, which drops the call
/// mid-wait. Without this the task would run on unobserved and commit into a
/// workspace whose turn the user just stopped.
struct CancelOnDrop {
    runtime: Arc<dyn CodingTaskRuntime>,
    task_id: TaskId,
    armed: bool,
}

impl CancelOnDrop {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // WHY: `drop` cannot await, so the cancellation runs as its own task.
        // Outside a runtime the daemon is tearing down, and the task with it.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            warn!(task = %self.task_id, "no runtime left to cancel an abandoned coding task");
            return;
        };
        let runtime = self.runtime.clone();
        let task_id = self.task_id;
        handle.spawn(async move {
            match runtime.cancel_task(task_id).await {
                Ok(())
                | Err(RuntimeError::TaskAlreadyTerminal { .. } | RuntimeError::TaskNotFound(_)) => {
                }
                Err(error) => {
                    warn!(task = %task_id, "failed to cancel an abandoned coding task: {error}");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod benchmark;
