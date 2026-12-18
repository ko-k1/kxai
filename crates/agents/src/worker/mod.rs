use async_trait::async_trait;
use koteli_core::agent::{AgentBehavior, AgentOutput};
use koteli_core::chat::Conversation;
use koteli_core::event::EventBus;
use koteli_core::message::Mailbox;
use koteli_core::tool::ChatRole;
use koteli_core::tool_loop::run_tool_loop;
use koteli_shared::error::{AgentError, BudgetKind, LLMError, SystemError, TaskError};
use koteli_shared::event::Event;
use tracing::{error, info};

mod backend;
mod changes;
mod clock;
mod context;
mod dispute;
mod events;
mod factory;
mod outline;
mod prompt;
mod spawn;
pub mod stall;
mod steering;
mod superseded;

use backend::SamplingWorkerBackend;
use changes::ChangeTracker;
use context::WorkerContext;
use events::WorkerLoopObserver;
use steering::Steering;

pub use clock::{SystemWorkerClock, WorkerClock};
pub use context::{CodeModelContext, CodeWorkerBuildError, CodeWorkerInput};
pub use dispute::DisputeReview;
pub use factory::CodeBehaviorFactory;
pub use prompt::{build_code_system_prompt, build_generic_system_prompt, is_code_target};
pub use spawn::{ChildSpend, SpawnSubtask, StagedWrites};

/// File-scoped code behavior with a complete immutable execution context.
pub struct CodeWorkerAgent {
    context: WorkerContext,
}

impl CodeWorkerAgent {
    fn from_context(context: WorkerContext) -> Self {
        Self { context }
    }
}

#[async_trait]
impl AgentBehavior for CodeWorkerAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        bus: &EventBus,
    ) -> Result<AgentOutput, SystemError> {
        let task = &self.context.task;
        let agent_id = self.context.agent_id;
        let target_paths = task.target_paths();

        info!(agent = %agent_id, task = %task.id, "code worker snapshotting repository");
        let snapshot = self
            .context
            .repository
            .snapshot(&target_paths)
            .await
            .map_err(|e| AgentError::SpawnFailed(format!("snapshot failed: {e}")))?;
        if let Err(e) = bus
            .publish(
                Event::SnapshotCreated(snapshot.clone()),
                Some(agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %agent_id, task = %task.id, "failed to publish snapshot created event: {e}");
        }

        if let Err(e) = bus
            .publish(
                Event::AIThinkStarted {
                    agent_id,
                    task_id: task.id,
                    model: self.context.model_name.clone(),
                },
                Some(agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %agent_id, task = %task.id, "failed to publish AIThinkStarted event: {e}");
        }

        let started = self.context.clock.now();
        let mut conversation = Conversation {
            system_prompt: Some(self.context.system_prompt.clone()),
            messages: self.context.messages.to_vec(),
            request_context: self.context.request_context.clone(),
        };

        let chat_backend =
            SamplingWorkerBackend::new(self.context.backend.clone(), task.budget.max_tokens)
                // WHY in this order: the project's instructions, then what
                // the user taught, which ranks below them (ADR-0019).
                .with_guidance(
                    self.context
                        .guidance
                        .iter()
                        .chain(&self.context.memory)
                        .cloned()
                        .collect(),
                );
        let mut tracker = ChangeTracker::new(self.context.repository.clone(), &snapshot);
        if let Some(resumed) = &self.context.resumed {
            tracker.restore(&resumed.changes);
            info!(
                agent = %agent_id,
                task = %task.id,
                turns = resumed.turns,
                files = resumed.changes.len(),
                "code worker resumes an interrupted attempt"
            );
        }
        let steering = Steering::new(
            agent_id,
            task.id,
            bus.clone(),
            mailbox.receiver(),
            mailbox.wait_clock(),
        );
        let (turns, earlier_tokens) = self
            .context
            .resumed
            .as_ref()
            .map_or((0, 0), |resumed| (resumed.turns, resumed.tokens_spent));
        let mut observer =
            WorkerLoopObserver::new(agent_id, task.id, bus.clone(), tracker, steering)
                .with_checkpoints(self.context.checkpoints.clone(), turns, earlier_tokens)
                .with_usage(mailbox.usage(), self.context.model_name.clone())
                .with_pinned_reads(self.context.pinned_reads.clone())
                .with_staged_writes(self.context.staged_writes.clone())
                .with_background_checks(self.context.background_checks.clone())
                .with_background_answers(self.context.background_answers.clone())
                .with_push_back(push_back_targets(task))
                .with_budget_warning(task.budget.max_tokens)
                .with_stall_watch(task.tool_permissions.write, self.context.stall_reroute);
        let prompts: Vec<String> = conversation
            .messages
            .iter()
            .filter(|message| message.role == ChatRole::User)
            .map(|message| message.content.clone())
            .collect();
        observer.publish_task_prompt(&prompts).await;
        if let Some(resumed) = &self.context.resumed {
            observer.save_checkpoint(&conversation, 0).await;
            // WHY after the save: the asks are in this task's kept asks, not
            // yet in its conversation, so a crash before the next turn gives
            // them to the next resume again.
            observer.deliver_asks(&resumed.asks).await;
            if let Some(note) = &resumed.unanswered {
                observer.deliver_note(note.clone());
            }
            observer.start_under(resumed.control).await;
        }

        info!(agent = %agent_id, task = %task.id, "code worker thinking");
        let outcome = run_tool_loop(
            &chat_backend,
            &self.context.tools,
            &mut conversation,
            self.context.loop_config.clone(),
            &mut observer,
        )
        .await;
        // WHY before the loop's own error: a stall is the reason the loop
        // ended, and the runtime may continue it on a stronger tier (I-075).
        if outcome.is_err()
            && let Some(reason) = observer.stalled.take()
        {
            return Err(AgentError::Stalled(reason).into());
        }
        // WHY (I-083 F39, the user's choice of 2026-12-03): live, a worker's
        // crate built when the budget ran out on one more call, and the
        // whole change was discarded unvalidated. A change made before the
        // budget ran out goes on to validation, which still rejects
        // anything broken; an attempt that wrote nothing still fails.
        let outcome = match outcome {
            Err(koteli_core::model::ChatFailure {
                error: LLMError::TokenLimit { requested, max },
                ..
            }) if !observer.has_no_changes() => {
                info!(
                    agent = %agent_id,
                    task = %task.id,
                    spent = requested,
                    budget = max,
                    "token budget ran out; the change so far goes to validation"
                );
                Ok(koteli_core::tool_loop::ToolLoopOutcome {
                    final_content: format!(
                        "The token budget ran out ({requested} of {max} tokens spent); \
                         the change made so far goes to validation."
                    ),
                    token_usage: requested,
                    turns: 0,
                    hit_turn_limit: false,
                    stopped_repeating: false,
                })
            }
            other => other,
        };
        let outcome = outcome.map_err(|failure| match failure.error {
            LLMError::TokenLimit { requested, max } => {
                SystemError::Task(TaskError::BudgetExceeded {
                    kind: BudgetKind::Tokens,
                    limit: max,
                    actual: requested,
                })
            }
            // WHY typed: a provider that is only unavailable for now is no
            // fault of the attempt; the runtime keeps its checkpoint so a
            // retry resumes it.
            error if error.is_provider_unavailable() => SystemError::LLM(error),
            // WHY typed: the runtime may continue the attempt from its
            // checkpoint on a model with a larger window (I-053 S2).
            error @ LLMError::ContextOverflow { .. } => SystemError::LLM(error),
            error => SystemError::Agent(AgentError::SpawnFailed(format!(
                "backend think error: {error}"
            ))),
        })?;

        if outcome.hit_turn_limit {
            return Err(AgentError::SpawnFailed(format!(
                "tool loop exhausted maximum turn guard after {} model turns",
                outcome.turns
            ))
            .into());
        }

        let latency_ms = self
            .context
            .clock
            .now()
            .checked_duration_since(started)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let changes = observer.into_change_tracker().file_changes().await;

        // WHY only here: this pairs the `AIThinkStarted` above. The runtime
        // re-published it on completion too, and every token total counted
        // each run twice.
        if let Err(error) = bus
            .publish(
                Event::AIThinkCompleted {
                    agent_id,
                    task_id: task.id,
                    token_usage: outcome.token_usage,
                    latency_ms,
                    model: self.context.model_name.clone(),
                },
                Some(agent_id),
                Some(outcome.final_content.clone()),
                None,
            )
            .await
        {
            error!(
                agent = %agent_id,
                task = %task.id,
                "failed to publish AIThinkCompleted event: {error}"
            );
        }

        info!(
            agent = %agent_id,
            task = %task.id,
            tokens = outcome.token_usage,
            changes = changes.len(),
            "code worker done"
        );
        Ok(AgentOutput {
            task_id: task.id,
            agent_id,
            changes,
            reasoning: outcome.final_content,
            token_usage: outcome.token_usage,
            latency_ms,
            model: self.context.model_name.clone(),
            snapshot_id: snapshot.id,
            change_checks: None,
            reads: Vec::new(),
            bases: Default::default(),
            coordinated: false,
        })
    }
}

/// The targets a worker for `task` may write, which its push-back names;
/// none when it may write nothing.
fn push_back_targets(task: &koteli_shared::task::Task) -> Vec<String> {
    if !task.tool_permissions.write {
        return Vec::new();
    }
    task.writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

#[cfg(test)]
mod tests;
