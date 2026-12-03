use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::chat::ChatFailure;
use koteli_core::chat::{ChatResponse, Conversation};
use koteli_core::event::EventBus;
use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointFile, WorkerCheckpoint};
use koteli_core::repository::WorkspaceRepository;
use koteli_core::tool::{ToolCall, ToolDef, ToolResult};
use koteli_core::tool_loop::{ToolDecision, ToolLoopObserver, tool_result_message};
use koteli_core::usage::UsageTally;
use koteli_shared::event::{AgentMessageRole, Event};
use koteli_shared::id::{AgentId, TaskId};
use tracing::{debug, info, warn};

use super::changes::ChangeTracker;
use super::context::Checkpointing;
use super::steering::Steering;

/// What the worker is told when files it read in its last turn were the
/// versions another task's or a chat turn's commit had already replaced.
///
/// WHY its own notice: the commit's stale-read notice names only files read
/// before the commit; these were read after it, from the pin.
fn pinned_read_notice(paths: &[String]) -> String {
    format!(
        "Another task or a chat turn committed changes to files you read in your last turn: {}. \
         You were shown the version from before that commit, so what you read is \
         out of date. Read them again before you finish; your change is checked \
         against what you last read.",
        paths.join(", ")
    )
}

/// What a worker that stalled with no stronger tier is told, once per
/// attempt (I-083 F33).
fn stall_notice(reason: &str) -> String {
    format!(
        "Your attempt stalled: {reason}. Repeating a step gives the same result. \
         Read what its last result says (a file window ends by naming the offset \
         to read next) and take a different step. This attempt ends at the next stall."
    )
}

/// What the worker is told, once per attempt, when it answers with no file
/// written (I-025): its targets, and that the change itself is its result.
fn no_file_written_notice(targets: &[String]) -> String {
    format!(
        "You have not written any file. This task's result is the change written to its \
         targets ({}), not a description of it: write the change with the file tools now, \
         then finish. If nothing must change, say why in one line.",
        targets.join(", ")
    )
}

pub struct WorkerLoopObserver {
    agent_id: AgentId,
    task_id: TaskId,
    bus: EventBus,
    change_tracker: ChangeTracker,
    steering: Steering,
    checkpoints: Option<Checkpointing>,
    /// Turns completed, earlier attempts' included when resumed.
    turns: u32,
    /// Tokens an interrupted attempt spent before this one resumed it.
    earlier_tokens: u64,
    /// The attempt's usage the runtime records, and the model it goes to.
    usage: Option<(UsageTally, String)>,
    /// The overlay whose pinned versions advance before each model turn.
    pinned_reads: Option<Arc<WorkspaceRepository>>,
    /// Sub-task changes staged for this worker's change list (I-012).
    staged_writes: Option<Arc<super::StagedWrites>>,
    /// The targets named by the one push-back an attempt gets when it
    /// answers with no file written; `None` once it was given.
    push_back: Option<Vec<String>>,
    /// The attempt's token budget, until the one warning that most of it
    /// is spent was queued (I-034 S3).
    budget_warning: Option<u64>,
    /// That warning, waiting for the next model turn.
    budget_told: Option<String>,
    /// Whether the attempt stalled (I-075 S2), and why once it has.
    stall: super::stall::StallWatch,
    /// Whether a stall ends the attempt; else it is logged once.
    stall_ends: bool,
    /// Whether the worker was warned of a stall it could not be moved off.
    stall_warned: bool,
    pub(super) stalled: Option<String>,
    background_checks: Option<Arc<crate::check_change::BackgroundChecks>>,
    background_answers: Option<Arc<crate::ask_human::BackgroundAnswers>>,
}

/// The share of an attempt's token budget, in percent, past which the
/// worker is told once to write its change now.
///
/// WHY 80: real runs' attempts that ran out of tokens failed at the limit
/// having spent it all; a fifth left is room for a write and a check
/// (I-034 design, B1, accepted 2026-11-18).
pub const BUDGET_WARNING_PERCENT: u64 = 80;

/// The message telling a worker it spent `spent` of `budget` tokens.
fn budget_warning(spent: u64, budget: u64) -> String {
    format!(
        "You have used {spent} of this attempt's {budget} tokens ({}%). Write your change to the \
         targets with the file tools now, then finish: reading on may spend the rest before \
         anything is written, and the attempt then fails with nothing to show.",
        spent.saturating_mul(100) / budget.max(1)
    )
}

impl WorkerLoopObserver {
    pub fn new(
        agent_id: AgentId,
        task_id: TaskId,
        bus: EventBus,
        change_tracker: ChangeTracker,
        steering: Steering,
    ) -> Self {
        Self {
            agent_id,
            task_id,
            bus,
            change_tracker,
            steering,
            checkpoints: None,
            turns: 0,
            earlier_tokens: 0,
            usage: None,
            pinned_reads: None,
            staged_writes: None,
            push_back: None,
            budget_warning: None,
            budget_told: None,
            stall: super::stall::StallWatch::default(),
            stall_ends: false,
            stall_warned: false,
            stalled: None,
            background_checks: None,
            background_answers: None,
        }
    }

    /// Tell the model once when the attempt has spent
    /// [`BUDGET_WARNING_PERCENT`] of `budget` tokens; no warning for a
    /// budget of zero.
    pub(super) fn with_background_checks(
        mut self,
        checks: Option<Arc<crate::check_change::BackgroundChecks>>,
    ) -> Self {
        self.background_checks = checks;
        self
    }

    pub(super) fn with_background_answers(
        mut self,
        answers: Option<Arc<crate::ask_human::BackgroundAnswers>>,
    ) -> Self {
        self.background_answers = answers;
        self
    }

    /// Watch for a stall, counting edits when the worker may write.
    pub(super) fn with_stall_watch(mut self, writes: bool, ends: bool) -> Self {
        self.stall = super::stall::StallWatch::new(writes);
        self.stall_ends = ends;
        self
    }

    pub(super) fn with_budget_warning(mut self, budget: u64) -> Self {
        self.budget_warning = (budget > 0).then_some(budget);
        self
    }

    /// Push back once when the model answers with no file written, naming
    /// `targets` (I-025).
    pub(super) fn with_push_back(mut self, targets: Vec<String>) -> Self {
        self.push_back = (!targets.is_empty()).then_some(targets);
        self
    }

    /// Take what `writes` received into the change list after each
    /// `spawn_subtask` call.
    pub(super) fn with_staged_writes(mut self, writes: Option<Arc<super::StagedWrites>>) -> Self {
        self.staged_writes = writes;
        self
    }

    /// Advance `overlay`'s pinned versions before each model turn.
    pub(super) fn with_pinned_reads(mut self, overlay: Option<Arc<WorkspaceRepository>>) -> Self {
        self.pinned_reads = overlay;
        self
    }

    /// Add each model call, as a call to `model`, to `usage`.
    pub(super) fn with_usage(mut self, usage: UsageTally, model: String) -> Self {
        self.usage = Some((usage, model));
        self
    }

    /// Save a checkpoint through `checkpoints` after each completed turn,
    /// counting on from `turns` and `earlier_tokens` of a resumed attempt.
    pub(super) fn with_checkpoints(
        mut self,
        checkpoints: Option<Checkpointing>,
        turns: u32,
        earlier_tokens: u64,
    ) -> Self {
        self.checkpoints = checkpoints;
        self.turns = turns;
        self.earlier_tokens = earlier_tokens;
        self
    }

    /// Whether the attempt has written no file yet.
    pub fn has_no_changes(&self) -> bool {
        self.change_tracker.is_empty()
    }

    pub fn into_change_tracker(self) -> ChangeTracker {
        self.change_tracker
    }

    /// Publishes the task prompt the worker starts from, so a client can
    /// show the whole conversation.
    pub async fn publish_task_prompt(&self, prompts: &[String]) {
        for prompt in prompts {
            self.steering
                .publish_message(AgentMessageRole::Task, prompt)
                .await;
        }
    }
}

#[async_trait]
impl ToolLoopObserver for WorkerLoopObserver {
    async fn before_model_turn(&mut self, turn: u32) -> Result<(), ChatFailure> {
        self.steering.before_model_turn().await?;
        // WHY at a turn's start: the last turn's calls and results are all
        // in, and a stalled attempt should not spend another model call.
        self.stall.on_turn(self.change_tracker.revision());
        if let Some(reason) = self.stall.reason().map(str::to_owned) {
            // WHY a warning first with no stronger tier (I-083 F33, the
            // user's choice of 2026-12-03): ending at once would fail a task
            // that may still finish here, while running on let a live worker
            // repeat one read 50 more times to the end of its budget.
            if !self.stall_ends && !self.stall_warned {
                self.stall_warned = true;
                self.stall.clear();
                info!(agent = %self.agent_id, task = %self.task_id, reason, "the attempt stalled; no stronger tier, so the worker is warned");
                self.steering.add_notice(stall_notice(&reason));
            } else {
                warn!(agent = %self.agent_id, task = %self.task_id, reason, "the attempt stalled");
                let failure = ChatFailure::invalid(format!("the attempt stalled: {reason}"));
                self.stalled = Some(reason);
                return Err(failure);
            }
        }
        // WHY after the mailbox: the stale notices it applied name the
        // commits this advance reveals, so the turn sees both together.
        if let Some(overlay) = &self.pinned_reads {
            match overlay.advance() {
                Ok(advanced) if advanced.dropped == 0 && advanced.read.is_empty() => {}
                Ok(advanced) => {
                    info!(agent = %self.agent_id, task = %self.task_id, turn, dropped = advanced.dropped, read = ?advanced.read, "pinned reads advanced");
                    if !advanced.read.is_empty() {
                        self.steering.add_notice(pinned_read_notice(&advanced.read));
                    }
                }
                Err(error) => {
                    warn!(agent = %self.agent_id, task = %self.task_id, "pinned reads did not advance: {error}")
                }
            }
        }
        info!(
            agent = %self.agent_id,
            task = %self.task_id,
            turn,
            "agent think turn"
        );
        Ok(())
    }

    async fn on_model_response(&mut self, response: &ChatResponse) {
        if let Some((tally, model)) = &self.usage {
            let usage = response
                .telemetry
                .as_ref()
                .map(|telemetry| telemetry.usage.clone())
                .unwrap_or_default();
            tally.add_call(model, &usage, response.tool_calls.len());
        }
        if let Some(telemetry) = &response.telemetry {
            let _ = self
                .bus
                .publish(
                    Event::LLMCallCompleted {
                        agent_id: self.agent_id,
                        task_id: self.task_id,
                        telemetry: telemetry.clone(),
                    },
                    Some(self.agent_id),
                    None,
                    None,
                )
                .await;
        }
        if !response.content.trim().is_empty() {
            self.steering
                .publish_message(AgentMessageRole::Assistant, &response.content)
                .await;
        }
        let step = if response.reasoning.is_empty() {
            response.content.clone()
        } else {
            response.reasoning.clone()
        };
        let _ = self
            .bus
            .publish(
                Event::AgentNodeThinking {
                    id: self.agent_id,
                    task_id: self.task_id,
                    step,
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    async fn on_reasoning(&mut self, delta: &str) {
        let _ = self
            .bus
            .publish(
                Event::AIThinkToken {
                    agent_id: self.agent_id,
                    task_id: self.task_id,
                    token: delta.to_string(),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    async fn on_context_pressure(&mut self, estimated_tokens: u64, percent: u8) {
        warn!(
            agent = %self.agent_id,
            task = %self.task_id,
            estimated_tokens,
            percent,
            "worker context is nearing its configured window"
        );
    }

    async fn on_tool_call(&mut self, call: &ToolCall) {
        self.stall.on_call(call);
    }

    async fn on_tool_result(&mut self, call: &ToolCall, result: &ToolResult, elapsed: Duration) {
        self.stall.on_result(matches!(result, ToolResult::Error(_)));
        // WHY with the hashes the sub-task changed: its checks ran on those
        // versions, so this worker's commit conflicts if the files moved on.
        if call.name == "spawn_subtask"
            && let Some(writes) = &self.staged_writes
        {
            let staged = writes.drain();
            if !staged.is_empty() {
                info!(agent = %self.agent_id, task = %self.task_id, files = staged.len(), "sub-task change staged into this worker's change");
                self.change_tracker.restore(&staged);
            }
        }
        let result_text = tool_result_message(result);
        let _ = self
            .bus
            .publish(
                Event::AgentNodeToolCall {
                    id: self.agent_id,
                    task_id: self.task_id,
                    tool: call.name.clone(),
                    args: serde_json::to_string(&call.args).unwrap_or_default(),
                    result: result_text,
                    // WHY none for zero: a refused call never ran.
                    duration_ms: (!elapsed.is_zero())
                        .then(|| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;

        match result {
            ToolResult::Text(_) => {
                info!(agent = %self.agent_id, tool = call.name, "tool succeeded");
                if call.name == "write_file"
                    && let (Some(path), Some(content)) = (
                        call.args.get("path").and_then(|value| value.as_str()),
                        call.args.get("content").and_then(|value| value.as_str()),
                    )
                {
                    self.change_tracker
                        .record_write(PathBuf::from(path), content.as_bytes().to_vec())
                        .await;
                }
                if call.name == "edit_file"
                    && let Some(path) = call.args.get("path").and_then(|value| value.as_str())
                {
                    self.change_tracker
                        .record_current_write(PathBuf::from(path))
                        .await;
                }
            }
            ToolResult::Error(error) => {
                warn!(
                    agent = %self.agent_id,
                    tool = call.name,
                    error = %error,
                    "tool failed"
                );
            }
        }
    }

    /// WHY only while it works on its own: a human steering the worker
    /// decides each call after seeing the previous one's effect.
    fn allows_concurrent_tools(&self) -> bool {
        self.steering.works_alone()
    }

    async fn before_tool_call(&mut self, call: &ToolCall, _def: &ToolDef) -> ToolDecision {
        if matches!(call.name.as_str(), "write_file" | "edit_file")
            && let Some(path) = call.args.get("path").and_then(|value| value.as_str())
        {
            self.change_tracker
                .observe_write_target(PathBuf::from(path))
                .await;
        }
        self.steering.before_tool_call(call).await
    }

    fn shorten_tool_results(&mut self, conversation: &mut Conversation) {
        let replaced = super::superseded::stub_superseded_reads(&mut conversation.messages);
        if replaced > 0 {
            debug!(agent = %self.agent_id, task = %self.task_id, replaced, "superseded read_file results sent as stubs");
        }
        // I-083 S5: written contents and reads a later change made stale.
        let written = super::superseded::stub_written_contents(&mut conversation.messages);
        let stale = super::superseded::stub_reads_changed_later(&mut conversation.messages);
        if written + stale > 0 {
            debug!(agent = %self.agent_id, task = %self.task_id, written, stale, "written contents and stale reads sent as stubs");
        }
    }

    async fn after_tool_results(&mut self, conversation: &Conversation, tokens: u64) {
        self.turns = self.turns.saturating_add(1);
        self.save_checkpoint(conversation, tokens).await;
        // WHY after tool results, sent with the next turn: the loop can only
        // add a message before a model call, and a warning must not split a
        // tool call from its result.
        if let Some(budget) = self.budget_warning
            && tokens.saturating_mul(100) >= budget.saturating_mul(BUDGET_WARNING_PERCENT)
        {
            self.budget_warning = None;
            info!(
                agent = %self.agent_id,
                task = %self.task_id,
                spent = tokens,
                budget,
                "budget warning sent"
            );
            self.budget_told = Some(budget_warning(tokens, budget));
        }
    }

    async fn take_user_messages(&mut self) -> Vec<String> {
        let mut messages = self.steering.take_pending();
        messages.extend(self.budget_told.take());
        if let Some(checks) = &self.background_checks
            && let Some(finished) = checks.take_finished().await
        {
            info!(agent = %self.agent_id, task = %self.task_id, failed = finished.failed, "a background check_change reported");
            messages.push(finished.text);
        }
        if let Some(answers) = &self.background_answers
            && let Some(answer) = answers.take_finished().await
        {
            info!(agent = %self.agent_id, task = %self.task_id, "a question asked without waiting was answered");
            messages.push(answer);
        }
        messages
    }

    async fn continue_after_answer(
        &mut self,
        _response: &ChatResponse,
    ) -> Result<Vec<String>, ChatFailure> {
        let follow_up = self.steering.after_answer().await?;
        if !follow_up.is_empty() {
            return Ok(follow_up);
        }
        // WHY waited for: the worker asked because the answer could change
        // its code, so it gets one more turn with it (I-072 S2).
        if let Some(answers) = &self.background_answers
            && let Some(answer) = answers.wait().await
        {
            info!(agent = %self.agent_id, task = %self.task_id, "the worker answered while its question was pending");
            return Ok(vec![answer]);
        }
        // WHY waited for: an answer given while its own check still builds
        // must not end the attempt on a compile error the check would show.
        if let Some(checks) = &self.background_checks
            && let Some(finished) = checks.wait().await
        {
            info!(agent = %self.agent_id, task = %self.task_id, failed = finished.failed, "the worker answered while its background check ran");
            if finished.failed {
                return Ok(vec![finished.text]);
            }
        }
        // WHY in the attempt, before the workflow refuses the empty change:
        // a model that described its change has the context it read and
        // needs one more turn, not a whole new attempt.
        if self.change_tracker.is_empty()
            && let Some(targets) = self.push_back.take()
        {
            info!(agent = %self.agent_id, task = %self.task_id, "worker answered with no file written; pushing back once");
            return Ok(vec![no_file_written_notice(&targets)]);
        }
        Ok(Vec::new())
    }
}

impl WorkerLoopObserver {
    /// Asks kept from before a restart, for the resumed worker's next turn.
    /// Start under the control request kept for the task, if any (I-072 S3).
    pub(super) async fn start_under(
        &mut self,
        control: Option<koteli_core::execution::ControlRequest>,
    ) {
        if let Some(control) = control {
            info!(agent = %self.agent_id, task = %self.task_id, ?control, "a resumed worker starts under the kept control request");
            self.steering.start_under(control).await;
        }
    }

    /// Tell the next model turn `note`, a system notice.
    pub(super) fn deliver_note(&mut self, note: String) {
        self.steering.note(note);
    }

    pub(super) async fn deliver_asks(&mut self, asks: &[String]) {
        for ask in asks {
            self.steering.ask(ask.clone()).await;
        }
    }

    /// Save where the worker stands as its task's checkpoint, `tokens` being
    /// what this attempt's loop spent so far.
    ///
    /// Called after each completed turn, and by a resumed worker before its
    /// first: the checkpoint it resumed was handed over and removed, so an
    /// attempt failing before it completes a turn would otherwise lose it
    /// (seen live: a provider outage hit the resumed attempt's first call).
    pub(super) async fn save_checkpoint(&self, conversation: &Conversation, tokens: u64) {
        let Some(checkpoints) = &self.checkpoints else {
            return;
        };
        let changes = self.change_tracker.current_changes();
        let files: Option<Vec<_>> = changes.iter().map(CheckpointFile::from_change).collect();
        // WHY skip rather than save part: a checkpoint missing one edit would
        // resume a worker that believes it made it.
        let Some(files) = files else {
            warn!(task = %self.task_id, "a staged file is not text; this turn is not checkpointed");
            return;
        };
        let checkpoint = WorkerCheckpoint {
            checkpoint_version: CHECKPOINT_VERSION,
            task_id: self.task_id,
            saved_at: chrono::Utc::now(),
            turns: self.turns,
            tokens_spent: self.earlier_tokens.saturating_add(tokens),
            messages: conversation.messages.clone(),
            files,
            handed_off: checkpoints
                .handoff
                .as_ref()
                .map(|ledger| ledger.handed_off())
                .unwrap_or_default(),
            disputes: checkpoints
                .disputes
                .as_ref()
                .and_then(|ledger| ledger.snapshot(self.task_id)),
            asks_taken: self.steering.asks_taken(),
        };
        if let Err(error) = checkpoints.store.save(&checkpoint).await {
            warn!(task = %self.task_id, %error, "worker checkpoint not saved");
        }
    }
}
