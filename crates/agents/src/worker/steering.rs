//! A human steering a running worker: asking it something, interrupting it,
//! or taking control so every tool call and every answer waits for them.
//!
//! Messages arrive in the worker's mailbox and are read only at the tool
//! loop's boundaries: before a model turn, before a tool call, and after an
//! answer. While the worker waits for a human its wait clock runs, which
//! keeps the wait off the task deadline; each wait is bounded on its own.

use std::time::Duration;

use koteli_core::chat::ChatFailure;
use koteli_core::event::EventBus;
use koteli_core::message::WaitClock;
use koteli_core::tool::{ToolCall, ToolResult};
use koteli_core::tool_loop::ToolDecision;
use koteli_shared::context::truncate_chars;
use koteli_shared::event::{
    AgentControlMode, AgentMessageRole, ApprovalState, DecidedBy, DecisionAction, DecisionOutcome,
    DecisionPoint, Event, ReadDependency, SecurityDecision,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::{AgentSteer, Message as MailboxMessage};
use tokio::sync::mpsc;
use tracing::info;

/// How long one wait for a human may last before the worker gives up.
pub(super) const HUMAN_WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Longest conversation message published as an event.
pub(super) const MAX_PUBLISHED_MESSAGE_CHARS: usize = 16 * 1024;

/// Tool decisions kept for calls that have not reached the gate yet.
const MAX_EARLY_DECISIONS: usize = 32;

/// What one mailbox message did.
enum Applied {
    Asked,
    Released,
    Decision {
        call_id: String,
        approved: bool,
        reason: Option<String>,
    },
    Other,
}

pub(super) struct Steering {
    agent_id: AgentId,
    task_id: TaskId,
    bus: EventBus,
    rx: Option<mpsc::Receiver<MailboxMessage>>,
    clock: WaitClock,
    mode: AgentControlMode,
    /// Human messages for the next model turn.
    pending: Vec<String>,
    /// Asks among `pending`, not yet in the conversation.
    asks_pending: u32,
    /// Asks moved into the conversation, recorded with each checkpoint so a
    /// resumed worker is not given them twice (I-059 S4b).
    asks_taken: u32,
    /// Tool decisions that arrived before their call reached the gate.
    early_decisions: Vec<(String, bool, Option<String>)>,
    /// Set when a shutdown arrives where it cannot end the loop at once.
    cancelled: bool,
    wait_limit: Duration,
}

impl Steering {
    pub(super) fn new(
        agent_id: AgentId,
        task_id: TaskId,
        bus: EventBus,
        rx: Option<mpsc::Receiver<MailboxMessage>>,
        clock: WaitClock,
    ) -> Self {
        Self {
            agent_id,
            task_id,
            bus,
            rx,
            clock,
            mode: AgentControlMode::Running,
            pending: Vec::new(),
            asks_pending: 0,
            asks_taken: 0,
            early_decisions: Vec::new(),
            cancelled: false,
            wait_limit: HUMAN_WAIT_LIMIT,
        }
    }

    #[cfg(test)]
    pub(super) fn with_wait_limit(mut self, limit: Duration) -> Self {
        self.wait_limit = limit;
        self
    }

    pub(super) async fn publish_message(&self, role: AgentMessageRole, content: &str) {
        let _ = self
            .bus
            .publish(
                Event::AgentNodeMessage {
                    id: self.agent_id,
                    task_id: self.task_id,
                    role,
                    content: truncate_chars(content, MAX_PUBLISHED_MESSAGE_CHARS),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    /// Start a resumed worker under the control request a human left on its
    /// task (I-072 S3): an interrupt pauses it at its first boundary, before
    /// any model call.
    pub(super) async fn start_under(&mut self, control: koteli_core::execution::ControlRequest) {
        use koteli_core::execution::ControlRequest;
        self.set_mode(match control {
            ControlRequest::Interrupt => AgentControlMode::Interrupting,
            ControlRequest::TakeControl => AgentControlMode::Controlled,
        })
        .await;
    }

    /// A system note for the next model turn, not a human's ask.
    pub(super) fn note(&mut self, text: String) {
        self.pending.push(text);
    }

    async fn set_mode(&mut self, mode: AgentControlMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        let _ = self
            .bus
            .publish(
                Event::AgentNodeControl {
                    id: self.agent_id,
                    task_id: self.task_id,
                    mode,
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    /// Record a human's decision on `call` for the audit trail. WHY beside
    /// `AgentNodeApproval`: that event reads a release as an approval and
    /// drops the denial's reason; the decision keeps both.
    async fn record_decision(&self, call: &ToolCall, action: DecisionAction, reason: Option<&str>) {
        let outcome = match action {
            DecisionAction::Deny => DecisionOutcome::Denied,
            _ => DecisionOutcome::Allowed,
        };
        let mut decision = SecurityDecision::new(
            outcome,
            DecisionPoint::WorkerApproval,
            DecidedBy::Human,
            call.name.clone(),
            action,
        )
        .with_task(self.task_id)
        .with_agent(self.agent_id);
        if let Some(reason) = reason {
            decision = decision.with_reason(reason);
        }
        koteli_core::audit::publish_decision(&self.bus, decision).await;
    }

    async fn publish_approval(&self, call: &ToolCall, state: ApprovalState) {
        let _ = self
            .bus
            .publish(
                Event::AgentNodeApproval {
                    id: self.agent_id,
                    task_id: self.task_id,
                    call_id: call.id.clone(),
                    tool: call.name.clone(),
                    args: truncate_chars(
                        &serde_json::to_string(&call.args).unwrap_or_default(),
                        MAX_PUBLISHED_MESSAGE_CHARS,
                    ),
                    state,
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    fn cancelled_failure() -> ChatFailure {
        ChatFailure::invalid("agent cancelled via shutdown message")
    }

    async fn apply(&mut self, message: MailboxMessage) -> Result<Applied, ChatFailure> {
        // WHY not `Asked`: the notice is the system's, so it neither resumes
        // a pause nor answers a human wait; it joins the next model turn.
        if let MailboxMessage::StaleReads(stale) = &message {
            info!(agent = %self.agent_id, task = %self.task_id, by = %stale.by_task, files = ?stale.paths, dependents = stale.affected.len(), "stale reads received");
            let by = format!("Task {}", stale.by_task);
            self.pending
                .push(stale_notice(&by, &stale.paths, &stale.affected));
            return Ok(Applied::Other);
        }
        if let MailboxMessage::ChatStaleReads(stale) = &message {
            info!(agent = %self.agent_id, task = %self.task_id, by_session = %stale.by_session, files = ?stale.paths, dependents = stale.affected.len(), "stale reads received from a chat turn");
            let by = format!("A turn of chat {}", stale.by_session);
            self.pending
                .push(stale_notice(&by, &stale.paths, &stale.affected));
            return Ok(Applied::Other);
        }
        if let MailboxMessage::AssumptionsRenamed(renamed) = &message {
            info!(agent = %self.agent_id, task = %self.task_id, assumptions = ?renamed.iter().map(|a| &a.id).collect::<Vec<_>>(), "assumptions followed renamed definitions");
            self.pending.push(rename_notice(renamed));
            return Ok(Applied::Other);
        }
        if let MailboxMessage::AssumptionsInvalidated(invalidated) = &message {
            info!(agent = %self.agent_id, task = %self.task_id, assumptions = ?invalidated.iter().map(|a| &a.id).collect::<Vec<_>>(), "assumptions invalidated");
            self.pending.push(assumption_notice(invalidated));
            return Ok(Applied::Other);
        }
        let MailboxMessage::Steer(steer) = message else {
            if matches!(message, MailboxMessage::Shutdown) {
                info!(agent = %self.agent_id, task = %self.task_id, "shutdown received, aborting tool loop");
                self.cancelled = true;
                return Err(Self::cancelled_failure());
            }
            return Ok(Applied::Other);
        };
        info!(agent = %self.agent_id, task = %self.task_id, ?steer, "steering received");
        Ok(match steer {
            AgentSteer::Ask { text } => {
                self.ask(text).await;
                Applied::Asked
            }
            AgentSteer::Interrupt => {
                if self.mode == AgentControlMode::Running {
                    self.set_mode(AgentControlMode::Interrupting).await;
                }
                Applied::Other
            }
            AgentSteer::TakeControl => {
                match self.mode {
                    AgentControlMode::Running | AgentControlMode::Interrupting => {
                        self.set_mode(AgentControlMode::Controlled).await;
                    }
                    AgentControlMode::Paused => self.set_mode(AgentControlMode::Awaiting).await,
                    AgentControlMode::Controlled | AgentControlMode::Awaiting => {}
                }
                Applied::Other
            }
            AgentSteer::Release => {
                self.set_mode(AgentControlMode::Running).await;
                Applied::Released
            }
            AgentSteer::Approve { call_id } => Applied::Decision {
                call_id,
                approved: true,
                reason: None,
            },
            AgentSteer::Deny { call_id, reason } => Applied::Decision {
                call_id,
                approved: false,
                reason,
            },
        })
    }

    /// Applies every message already in the mailbox.
    async fn drain(&mut self) -> Result<(), ChatFailure> {
        if self.cancelled {
            return Err(Self::cancelled_failure());
        }
        loop {
            let Some(rx) = self.rx.as_mut() else {
                return Ok(());
            };
            let Ok(message) = rx.try_recv() else {
                return Ok(());
            };
            if let Applied::Decision {
                call_id,
                approved,
                reason,
            } = self.apply(message).await?
            {
                self.stash_decision(call_id, approved, reason);
            }
        }
    }

    fn stash_decision(&mut self, call_id: String, approved: bool, reason: Option<String>) {
        if self.early_decisions.len() == MAX_EARLY_DECISIONS {
            self.early_decisions.remove(0);
        }
        self.early_decisions.retain(|(id, ..)| *id != call_id);
        self.early_decisions.push((call_id, approved, reason));
    }

    /// Waits for messages until `done` returns a value, with the wait clock
    /// running. Fails on shutdown, a closed mailbox, or the wait limit.
    async fn wait_for<T>(
        &mut self,
        mut done: impl FnMut(Applied) -> Option<T>,
    ) -> Result<T, ChatFailure> {
        self.clock.begin();
        let outcome = self.wait_loop(&mut done).await;
        self.clock.end();
        outcome
    }

    async fn wait_loop<T>(
        &mut self,
        done: &mut impl FnMut(Applied) -> Option<T>,
    ) -> Result<T, ChatFailure> {
        let limit = tokio::time::Instant::now() + self.wait_limit;
        loop {
            let Some(rx) = self.rx.as_mut() else {
                return Err(ChatFailure::invalid(
                    "this agent cannot be steered: no mailbox",
                ));
            };
            let message = match tokio::time::timeout_at(limit, rx.recv()).await {
                Ok(Some(message)) => message,
                Ok(None) => return Err(Self::cancelled_failure()),
                Err(_) => {
                    return Err(ChatFailure::invalid(format!(
                        "no human answered within {} minutes",
                        self.wait_limit.as_secs() / 60
                    )));
                }
            };
            let applied = self.apply(message).await?;
            if let Some(value) = done(applied) {
                return Ok(value);
            }
        }
    }

    /// After an interrupt took effect: waits until a human asks something
    /// (it resumes with the message) or releases it.
    async fn pause(&mut self) -> Result<(), ChatFailure> {
        self.set_mode(AgentControlMode::Paused).await;
        self.wait_for(|applied| match applied {
            Applied::Asked | Applied::Released => Some(()),
            _ => None,
        })
        .await?;
        // Asked while paused resumes alone; asked after taking control while
        // paused resumes controlled.
        let resumed = match self.mode {
            AgentControlMode::Awaiting | AgentControlMode::Controlled => {
                AgentControlMode::Controlled
            }
            _ => AgentControlMode::Running,
        };
        self.set_mode(resumed).await;
        Ok(())
    }

    /// Before a model turn: applies what arrived, and pauses if an
    /// interrupt is due.
    pub(super) async fn before_model_turn(&mut self) -> Result<(), ChatFailure> {
        self.drain().await?;
        if self.mode == AgentControlMode::Interrupting {
            self.pause().await?;
        }
        Ok(())
    }

    /// Adds the system's `notice` to the model turn about to run.
    pub(super) fn add_notice(&mut self, notice: String) {
        self.pending.push(notice);
    }

    /// Human messages to add before the model turn about to run.
    pub(super) fn take_pending(&mut self) -> Vec<String> {
        self.asks_taken = self
            .asks_taken
            .saturating_add(std::mem::take(&mut self.asks_pending));
        std::mem::take(&mut self.pending)
    }

    /// A human's `text`, for the next model turn: sent to the running worker,
    /// or kept from before a restart for a resumed one.
    pub(super) async fn ask(&mut self, text: String) {
        self.publish_message(AgentMessageRole::Human, &text).await;
        self.pending.push(text);
        self.asks_pending = self.asks_pending.saturating_add(1);
    }

    /// The asks the conversation holds so far.
    pub(super) fn asks_taken(&self) -> u32 {
        self.asks_taken
    }

    /// Before a tool call: pauses on a due interrupt, and under control waits
    /// for the human to approve or deny the call.
    /// Whether the worker runs on its own, with no human steering or
    /// stopping it.
    pub(super) fn works_alone(&self) -> bool {
        self.mode == AgentControlMode::Running
    }

    pub(super) async fn before_tool_call(&mut self, call: &ToolCall) -> ToolDecision {
        if let Err(failure) = self.tool_gate().await {
            return ToolDecision::Skip(ToolResult::Error(failure.to_string()));
        }
        match self.approval(call).await {
            Ok(None) => ToolDecision::Execute,
            Ok(Some(reason)) => ToolDecision::Skip(ToolResult::Error(reason)),
            Err(failure) => ToolDecision::Skip(ToolResult::Error(failure.to_string())),
        }
    }

    async fn tool_gate(&mut self) -> Result<(), ChatFailure> {
        self.drain().await?;
        if self.mode == AgentControlMode::Interrupting {
            self.pause().await?;
        }
        Ok(())
    }

    /// `Ok(None)` runs the call; `Ok(Some(reason))` skips it.
    async fn approval(&mut self, call: &ToolCall) -> Result<Option<String>, ChatFailure> {
        if self.mode != AgentControlMode::Controlled {
            return Ok(None);
        }
        self.publish_approval(call, ApprovalState::Pending).await;
        let early = self
            .early_decisions
            .iter()
            .position(|(id, ..)| *id == call.id)
            .map(|index| self.early_decisions.remove(index));
        let decision = match early {
            Some((_, approved, reason)) => Some((approved, reason)),
            None => {
                self.set_mode(AgentControlMode::Awaiting).await;
                let call_id = call.id.clone();
                self.wait_for(|applied| match applied {
                    Applied::Decision {
                        call_id: decided,
                        approved,
                        reason,
                    } if decided == call_id => Some(Some((approved, reason))),
                    // Released: the call runs and the worker goes on alone.
                    Applied::Released => Some(None),
                    _ => None,
                })
                .await?
            }
        };
        match decision {
            None => {
                self.publish_approval(call, ApprovalState::Approved).await;
                self.record_decision(call, DecisionAction::Release, None)
                    .await;
                Ok(None)
            }
            Some((true, _)) => {
                self.publish_approval(call, ApprovalState::Approved).await;
                self.record_decision(call, DecisionAction::Approve, None)
                    .await;
                self.set_mode(AgentControlMode::Controlled).await;
                Ok(None)
            }
            Some((false, reason)) => {
                self.publish_approval(call, ApprovalState::Denied).await;
                self.record_decision(call, DecisionAction::Deny, reason.as_deref())
                    .await;
                self.set_mode(AgentControlMode::Controlled).await;
                Ok(Some(match reason {
                    Some(reason) if !reason.trim().is_empty() => {
                        format!("A human denied this tool call: {}", reason.trim())
                    }
                    _ => "A human denied this tool call.".to_string(),
                }))
            }
        }
    }

    /// After an answer: messages a human sent meanwhile continue the work;
    /// under control the worker waits for the next instruction or a release.
    pub(super) async fn after_answer(&mut self) -> Result<Vec<String>, ChatFailure> {
        self.drain().await?;
        if !self.pending.is_empty() {
            return Ok(self.take_pending());
        }
        match self.mode {
            AgentControlMode::Controlled | AgentControlMode::Awaiting => {
                self.set_mode(AgentControlMode::Awaiting).await;
                let asked = self
                    .wait_for(|applied| match applied {
                        Applied::Asked => Some(true),
                        Applied::Released => Some(false),
                        _ => None,
                    })
                    .await?;
                if asked {
                    self.set_mode(AgentControlMode::Controlled).await;
                    Ok(self.take_pending())
                } else {
                    Ok(Vec::new())
                }
            }
            // An interrupt that arrives with the answer has nothing left to stop.
            AgentControlMode::Interrupting => {
                self.set_mode(AgentControlMode::Running).await;
                Ok(Vec::new())
            }
            AgentControlMode::Running | AgentControlMode::Paused => Ok(Vec::new()),
        }
    }
}

/// What the worker is told when another task's commit changed files it
/// read, or files that files it read depend on.
/// What the worker is told when `by` (`Task …` or `A turn of chat …`)
/// committed changes to files it read, `paths`, or to files those it read
/// depend on, `affected`.
/// What the worker is told of assumptions whose definitions were renamed
/// or moved (I-080 S3): they stay open, now about the new name.
fn rename_notice(renamed: &[koteli_shared::event::RenamedAssumption]) -> String {
    let short = |entity: &str| {
        entity
            .strip_prefix("rust:")
            .or_else(|| entity.strip_prefix("file:"))
            .unwrap_or(entity)
            .to_owned()
    };
    renamed
        .iter()
        .map(|assumption| {
            format!(
                "`{}` was renamed or moved to `{}`, unchanged; your assumption {:?} now names \
                 it and still holds.",
                short(&assumption.from),
                short(&assumption.to),
                assumption.statement
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the worker is told of assumptions a change made out of date
/// (I-077 S3, design decision 4).
fn assumption_notice(invalidated: &[koteli_shared::event::InvalidatedAssumption]) -> String {
    invalidated
        .iter()
        .map(|assumption| {
            let by = match assumption.by.as_deref() {
                Some(by) if by.starts_with("task ") => format!("Task {}", &by[5..]),
                Some(by) if by.starts_with("chat ") => format!("A turn of chat {}", &by[5..]),
                Some("outside koteli") => "An edit outside koteli".to_owned(),
                _ => "A change".to_owned(),
            };
            let entity = assumption
                .entity
                .strip_prefix("rust:")
                .or_else(|| assumption.entity.strip_prefix("file:"))
                .unwrap_or(&assumption.entity);
            format!(
                "{by} changed `{entity}` (world v{}), which you assumed: {:?}. Read it \
                 again, then `assume` again if it still holds, or `withdraw` it; your \
                 change cannot commit while it stands invalidated.",
                assumption.world_version, assumption.statement
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn stale_notice(by: &str, paths: &[String], affected: &[ReadDependency]) -> String {
    let mut notice = Vec::new();
    if !paths.is_empty() {
        notice.push(format!(
            "{by} just committed changes to files you read: {}. What you \
             read of them is out of date. Read them again before you finish; \
             your change is checked against what you last read.",
            paths.join(", ")
        ));
    }
    let (chains, direct): (Vec<ReadDependency>, Vec<ReadDependency>) = affected
        .iter()
        .cloned()
        .partition(|edge| edge.via.is_some());
    if !direct.is_empty() {
        notice.push(format!(
            "{by} just committed changes to files that files you read \
             depend on: {}. What those files rely on may have changed. Read \
             the changed files before you finish, and check that your change \
             still fits them.",
            ReadDependency::list(&direct)
        ));
    }
    // WHY weaker: a second-hop file changed with the commit far less often
    // than a direct dependent in this repository's history (I-044 design).
    if !chains.is_empty() {
        notice.push(format!(
            "Files you read may also be affected, through files you did not \
             read: {}. If your change relies on what those files take from \
             the changed ones, read the changed files too.",
            ReadDependency::list(&chains)
        ));
    }
    notice.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_shared::event::{ChatStaleRead, StaleRead};

    #[tokio::test]
    async fn a_wait_ends_at_its_limit_and_stops_the_clock() {
        let (tx, rx) = mpsc::channel(4);
        let clock = WaitClock::default();
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            clock.clone(),
        )
        .with_wait_limit(Duration::from_millis(40));
        tx.send(MailboxMessage::Steer(AgentSteer::Interrupt))
            .await
            .unwrap();

        let failure = steering.before_model_turn().await.unwrap_err().to_string();

        assert!(failure.contains("no human answered"), "{failure}");
        assert!(clock.waited() >= Duration::from_millis(40));
        assert!(!clock.is_waiting());
    }

    #[tokio::test]
    async fn without_a_mailbox_a_worker_cannot_be_paused() {
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            None,
            WaitClock::default(),
        );
        steering.mode = AgentControlMode::Interrupting;
        assert!(steering.before_model_turn().await.is_err());
    }

    fn stale(by_task: TaskId) -> MailboxMessage {
        MailboxMessage::StaleReads(StaleRead {
            by_task,
            paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            affected: Vec::new(),
        })
    }

    #[test]
    fn a_notice_names_each_read_file_and_what_it_depends_on() {
        let by_task = TaskId::new();
        let notice = stale_notice(
            &format!("Task {by_task}"),
            &[],
            &[ReadDependency {
                path: "src/y.rs".into(),
                depends_on: "src/x.rs".into(),
                line: 3,
                via: None,
            }],
        );

        assert!(notice.contains(&by_task.to_string()), "{notice}");
        assert!(
            notice.contains("src/y.rs (uses src/x.rs at line 3)"),
            "{notice}"
        );
        assert!(notice.contains("Read the changed files"), "{notice}");
        assert!(
            !notice.contains("files you read:"),
            "no stale files: {notice}"
        );
    }

    #[test]
    fn a_chain_is_told_apart_as_a_weaker_may_also() {
        let edge = |path: &str, via: Option<&str>| ReadDependency {
            path: path.into(),
            depends_on: "src/a.rs".into(),
            line: 2,
            via: via.map(str::to_owned),
        };
        let notice = stale_notice(
            "Task t",
            &[],
            &[edge("src/b.rs", None), edge("src/c.rs", Some("src/b2.rs"))],
        );
        let (direct, chain) = notice.split_once("may also be affected").expect(&notice);
        assert!(
            direct.contains("src/b.rs (uses src/a.rs at line 2)"),
            "{notice}"
        );
        assert!(
            !direct.contains("src/c.rs"),
            "the chain is not a direct edge: {notice}"
        );
        assert!(
            chain.contains("src/c.rs (uses src/b2.rs at line 2, which uses src/a.rs)"),
            "{notice}"
        );

        let only_chain = stale_notice("Task t", &[], &[edge("src/c.rs", Some("src/b2.rs"))]);
        assert!(only_chain.contains("may also be affected"), "{only_chain}");
        assert!(
            !only_chain.contains("depend on:"),
            "no direct list: {only_chain}"
        );
    }

    #[tokio::test]
    async fn stale_reads_join_the_next_model_turn() {
        let (tx, rx) = mpsc::channel(4);
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            WaitClock::default(),
        );
        let by_task = TaskId::new();
        tx.send(stale(by_task)).await.unwrap();

        steering.before_model_turn().await.unwrap();
        let pending = steering.take_pending();

        assert_eq!(pending.len(), 1, "{pending:?}");
        assert!(pending[0].contains(&by_task.to_string()), "{}", pending[0]);
        assert!(pending[0].contains("src/a.rs, src/b.rs"), "{}", pending[0]);
        assert!(pending[0].contains("Read them again"), "{}", pending[0]);
    }

    #[tokio::test]
    async fn a_chat_turn_commit_joins_the_next_model_turn_naming_its_chat() {
        let (tx, rx) = mpsc::channel(4);
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            WaitClock::default(),
        );
        tx.send(MailboxMessage::ChatStaleReads(ChatStaleRead {
            by_session: "chat-1".into(),
            paths: vec!["src/a.rs".into()],
            affected: Vec::new(),
        }))
        .await
        .unwrap();

        steering.before_model_turn().await.unwrap();
        let pending = steering.take_pending();

        assert_eq!(pending.len(), 1, "{pending:?}");
        assert!(
            pending[0].starts_with(
                "A turn of chat chat-1 just committed changes to files you read: src/a.rs."
            ),
            "{}",
            pending[0]
        );
    }

    fn invalidated(by: Option<&str>) -> MailboxMessage {
        MailboxMessage::AssumptionsInvalidated(vec![koteli_shared::event::InvalidatedAssumption {
            id: "t-a1".into(),
            entity: "rust:src/util.rs::helper#function".into(),
            statement: "returns u32".into(),
            world_version: 4,
            by: by.map(str::to_owned),
        }])
    }

    #[tokio::test]
    async fn an_invalidated_assumption_joins_the_next_turn_and_continues_an_answer() {
        let (tx, rx) = mpsc::channel(4);
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            WaitClock::default(),
        );
        tx.send(invalidated(Some("task T-9"))).await.unwrap();
        steering.before_model_turn().await.unwrap();
        let pending = steering.take_pending();
        assert_eq!(
            pending,
            [
                "Task T-9 changed `src/util.rs::helper#function` (world v4), which you assumed: \
              \"returns u32\". Read it again, then `assume` again if it still holds, or \
              `withdraw` it; your change cannot commit while it stands invalidated."
            ]
        );

        tx.send(invalidated(Some("outside koteli"))).await.unwrap();
        let next = steering.after_answer().await.unwrap();
        assert_eq!(next.len(), 1, "{next:?}");
        assert!(
            next[0].starts_with("An edit outside koteli changed"),
            "{}",
            next[0]
        );
    }

    #[tokio::test]
    async fn a_renamed_assumption_is_told_once_as_still_holding() {
        let (tx, rx) = mpsc::channel(4);
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            WaitClock::default(),
        );
        tx.send(MailboxMessage::AssumptionsRenamed(vec![
            koteli_shared::event::RenamedAssumption {
                id: "t-a1".into(),
                from: "rust:src/util.rs::helper#function".into(),
                to: "rust:src/util.rs::assist#function".into(),
                statement: "returns 1".into(),
            },
        ]))
        .await
        .unwrap();
        steering.before_model_turn().await.unwrap();
        assert_eq!(
            steering.take_pending(),
            ["`src/util.rs::helper#function` was renamed or moved to \
              `src/util.rs::assist#function`, unchanged; your assumption \"returns 1\" now \
              names it and still holds."]
        );
    }

    /// WHY: a worker that finished from stale reads would only fail its
    /// commit; the notice sends it back to read them.
    #[tokio::test]
    async fn stale_reads_that_arrive_with_the_answer_continue_the_loop() {
        let (tx, rx) = mpsc::channel(4);
        let mut steering = Steering::new(
            AgentId::new(),
            TaskId::new(),
            EventBus::new(),
            Some(rx),
            WaitClock::default(),
        );
        tx.send(stale(TaskId::new())).await.unwrap();

        let next = steering.after_answer().await.unwrap();

        assert_eq!(next.len(), 1, "{next:?}");
        assert!(steering.works_alone());
    }
}
