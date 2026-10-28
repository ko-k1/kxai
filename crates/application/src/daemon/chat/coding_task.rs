//! `run_coding_task`: a daemon chat turn hands a scoped code change to the
//! task pipeline and waits for its outcome.
//!
//! WHY: the turn runs in the process that owns the task runtime, so
//! delegation is an in-process submission, not a client round trip. The
//! outcome is read from the runtime snapshot — the way `CoordinatorAgent`
//! reads its children's — and the lossy event journal only enriches the
//! report handed back to the model.

mod report;

use koteli_shared::context::truncate_chars;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::chat::ChatEvent;
use koteli_core::repository::WorkspaceRepository;
use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{RiskLevel, Task, TaskBudget, TaskState, ToolPermissions};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{info, warn};

use crate::chat_tools::coding_task::{self, CodingTaskArgs, without_covered};
use crate::chat_tools::paths::{root_prefix, to_inner, to_outer};
use crate::daemon::{EventService, EventStreamFilter, TaskRequest, build_task};
use report::{Settled, TaskStory, render, risk_factors};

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
pub(super) struct ProgressSink(Arc<tokio::sync::Mutex<Option<mpsc::Sender<ChatEvent>>>>);

impl ProgressSink {
    /// Remember the turn's event channel. Called once by `run_turn`.
    pub(super) async fn set(&self, sender: mpsc::Sender<ChatEvent>) {
        *self.0.lock().await = Some(sender);
    }

    /// Offer one progress line to the turn. Never blocks: a full or closed
    /// channel drops the line, and a turn that never set a sink skips it.
    async fn publish(&self, task_id: TaskId, text: String) {
        let guard = self.0.lock().await;
        if let Some(sender) = guard.as_ref() {
            let _ = sender.try_send(ChatEvent::ToolProgress { task_id, text });
        }
    }

    /// Forget the turn's event channel.
    ///
    /// WHY: the channel stays open while any sender lives, and the forward
    /// loop ends only at end-of-stream. Called when the turn future finishes —
    /// no delegation is in flight then, the tool loop is sequential — so a
    /// retained clone can never wedge the join with the forwarder.
    pub(super) async fn clear(&self) {
        *self.0.lock().await = None;
    }

    /// Whether a sender is currently published.
    #[cfg(test)]
    pub(super) fn is_set(&self) -> bool {
        self.0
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
}

/// One sub-task a coordinator split a delegated task into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildReading {
    pub(super) id: TaskId,
    /// Repository-relative targets, `/`-separated: one plan step's group.
    pub(super) targets: Vec<String>,
    pub(super) state: TaskState,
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
}

#[async_trait]
impl CodingTaskRuntime for RuntimeHandle {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
        RuntimeHandle::submit_task(self, task).await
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
            })
            .map(|task| ChildReading {
                id: task.id,
                targets: task
                    .writable_paths()
                    .iter()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .collect(),
                state: task.state,
            })
            .collect();
        children.sort_by(|left, right| left.targets.cmp(&right.targets));
        Ok(TaskReading {
            state,
            agents,
            children,
        })
    }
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

/// The task pipeline daemon chat turns delegate coding work to.
#[derive(Clone)]
pub struct CodingTaskPipeline {
    runtime: Arc<dyn CodingTaskRuntime>,
    events: EventService,
    /// The directory task targets are relative to: the task repository root.
    repository_root: PathBuf,
    limits: WaitLimits,
}

/// The turn a delegation tool is built for.
pub(super) struct DelegatingTurn {
    /// The confined turn root.
    pub(super) root: PathBuf,
    pub(super) permissions: ToolPermissions,
    /// The turn's profile; its tasks run on the same model.
    pub(super) profile: Option<String>,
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
    /// Delegate through `runtime`, whose task repository is rooted at
    /// `repository_root`.
    pub fn new(runtime: RuntimeHandle, events: EventService, repository_root: PathBuf) -> Self {
        Self::with_runtime(Arc::new(runtime), events, repository_root)
    }

    fn with_runtime(
        runtime: Arc<dyn CodingTaskRuntime>,
        events: EventService,
        repository_root: PathBuf,
    ) -> Self {
        Self {
            runtime,
            events,
            repository_root,
            limits: WaitLimits::default(),
        }
    }

    /// The delegation tool for one turn, or `None` when it may not delegate.
    ///
    /// Presence is authorization: a turn is offered the tool only when its
    /// grant allows delegation (write and execute, see
    /// [`coding_task::delegation_granted`]) and it is rooted inside the task
    /// repository, where a task can name its files.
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
            overlay: turn.overlay,
            delegated: turn.delegated,
            progress: turn.progress,
            session: turn.session,
            started: AtomicUsize::new(0),
        }))
    }

    /// Wait for `task_id` to end, cancelling it if the deadline passes first.
    ///
    /// Progress lines from the task's own events stream into the turn while it
    /// waits; a lost or lagged journal only silences progress, never the
    /// outcome, which still comes from the runtime snapshot.
    async fn settle(&self, task_id: TaskId, start_cursor: u64, progress: &ProgressSink) -> Settled {
        let mut owners = HashSet::new();
        let mut relevant = HashSet::from([task_id]);
        let mut stream = self
            .events
            .subscribe(EventStreamFilter::All, Some(start_cursor))
            .await
            .map_err(|error| {
                warn!(task = %task_id, "delegation progress unavailable: {error}");
            })
            .ok();
        let mut last_progress: Option<Instant> = None;
        let mut last = None;
        let deadline = Instant::now() + self.limits.deadline;
        let mut poll = tokio::time::interval(self.limits.poll);
        poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = poll.tick() => {}
                () = tokio::time::sleep_until(deadline) => break,
                frame = async {
                    stream.as_mut().expect("progress arm is guarded").recv().await
                }, if stream.is_some() => {
                    match frame {
                        Ok(Some(frame)) => {
                            if let Some(line) = progress_line(&frame.record, &relevant) {
                                let due = last_progress.is_none_or(|sent| {
                                    sent.elapsed() >= PROGRESS_MIN_INTERVAL
                                });
                                if due {
                                    progress.publish(task_id, line).await;
                                    last_progress = Some(Instant::now());
                                }
                            }
                        }
                        Ok(None) => stream = None,
                        Err(error) => {
                            warn!(task = %task_id, "delegation progress stopped: {error}");
                            stream = None;
                        }
                    }
                    continue;
                }
            }
            match self.runtime.read_task(task_id, &owners).await {
                Ok(reading) => {
                    owners.extend(reading.agents.iter().copied());
                    relevant.extend(reading.children.iter().map(|child| child.id));
                    if reading.state.is_terminal() {
                        let reading = self
                            .final_reading(task_id, owners)
                            .await
                            .filter(|reread| reread.state.is_terminal())
                            .unwrap_or(reading);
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

/// One display line for a delegated task's event, or `None` when the event is
/// too noisy, too internal, or about another task.
///
/// WHY: per-token and telemetry events would flood the turn at dozens per
/// second, and unrelated tasks share the same `All` subscription. What remains
/// — thinking steps, tool calls, outputs, build and test results, terminal
/// states — is what a watcher wants to see.
fn progress_line(record: &EventRecord, relevant: &HashSet<TaskId>) -> Option<String> {
    if record
        .event
        .task_id()
        .is_none_or(|id| !relevant.contains(&id))
    {
        return None;
    }
    match &record.event {
        Event::AIThinkToken { .. } | Event::LLMCallCompleted { .. } | Event::Tick => None,
        Event::TaskCreated(_) | Event::TaskStarted(_) => None,
        _ => {
            let line = truncate_chars(&record.event.format_readable(), PROGRESS_LINE_CHARS);
            (!line.is_empty()).then_some(line)
        }
    }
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
    overlay: Arc<WorkspaceRepository>,
    delegated: DelegatedWork,
    /// Where progress lines stream while the delegation waits.
    progress: ProgressSink,
    /// The conversation whose turn delegates.
    session: String,
    /// Delegations this turn has started.
    started: AtomicUsize,
}

#[async_trait]
impl Tool for RunCodingTask {
    fn def(&self) -> ToolDef {
        coding_task::definition()
    }

    async fn call(&self, args: Value) -> ToolResult {
        match self.delegate(&args).await {
            Ok(report) => ToolResult::Text(report),
            Err(report) => ToolResult::Error(report),
        }
    }
}

impl RunCodingTask {
    async fn delegate(&self, args: &Value) -> Result<String, String> {
        let args = CodingTaskArgs::parse(args)?;
        let targets = without_covered(self.with_directory_form(args.targets.clone()).await);
        self.refuse_staged(&targets)?;
        let task = self.task_for(&args, &targets)?;
        let risk = task.brief.risk.clone();
        self.reserve()?;
        // Captured before submission, so the progress subscription below sees
        // every event the task will publish — including its dispatch.
        let start_cursor = self.pipeline.events.next_cursor().await;
        let task_id = match self.pipeline.runtime.submit_task(task).await {
            Ok(task_id) => task_id,
            Err(error) => {
                self.started.fetch_sub(1, Ordering::AcqRel);
                return Err(format!("the coding task was not started: {error}"));
            }
        };
        info!(task = %task_id, ?targets, "chat turn delegated a coding task");

        let guard = CancelOnDrop {
            runtime: self.pipeline.runtime.clone(),
            task_id,
            armed: true,
        };
        let settled = self
            .pipeline
            .settle(task_id, start_cursor, &self.progress)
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

        let story = self.pipeline.story(task_id, settled.children()).await;
        render(
            &settled,
            task_id,
            &targets,
            &risk,
            &self.prefix,
            &story,
            self.pipeline.limits.deadline,
        )
    }

    /// Give an existing directory named without `/` its directory form, so
    /// the task grants what the model meant rather than a file of that name.
    async fn with_directory_form(&self, targets: Vec<String>) -> Vec<String> {
        let mut resolved = Vec::with_capacity(targets.len());
        for target in targets {
            let names_directory = target != "."
                && !target.ends_with('/')
                && tokio::fs::metadata(self.root.join(&target))
                    .await
                    .is_ok_and(|metadata| metadata.is_dir());
            resolved.push(if names_directory {
                format!("{target}/")
            } else {
                target
            });
        }
        resolved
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

    fn task_for(&self, args: &CodingTaskArgs, targets: &[String]) -> Result<Task, String> {
        let params = TaskRequest {
            profile: self.profile.clone(),
            acceptance_criteria: args.acceptance_criteria.clone(),
            constraints: args.constraints.clone(),
            ..TaskRequest::new(
                args.description.as_str(),
                targets.iter().map(|target| to_outer(&self.prefix, target)),
                args.kind.as_str(),
            )
        };
        let task =
            build_task(params).map_err(|error| format!("the coding task was refused: {error}"))?;
        self.refuse_unspecified_high_risk(&task)?;
        Ok(Task {
            budget: TaskBudget {
                max_tokens: TASK_MAX_TOKENS,
                max_duration_secs: TASK_MAX_DURATION.as_secs(),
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
