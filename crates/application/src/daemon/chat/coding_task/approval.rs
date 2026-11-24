//! The daemon's completion gate: it asks the human whose chat delegated a
//! task, through that turn's confirmation channel.
//!
//! WHY the turn's channel: it already carries `ConfirmRequest` to every
//! client and back, so asking needs no new wire message. The human is the
//! only approver: no agent's authority holds `approve:unverified-merge`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::audit::publish_decision;
use koteli_core::chat::{ChatEvent, ConfirmationAction};
use koteli_core::completion_gate::{
    ApprovalNeed, Approver, CompletionGate, GateDecision, NO_APPROVER,
};
use koteli_core::dispute::DISPUTE_CHECK;
use koteli_core::event::EventBus;
use koteli_core::human_question::{ASK_HUMAN_TOOL, HumanAsker, HumanReply};
use koteli_core::validation::ValidationResult;
use koteli_core::verification::Verification;
use koteli_shared::event::{
    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
};
use koteli_shared::id::TaskId;
use koteli_shared::task::Task;
use tracing::info;

use super::ProgressSink;
use crate::daemon::chat::notices::NoticeBoard;
use crate::daemon::chat::unattended::{
    AUTOMATED_QUESTION_REPLY, AUTOMATION_APPROVER, AutomateMerge, Unattended,
};

/// The confirmation's tool name, which clients show beside its details.
pub(crate) const GATE_CONFIRMATION: &str = "merge_unverified";

/// Who may approve each delegated task's merge: the human of the chat turn
/// that delegated it, while that delegation runs.
#[derive(Clone)]
pub struct ChatApprovals {
    askers: Arc<Mutex<HashMap<TaskId, Asker>>>,
    /// Where each decision is recorded for the audit trail; none records
    /// nothing.
    events: Option<Arc<EventBus>>,
    /// How long a worker's question waits for a reply, queueing included.
    question_limit: Duration,
    /// Which conversations answer their prompts by policy (ADR-0015).
    unattended: Unattended,
    /// Where a gate no turn can ask is announced; set once by the daemon.
    notices: Arc<OnceLock<NoticeBoard>>,
    /// Gates no turn could ask, by conversation (`""` for a task with
    /// none), asked by its next turn (ADR-0017 Decision 3) or answered by
    /// `koteli-cli task approve`.
    parked: Arc<Mutex<HashMap<String, Vec<ParkedGate>>>>,
    /// How long a parked gate waits for that turn before it refuses.
    park_limit: Duration,
}

/// A gate waiting for its conversation's next turn to ask it.
struct ParkedGate {
    task: TaskId,
    /// The confirmation id and question the turn asks.
    id: String,
    details: String,
    /// Where the answer goes: whether it allows the merge, and who gave it.
    reply: tokio::sync::oneshot::Sender<(bool, String)>,
}

/// How long a parked gate waits for a turn in its conversation.
const PARK_LIMIT: Duration = Duration::from_secs(30 * 60);

impl Default for ChatApprovals {
    fn default() -> Self {
        Self {
            askers: Arc::default(),
            events: None,
            question_limit: QUESTION_LIMIT,
            unattended: Unattended::default(),
            notices: Arc::default(),
            parked: Arc::default(),
            park_limit: PARK_LIMIT,
        }
    }
}

/// How long a worker's question waits for a reply: the confirmation
/// timeout every other prompt has, so the prompt and the wait end together.
pub(crate) const QUESTION_LIMIT: Duration = super::super::agent::CONFIRMATION_TIMEOUT;

#[derive(Clone)]
struct Asker {
    approver: Approver,
    turn: ProgressSink,
    /// The conversation whose turn asks.
    session: String,
}

/// Keeps a delegation's approver registered; dropping it forgets the
/// approver, so a finished delegation's chat is never asked.
pub(super) struct Registration {
    approvals: ChatApprovals,
    root: TaskId,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.approvals.lock().remove(&self.root);
    }
}

impl ChatApprovals {
    /// Wait at most `limit` for a reply to a worker's question.
    pub fn with_question_limit(mut self, limit: Duration) -> Self {
        self.question_limit = limit;
        self
    }

    /// Read each conversation's unattended mode from `unattended`.
    ///
    /// A worker's question then waits as long as its prompt can: the
    /// unattended wait, plus a client's 300 s if one attaches at its end.
    pub fn with_unattended(mut self, unattended: Unattended) -> Self {
        self.question_limit = unattended
            .settings()
            .unattended_wait
            .max(QUESTION_LIMIT)
            .saturating_add(QUESTION_LIMIT);
        self.unattended = unattended;
        self
    }

    /// Let a parked gate wait at most `limit` for a turn.
    #[cfg(test)]
    pub(crate) fn with_park_limit(mut self, limit: Duration) -> Self {
        self.park_limit = limit;
        self
    }

    /// Announce gates no turn can ask on `board`; without it they are
    /// refused at once, as before ADR-0017. Later calls are ignored.
    pub(crate) fn install_notices(&self, board: NoticeBoard) {
        if self.notices.set(board).is_err() {
            tracing::warn!("the approvals' notice board was installed twice");
        }
    }

    /// Ask, through `turn`, every gate parked for conversation `session`,
    /// one at a time; a gate left unanswered (the turn ended, the prompt
    /// expired) parks again for the next turn.
    pub(in crate::daemon::chat) async fn ask_parked(&self, session: &str, turn: &ProgressSink) {
        let gates = self
            .parked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session)
            .unwrap_or_default();
        for gate in gates {
            if gate.reply.is_closed() {
                continue;
            }
            info!(task = %gate.task, conversation = %session, "asking a parked merge approval");
            match turn.ask(gate.id.clone(), gate.details.clone()).await {
                Some(allowed) => {
                    // WHY ignored: the gate stopped waiting (its limit
                    // passed) between the question and the answer.
                    let _ = gate
                        .reply
                        .send((allowed, format!("the human in chat session {session}")));
                }
                None => self.park(session, gate),
            }
        }
    }

    /// Answer the gate `task` waits on from outside any chat
    /// (`koteli-cli task approve`): `false` when no gate of that task waits.
    pub(crate) fn answer(&self, task: TaskId, allowed: bool) -> bool {
        let gate = {
            let mut parked = self
                .parked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            parked.values_mut().find_map(|gates| {
                let index = gates.iter().position(|gate| gate.task == task)?;
                Some(gates.remove(index))
            })
        };
        match gate {
            Some(gate) => {
                info!(task = %task, allowed, "a parked merge approval was answered with koteli-cli task approve");
                gate.reply
                    .send((allowed, "the human using koteli-cli task approve".into()))
                    .is_ok()
            }
            None => false,
        }
    }

    fn park(&self, session: &str, gate: ParkedGate) {
        self.parked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(session.to_owned())
            .or_default()
            .push(gate);
    }

    /// Park the gate of `task` until the next turn in `session` asks it or
    /// `koteli-cli task approve` answers it, telling the conversation so;
    /// `None` when no notice board is installed (outside the daemon).
    async fn park_until_answered(
        &self,
        task: &Task,
        session: Option<&str>,
        details: String,
    ) -> Option<Option<(bool, String)>> {
        let board = self.notices.get()?;
        let key = session.unwrap_or_default();
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.park(
            key,
            ParkedGate {
                task: task.id,
                id: format!("{GATE_CONFIRMATION}-{}", task.id),
                details,
                reply,
            },
        );
        let minutes = self.park_limit.as_secs() / 60;
        match session {
            Some(session) => {
                board
                    .post(
                        session,
                        format!(
                            "Task {id} waits for your approval to merge its change. Send any message \
                             in this conversation to be asked, or run `koteli-cli task approve {id}` \
                             (`--deny` refuses); it waits up to {minutes} minutes, then the change \
                             is refused.",
                            id = task.id,
                        ),
                    )
                    .await;
                info!(task = %task.id, conversation = %session, "parked a merge approval for the conversation's next turn");
            }
            None => {
                tracing::warn!(task = %task.id, minutes, "a merge waits for `koteli-cli task approve`");
            }
        }
        let answered = tokio::time::timeout(self.park_limit, answer).await;
        // WHY on every path: a gate that stopped waiting must not be asked.
        self.parked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key.to_owned())
            .or_default()
            .retain(|gate| gate.task != task.id);
        Some(answered.ok().and_then(Result::ok))
    }

    /// Record each gate decision on `events`.
    pub fn with_events(mut self, events: Arc<EventBus>) -> Self {
        self.events = Some(events);
        self
    }

    /// Ask through `turn` for `root` and its sub-tasks until the returned
    /// registration drops.
    pub(super) fn register(&self, root: TaskId, session: &str, turn: ProgressSink) -> Registration {
        let approver = Approver::human(format!("the human in chat session {session}"));
        self.lock().insert(
            root,
            Asker {
                approver,
                turn,
                session: session.to_owned(),
            },
        );
        Registration {
            approvals: self.clone(),
            root,
        }
    }

    /// The asker for `task`: its own, or its parent's for a sub-task.
    fn asker(&self, task: &Task) -> Option<Asker> {
        let askers = self.lock();
        askers
            .get(&task.id)
            .or_else(|| task.parent.and_then(|parent| askers.get(&parent)))
            .cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TaskId, Asker>> {
        // WHY recover: the map holds plain values, and a panic elsewhere
        // must not wedge every later merge.
        self.askers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Ask the asker of `task`, if one may approve: the decision, who made
    /// it, and the conversation that was asked.
    async fn ask(
        &self,
        task: &Task,
        verification: &Verification,
        checks: &[ValidationResult],
        need: &ApprovalNeed,
    ) -> (GateDecision, DecidedBy, Option<String>) {
        let Some(asker) = self
            .asker(task)
            .filter(|asker| asker.approver.may_approve_merge())
        else {
            return self
                .ask_without_turn(task, verification, checks, need)
                .await;
        };
        // WHY decided here, unasked: in `automate` nobody is expected to
        // answer, and `[conversations] automate_merge` is the human's
        // standing answer.
        if self.unattended.automates(&asker.session) {
            let decision = match self.unattended.settings().automate_merge {
                AutomateMerge::Merge => GateDecision::Approved {
                    by: AUTOMATION_APPROVER.into(),
                },
                AutomateMerge::Refuse => GateDecision::Refused {
                    reason: "unattended automation refuses merges \
                             ([conversations] automate_merge = \"refuse\")"
                        .into(),
                },
            };
            info!(task = %task.id, ?decision, "unattended automation decided a merge");
            let answer = match decision {
                GateDecision::Approved { .. } => ConfirmationAction::AllowOnce,
                GateDecision::Refused { .. } => ConfirmationAction::Deny,
            };
            asker
                .turn
                .announce_automated(
                    format!("{GATE_CONFIRMATION}-{}", task.id),
                    GATE_CONFIRMATION,
                    answer,
                )
                .await;
            return (decision, DecidedBy::Policy, Some(asker.session));
        }
        info!(task = %task.id, state = %verification.state, "asking the delegating chat to approve a merge");
        let id = format!("{GATE_CONFIRMATION}-{}", task.id);
        let (decision, by) = match asker
            .turn
            .ask(id, question(task, verification, checks, need))
            .await
        {
            Some(true) => (
                GateDecision::Approved {
                    by: asker.approver.name,
                },
                DecidedBy::Human,
            ),
            Some(false) => (
                GateDecision::Refused {
                    reason: "the human declined".into(),
                },
                DecidedBy::Human,
            ),
            None => (
                GateDecision::Refused {
                    reason: "no client answered".into(),
                },
                DecidedBy::Unanswered,
            ),
        };
        (decision, by, Some(asker.session))
    }
}

impl ChatApprovals {
    /// Decide a gate no turn is waiting on (a task resumed at start): by
    /// policy in an `automate` conversation, else at the conversation's next
    /// turn (ADR-0017 Decision 3) or by `koteli-cli task approve`, which
    /// alone answers a task with no conversation.
    async fn ask_without_turn(
        &self,
        task: &Task,
        verification: &Verification,
        checks: &[ValidationResult],
        need: &ApprovalNeed,
    ) -> (GateDecision, DecidedBy, Option<String>) {
        let no_approver = || GateDecision::Refused {
            reason: NO_APPROVER.into(),
        };
        let session = task.session.clone();
        if let Some(session) = session.clone()
            && self.unattended.automates(&session)
        {
            let decision = match self.unattended.settings().automate_merge {
                AutomateMerge::Merge => GateDecision::Approved {
                    by: AUTOMATION_APPROVER.into(),
                },
                AutomateMerge::Refuse => GateDecision::Refused {
                    reason: "unattended automation refuses merges \
                             ([conversations] automate_merge = \"refuse\")"
                        .into(),
                },
            };
            info!(task = %task.id, ?decision, "unattended automation decided a merge no turn waited on");
            return (decision, DecidedBy::Policy, Some(session));
        }
        let details = question(task, verification, checks, need);
        let Some(answer) = self
            .park_until_answered(task, session.as_deref(), details)
            .await
        else {
            return (no_approver(), DecidedBy::Policy, None);
        };
        let minutes = self.park_limit.as_secs() / 60;
        let (decision, by) = match answer {
            Some((true, by)) => (GateDecision::Approved { by }, DecidedBy::Human),
            Some((false, _)) => (
                GateDecision::Refused {
                    reason: "the human declined".into(),
                },
                DecidedBy::Human,
            ),
            None => (
                GateDecision::Refused {
                    reason: match session {
                        Some(_) => format!(
                            "no turn in the conversation answered, and no one ran \
                             `koteli-cli task approve`, within {minutes} minutes"
                        ),
                        None => {
                            format!("no one ran `koteli-cli task approve` within {minutes} minutes")
                        }
                    },
                },
                DecidedBy::Unanswered,
            ),
        };
        (decision, by, session)
    }
}

/// The audit record of a gate `decision` on `task`.
fn gate_decision(
    task: &Task,
    decision: &GateDecision,
    by: DecidedBy,
    session: Option<String>,
) -> SecurityDecision {
    let (outcome, reason) = match decision {
        GateDecision::Approved { .. } => (DecisionOutcome::Allowed, ""),
        GateDecision::Refused { reason } => (DecisionOutcome::Denied, reason.as_str()),
    };
    let mut recorded = SecurityDecision::new(
        outcome,
        DecisionPoint::MergeGate,
        by,
        task.id.to_string(),
        DecisionAction::Merge,
    )
    .with_task(task.id)
    .with_reason(reason);
    if let Some(session) = session {
        recorded = recorded.with_session(session);
    }
    recorded
}

#[async_trait]
impl CompletionGate for ChatApprovals {
    async fn decide(
        &self,
        task: &Task,
        verification: &Verification,
        checks: &[ValidationResult],
        need: &ApprovalNeed,
    ) -> GateDecision {
        let (decision, by, session) = self.ask(task, verification, checks, need).await;
        if let Some(events) = &self.events {
            publish_decision(events, gate_decision(task, &decision, by, session)).await;
        }
        decision
    }
}

#[async_trait]
impl HumanAsker for ChatApprovals {
    fn can_ask(&self, task: &Task) -> bool {
        self.asker(task).is_some()
    }

    async fn ask(&self, task: &Task, question: &str) -> HumanReply {
        let Some(asker) = self.asker(task) else {
            return HumanReply::Unanswered;
        };
        let id = format!("{ASK_HUMAN_TOOL}-{}-{}", task.id, question_number());
        if self.unattended.automates(&asker.session) {
            asker
                .turn
                .announce_automated(
                    id,
                    ASK_HUMAN_TOOL,
                    ConfirmationAction::AskAgent(AUTOMATED_QUESTION_REPLY.into()),
                )
                .await;
            return HumanReply::Answered(AUTOMATED_QUESTION_REPLY.into());
        }
        let details = format!("A worker on coding task {} asks: {question}", task.id);
        // WHY the limit around the queue too: a sibling's question or the
        // gate may hold the turn's one prompt, and the worker's wait must
        // stay bounded however long that takes.
        match tokio::time::timeout(
            self.question_limit,
            asker.turn.ask_action(id, ASK_HUMAN_TOOL, details),
        )
        .await
        {
            Ok(Some(ConfirmationAction::AskAgent(text))) if !text.trim().is_empty() => {
                HumanReply::Answered(text)
            }
            Ok(Some(ConfirmationAction::Deny)) => HumanReply::Declined,
            Ok(Some(
                ConfirmationAction::AllowOnce
                | ConfirmationAction::AllowSession
                | ConfirmationAction::AllowDir
                | ConfirmationAction::AskAgent(_),
            )) => HumanReply::Approved,
            Ok(None) | Err(_) => HumanReply::Unanswered,
        }
    }
}

/// A number unique in this daemon, so two questions of one task never share
/// a confirmation id.
fn question_number() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Whether `action` lets the change merge.
fn allows(action: &ConfirmationAction) -> bool {
    matches!(
        action,
        ConfirmationAction::AllowOnce
            | ConfirmationAction::AllowSession
            | ConfirmationAction::AllowDir
    )
}

/// What the human is asked: why the task is high-risk, or the score and
/// factors that put it at or above the human-review line, what the system
/// could not check, and each criterion the reviewer and the implementer
/// still dispute, with both sides' lines.
fn question(
    task: &Task,
    verification: &Verification,
    checks: &[ValidationResult],
    need: &ApprovalNeed,
) -> String {
    let factors: Vec<String> = task
        .brief
        .risk
        .factors
        .iter()
        .map(|factor| format!("{} ({})", factor.target(), factor.label()))
        .collect();
    let mut unchecked = Vec::new();
    if !verification.failed.is_empty() {
        unchecked.push(format!("failed: {}", verification.failed.join(", ")));
    }
    if !verification.skipped.is_empty() {
        unchecked.push(format!("skipped: {}", verification.skipped.join(", ")));
    }
    if unchecked.is_empty() {
        unchecked.push("no check ran".into());
    }
    // WHY quote the dispute: the human arbitrates it, so they need both
    // sides' lines, not only that a check was skipped.
    let disputed: String = checks
        .iter()
        .filter(|check| check.check_name == DISPUTE_CHECK)
        .filter_map(|check| check.message.as_deref())
        .map(|message| format!(" The reviewer and the implementer disagree: {message}."))
        .collect();
    let mut why = Vec::new();
    if need.high_risk {
        why.push(format!("is high-risk ({})", factors.join(", ")));
    }
    if let Some(complexity) = &need.complexity {
        let factors: Vec<String> = complexity.factors.iter().map(ToString::to_string).collect();
        why.push(format!(
            "scores {} ({}: {})",
            complexity.score(),
            complexity.tier.as_str(),
            factors.join(", ")
        ));
    }
    let why = match why.as_slice() {
        [one] => format!("{one} and"),
        parts => format!("{}, and", parts.join(", ")),
    };
    format!(
        "Coding task {} {why} the system verified its change only as {} ({}).\
         {disputed} Merge it anyway? Allowing approves this one merge \
         (approve:unverified-merge); denying discards the change.",
        task.id,
        verification.state,
        unchecked.join("; ")
    )
}

impl ProgressSink {
    /// Ask the turn's human `details`; `None` when no turn listens or the
    /// question expires unanswered.
    async fn ask(&self, id: String, details: String) -> Option<bool> {
        self.ask_action(id, GATE_CONFIRMATION, details)
            .await
            .map(|action| allows(&action))
    }

    /// Ask the turn's human `details` under the confirmation `name`; the
    /// reply as given, or `None` when no turn listens or it expires.
    async fn ask_action(
        &self,
        id: String,
        name: &str,
        details: String,
    ) -> Option<ConfirmationAction> {
        let _one_question = self.asking.lock().await;
        let sender = self.sender().await?;
        let (response, answer) = tokio::sync::oneshot::channel();
        let request = ChatEvent::ConfirmRequest {
            id,
            name: name.into(),
            details,
            response,
        };
        sender.send(request).await.ok()?;
        answer.await.ok()
    }

    /// Tell the turn's clients that automation answered the prompt `id`
    /// (`name`) with `answer`, though nobody was asked.
    ///
    /// WHY: as for an automated tool answer, a client attaching later sees
    /// what automation decided (ADR-0015 Decision 4); the turn's stream
    /// keeps it for the replay. Waits at most [`super::CRITICAL_SEND_LIMIT`]
    /// for room, so a full channel never holds the merge or the worker.
    async fn announce_automated(&self, id: String, name: &str, answer: ConfirmationAction) {
        let Some(sender) = self.sender().await else {
            return;
        };
        let resolved = ChatEvent::PromptResolved {
            id,
            name: name.into(),
            answer: Some(answer),
            by: Some(koteli_protocol::BY_AUTOMATION.to_owned()),
        };
        if tokio::time::timeout(super::CRITICAL_SEND_LIMIT, sender.send(resolved))
            .await
            .is_err()
        {
            tracing::warn!(
                prompt = name,
                "an automated answer was not announced: the turn channel stayed full"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::task_complexity::{Complexity, ComplexityFactor, ModelTier};
    use koteli_core::validation::{ValidationResult, ValidationStatus};
    use koteli_core::verification::assess;
    use tokio::sync::mpsc;

    use super::*;
    use crate::daemon::chat::conversations::ConversationStore;
    use crate::daemon::tasks::{TaskRequest, build_task};

    fn high_risk() -> Task {
        build_task(TaskRequest::new(
            "expire sessions",
            ["src/auth/session.rs"],
            "implement",
        ))
        .unwrap()
    }

    fn partial() -> Verification {
        assess(&[ValidationResult {
            check_name: "TypeCheck".into(),
            status: ValidationStatus::Skipped,
            is_hard: true,
            message: None,
            run: None,
        }])
    }

    #[tokio::test]
    async fn concurrent_delegations_ask_the_turn_one_question_at_a_time() {
        let (turn, mut receiver) = listening().await;
        let first = turn.for_call("a");
        let second = turn.for_call("b");

        let asking = tokio::spawn(async move {
            tokio::join!(
                first.ask("q1".into(), "first".into()),
                second.ask("q2".into(), "second".into())
            )
        });
        let Some(ChatEvent::ConfirmRequest { response, .. }) = receiver.recv().await else {
            panic!("a question is asked");
        };
        // WHY a pause: had the second question not waited, it would be
        // queued by now.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(receiver.try_recv().is_err(), "one question at a time");
        response.send(ConfirmationAction::AllowOnce).unwrap();
        let Some(ChatEvent::ConfirmRequest { response, .. }) = receiver.recv().await else {
            panic!("the second question follows");
        };
        response.send(ConfirmationAction::Deny).unwrap();

        let answers = asking.await.unwrap();
        assert!(matches!(answers, (Some(_), Some(_))), "{answers:?}");
    }

    /// The need of a high-risk change.
    static RISKY: ApprovalNeed = ApprovalNeed {
        high_risk: true,
        complexity: None,
    };

    async fn listening() -> (ProgressSink, mpsc::Receiver<ChatEvent>) {
        let turn = ProgressSink::default();
        let (sender, receiver) = mpsc::channel(4);
        turn.set(sender).await;
        (turn, receiver)
    }

    /// Answer the next confirmation with `action`, or drop its reply when
    /// `None`; returns its name and details.
    async fn answer(
        receiver: &mut mpsc::Receiver<ChatEvent>,
        action: Option<ConfirmationAction>,
    ) -> (String, String) {
        let Some(ChatEvent::ConfirmRequest {
            name,
            details,
            response,
            ..
        }) = receiver.recv().await
        else {
            panic!("the gate asks through the turn");
        };
        if let Some(action) = action {
            let _ = response.send(action);
        }
        (name, details)
    }

    #[tokio::test]
    async fn the_gate_asks_the_delegating_turn_and_an_allow_approves() {
        let approvals = ChatApprovals::default();
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);

        let verification = partial();
        let (decision, (name, details)) = tokio::join!(
            approvals.decide(&task, &verification, &[], &RISKY),
            answer(&mut receiver, Some(ConfirmationAction::AllowOnce))
        );

        assert_eq!(
            decision,
            GateDecision::Approved {
                by: "the human in chat session session-1".into()
            }
        );
        assert_eq!(name, GATE_CONFIRMATION);
        assert!(
            details.contains("src/auth/session.rs (security-sensitive)")
                && details.contains("only as PARTIAL (skipped: TypeCheck)"),
            "{details}"
        );
        assert!(!details.contains("disagree"), "{details}");
    }

    #[tokio::test]
    async fn a_high_scoring_change_is_asked_about_by_its_score_and_factors() {
        let approvals = ChatApprovals::default();
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);
        let verification = partial();
        let need = ApprovalNeed {
            high_risk: false,
            complexity: Some(Complexity {
                thousandths: 850,
                tier: ModelTier::Powerful,
                factors: vec![ComplexityFactor {
                    name: "files",
                    measured: 8,
                    thousandths: 175,
                }],
            }),
        };

        let (_, (_, details)) = tokio::join!(
            approvals.decide(&task, &verification, &[], &need),
            answer(&mut receiver, Some(ConfirmationAction::Deny))
        );

        assert!(
            details.contains(&format!(
                "Coding task {} scores 0.85 (powerful: files 8 (+0.17)) and the system verified \
                 its change only as PARTIAL",
                task.id
            )),
            "{details}"
        );
        assert!(!details.contains("high-risk"), "{details}");

        let both = ApprovalNeed {
            high_risk: true,
            ..need
        };
        let (_, (_, details)) = tokio::join!(
            approvals.decide(&task, &verification, &[], &both),
            answer(&mut receiver, Some(ConfirmationAction::Deny))
        );
        assert!(
            details.contains(
                "(security-sensitive)), scores 0.85 (powerful: files 8 (+0.17)), and the system"
            ),
            "{details}"
        );
    }

    #[tokio::test]
    async fn the_question_quotes_both_sides_of_a_contested_criterion() {
        let approvals = ChatApprovals::default();
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);
        let contested = ValidationResult::skipped(
            DISPUTE_CHECK,
            false,
            "criterion contested: sessions expire — reviewer src/auth/session.rs: `TTL = 0`; \
             implementer src/auth/session.rs: `TTL = 3600` (an hour); a human decides",
        );
        let checks = [contested];
        let verification = assess(&checks);

        let (_, (_, details)) = tokio::join!(
            approvals.decide(&task, &verification, &checks, &RISKY),
            answer(&mut receiver, Some(ConfirmationAction::Deny))
        );

        assert!(
            details.contains(
                "skipped: ReviewDispute). The reviewer and the implementer disagree: criterion \
                 contested: sessions expire — reviewer src/auth/session.rs: `TTL = 0`; \
                 implementer src/auth/session.rs: `TTL = 3600` (an hour); a human decides. \
                 Merge it anyway?"
            ),
            "{details}"
        );
    }

    #[tokio::test]
    async fn a_sub_task_reaches_its_roots_human_and_a_deny_refuses() {
        let approvals = ChatApprovals::default();
        let (turn, mut receiver) = listening().await;
        let root = high_risk();
        let mut child = high_risk();
        child.parent = Some(root.id);
        let _registered = approvals.register(root.id, "session-1", turn);

        let verification = partial();
        let (decision, _) = tokio::join!(
            approvals.decide(&child, &verification, &[], &RISKY),
            answer(&mut receiver, Some(ConfirmationAction::Deny))
        );

        assert_eq!(
            decision,
            GateDecision::Refused {
                reason: "the human declined".into()
            }
        );
    }

    #[tokio::test]
    async fn an_unanswered_question_refuses() {
        let approvals = ChatApprovals::default();
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);

        let verification = partial();
        let (decision, _) = tokio::join!(
            approvals.decide(&task, &verification, &[], &RISKY),
            answer(&mut receiver, None)
        );

        assert_eq!(
            decision,
            GateDecision::Refused {
                reason: "no client answered".into()
            }
        );
    }

    #[tokio::test]
    async fn with_no_registered_human_or_after_the_delegation_the_gate_refuses() {
        let approvals = ChatApprovals::default();
        let task = high_risk();
        let refused = GateDecision::Refused {
            reason: NO_APPROVER.into(),
        };
        assert_eq!(
            approvals.decide(&task, &partial(), &[], &RISKY).await,
            refused
        );

        let (turn, _receiver) = listening().await;
        drop(approvals.register(task.id, "session-1", turn));
        assert_eq!(
            approvals.decide(&task, &partial(), &[], &RISKY).await,
            refused
        );
    }

    /// Approvals that park gates no turn waits on, announcing them in a
    /// stored conversation; with that conversation's id.
    fn parking(limit: Duration) -> (tempfile::TempDir, ChatApprovals, ConversationStore, String) {
        let directory = tempfile::tempdir().unwrap();
        let store = ConversationStore::new(directory.path().join("conversations"));
        let conversation = store.create(None, None).unwrap().conversation_id;
        let approvals = ChatApprovals::default().with_park_limit(limit);
        approvals.install_notices(NoticeBoard::new(
            store.clone(),
            crate::daemon::EventService::new(Arc::new(EventBus::new())),
        ));
        (directory, approvals, store, conversation)
    }

    /// The notices conversation `id` holds.
    fn notices(store: &ConversationStore, id: &str) -> Vec<String> {
        store
            .load(id)
            .unwrap()
            .0
            .messages
            .into_iter()
            .filter(|message| {
                message.source.as_deref() == Some(koteli_protocol::TASK_NOTICE_SOURCE)
            })
            .map(|message| message.content)
            .collect()
    }

    async fn until_parked(approvals: &ChatApprovals, session: &str) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !approvals
                .parked
                .lock()
                .unwrap()
                .get(session)
                .is_some_and(|gates| !gates.is_empty())
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_gate_no_turn_waits_on_is_asked_by_the_conversations_next_turn() {
        let (_dir, approvals, store, conversation) = parking(Duration::from_secs(30));
        let mut task = high_risk();
        task.session = Some(conversation.clone());
        let verification = partial();

        let asking = async {
            until_parked(&approvals, &conversation).await;
            // A turn whose prompt goes unanswered parks it again.
            let (ignored, mut ignored_rx) = listening().await;
            tokio::join!(
                approvals.ask_parked(&conversation, &ignored),
                answer(&mut ignored_rx, None)
            );
            until_parked(&approvals, &conversation).await;
            let (turn, mut receiver) = listening().await;
            let ((), (name, details)) = tokio::join!(
                approvals.ask_parked(&conversation, &turn),
                answer(&mut receiver, Some(ConfirmationAction::AllowOnce))
            );
            (name, details)
        };
        let (decision, (name, details)) =
            tokio::join!(approvals.decide(&task, &verification, &[], &RISKY), asking);

        assert_eq!(
            decision,
            GateDecision::Approved {
                by: format!("the human in chat session {conversation}")
            }
        );
        let told = notices(&store, &conversation);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains(&format!("Task {} waits for your approval", task.id))
                && told[0].contains("Send any message"),
            "{told:?}"
        );
        assert_eq!(name, GATE_CONFIRMATION);
        assert!(details.contains("src/auth/session.rs"), "{details}");
        assert!(
            approvals
                .parked
                .lock()
                .unwrap()
                .get(&conversation)
                .is_none_or(Vec::is_empty)
        );
    }

    #[tokio::test]
    async fn task_approve_answers_a_parked_gate_with_or_without_a_conversation() {
        let (_dir, approvals, store, conversation) = parking(Duration::from_secs(30));
        assert!(!approvals.answer(TaskId::new(), true), "nothing waits");

        let lone = high_risk();
        let answering = async {
            until_parked(&approvals, "").await;
            assert!(approvals.answer(lone.id, true));
        };
        let verification = partial();
        let (approved, ()) = tokio::join!(
            approvals.decide(&lone, &verification, &[], &RISKY),
            answering
        );
        assert_eq!(
            approved,
            GateDecision::Approved {
                by: "the human using koteli-cli task approve".into()
            }
        );
        assert!(!approvals.answer(lone.id, true), "answered once");

        let mut owned = high_risk();
        owned.session = Some(conversation.clone());
        let denying = async {
            until_parked(&approvals, &conversation).await;
            assert!(approvals.answer(owned.id, false));
        };
        let (denied, ()) = tokio::join!(
            approvals.decide(&owned, &verification, &[], &RISKY),
            denying
        );
        assert_eq!(
            denied,
            GateDecision::Refused {
                reason: "the human declined".into()
            }
        );
        let told = notices(&store, &conversation);
        assert!(
            told[0].contains(&format!("koteli-cli task approve {}", owned.id)),
            "{told:?}"
        );
    }

    #[tokio::test]
    async fn a_parked_gate_refuses_when_denied_or_when_no_turn_comes_in_time() {
        let (_dir, approvals, _store, conversation) = parking(Duration::from_secs(30));
        let mut task = high_risk();
        task.session = Some(conversation.clone());
        let denying = async {
            until_parked(&approvals, &conversation).await;
            let (turn, mut receiver) = listening().await;
            tokio::join!(
                approvals.ask_parked(&conversation, &turn),
                answer(&mut receiver, Some(ConfirmationAction::Deny))
            );
        };
        let verification = partial();
        let (denied, ()) =
            tokio::join!(approvals.decide(&task, &verification, &[], &RISKY), denying);
        assert_eq!(
            denied,
            GateDecision::Refused {
                reason: "the human declined".into()
            }
        );

        let (_dir, approvals, _store, conversation) = parking(Duration::from_millis(50));
        let mut task = high_risk();
        task.session = Some(conversation.clone());
        let unanswered = approvals.decide(&task, &partial(), &[], &RISKY).await;
        assert_eq!(
            unanswered,
            GateDecision::Refused {
                reason: "no turn in the conversation answered, and no one ran \
                         `koteli-cli task approve`, within 0 minutes"
                    .into()
            }
        );
        assert!(
            approvals
                .parked
                .lock()
                .unwrap()
                .get(&conversation)
                .is_none_or(Vec::is_empty),
            "a gate that stopped waiting is not asked"
        );
    }

    #[tokio::test]
    async fn a_workers_question_reaches_its_roots_human_and_each_reply_maps_to_one_kind() {
        let cases = [
            (
                Some(ConfirmationAction::AskAgent("use seconds".into())),
                HumanReply::Answered("use seconds".into()),
            ),
            (
                Some(ConfirmationAction::AskAgent("  ".into())),
                HumanReply::Approved,
            ),
            (Some(ConfirmationAction::AllowOnce), HumanReply::Approved),
            (Some(ConfirmationAction::Deny), HumanReply::Declined),
            (None, HumanReply::Unanswered),
        ];
        for (action, expected) in cases {
            let approvals = ChatApprovals::default();
            let (turn, mut receiver) = listening().await;
            let root = high_risk();
            let mut child = high_risk();
            child.parent = Some(root.id);
            let _registered = approvals.register(root.id, "session-1", turn);
            assert!(approvals.can_ask(&child));

            let (reply, (name, details)) = tokio::join!(
                HumanAsker::ask(&approvals, &child, "seconds or milliseconds?"),
                answer(&mut receiver, action)
            );

            assert_eq!(reply, expected);
            assert_eq!(name, ASK_HUMAN_TOOL);
            assert!(details.contains("seconds or milliseconds?"), "{details}");
            assert!(details.contains(&child.id.to_string()), "{details}");
        }
    }

    #[tokio::test]
    async fn a_question_nobody_answers_ends_unanswered_at_the_limit() {
        let approvals = ChatApprovals::default().with_question_limit(Duration::from_millis(50));
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);

        let started = std::time::Instant::now();
        let reply = HumanAsker::ask(&approvals, &task, "which?").await;

        assert_eq!(reply, HumanReply::Unanswered);
        assert!(started.elapsed() >= Duration::from_millis(50));
        // WHY held: the prompt is still open, as for a human who looked away.
        assert!(receiver.try_recv().is_ok(), "the question was asked");
    }

    /// The table of what `automate` decides, unasked: the merge by
    /// `automate_merge`, recorded as `policy`; a worker's question by the
    /// fixed reply. A `wait` conversation is still asked.
    #[tokio::test]
    async fn in_automate_mode_the_gate_and_questions_are_decided_unasked() {
        use crate::daemon::chat::unattended::{
            AUTOMATED_QUESTION_REPLY, AutomateMerge, ConversationSettings, Unattended,
        };
        use koteli_protocol::UnattendedMode;

        for merge in [AutomateMerge::Merge, AutomateMerge::Refuse] {
            let bus = Arc::new(EventBus::new());
            let unattended = Unattended::new(ConversationSettings {
                automate_merge: merge,
                ..ConversationSettings::default()
            });
            let approvals = ChatApprovals::default()
                .with_events(bus.clone())
                .with_unattended(unattended.clone());
            let _automated = unattended.register("session-1", UnattendedMode::Automate);
            let (turn, mut receiver) = listening().await;
            let task = high_risk();
            let _registered = approvals.register(task.id, "session-1", turn);

            // WHY bounded: asking a human here would wait for an answer that
            // never comes; failing fast says so.
            let unasked = Duration::from_secs(5);
            let decision =
                tokio::time::timeout(unasked, approvals.decide(&task, &partial(), &[], &RISKY))
                    .await
                    .expect("the gate decides without asking");
            let reply = tokio::time::timeout(unasked, HumanAsker::ask(&approvals, &task, "which?"))
                .await
                .expect("the question is answered without asking");

            // Nobody was asked; each answer was announced as automation's.
            let mut announced = Vec::new();
            while let Ok(event) = receiver.try_recv() {
                match event {
                    ChatEvent::PromptResolved {
                        id,
                        name,
                        answer,
                        by,
                    } => {
                        assert_eq!(by.as_deref(), Some(koteli_protocol::BY_AUTOMATION));
                        assert!(id.starts_with(&name), "{id}");
                        announced.push((name, answer));
                    }
                    other => panic!("{merge:?}: nobody is asked, got {other:?}"),
                }
            }
            let gate_answer = match merge {
                AutomateMerge::Merge => ConfirmationAction::AllowOnce,
                AutomateMerge::Refuse => ConfirmationAction::Deny,
            };
            // WHY Debug: `ConfirmationAction` has no `PartialEq`.
            assert_eq!(
                format!("{announced:?}"),
                format!(
                    "{:?}",
                    [
                        (GATE_CONFIRMATION.to_owned(), Some(gate_answer)),
                        (
                            ASK_HUMAN_TOOL.to_owned(),
                            Some(ConfirmationAction::AskAgent(
                                AUTOMATED_QUESTION_REPLY.into()
                            ))
                        ),
                    ]
                ),
                "{merge:?}"
            );
            assert_eq!(reply, HumanReply::Answered(AUTOMATED_QUESTION_REPLY.into()));
            match merge {
                AutomateMerge::Merge => assert!(
                    matches!(&decision, GateDecision::Approved { by } if by == AUTOMATION_APPROVER),
                    "{decision:?}"
                ),
                AutomateMerge::Refuse => assert!(
                    matches!(&decision, GateDecision::Refused { reason } if reason.contains("automate_merge")),
                    "{decision:?}"
                ),
            }
            let recorded: Vec<_> = bus
                .events_for_task(task.id)
                .await
                .into_iter()
                .filter_map(|record| match record.event {
                    koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                    _ => None,
                })
                .collect();
            assert_eq!(recorded.len(), 1, "{recorded:?}");
            assert_eq!(recorded[0].by, DecidedBy::Policy);
            assert_eq!(recorded[0].session.as_deref(), Some("session-1"));
        }

        // A conversation in `wait` mode is asked as before.
        let unattended = Unattended::default();
        let approvals = ChatApprovals::default().with_unattended(unattended.clone());
        let _waiting = unattended.register("session-1", UnattendedMode::Wait);
        let (turn, mut receiver) = listening().await;
        let task = high_risk();
        let _registered = approvals.register(task.id, "session-1", turn);
        let verification = partial();
        let (_, (_, details)) = tokio::join!(
            approvals.decide(&task, &verification, &[], &RISKY),
            answer(&mut receiver, Some(ConfirmationAction::Deny))
        );
        assert!(!details.is_empty(), "the human was asked");
    }

    #[test]
    fn a_worker_question_waits_as_long_as_its_prompt_can() {
        use crate::daemon::chat::unattended::{ConversationSettings, Unattended};
        let approvals =
            ChatApprovals::default().with_unattended(Unattended::new(ConversationSettings {
                unattended_wait: Duration::from_secs(3_600),
                ..ConversationSettings::default()
            }));
        assert_eq!(approvals.question_limit, Duration::from_secs(3_600 + 300));
    }

    #[tokio::test]
    async fn with_no_registered_human_a_worker_cannot_ask() {
        let approvals = ChatApprovals::default();
        let task = high_risk();
        assert!(!approvals.can_ask(&task));
        assert_eq!(
            HumanAsker::ask(&approvals, &task, "which?").await,
            HumanReply::Unanswered
        );

        let (turn, _receiver) = listening().await;
        drop(approvals.register(task.id, "session-1", turn));
        assert!(
            !approvals.can_ask(&task),
            "not after the delegation returns"
        );
    }

    #[tokio::test]
    async fn every_gate_decision_is_recorded_with_who_made_it() {
        let bus = Arc::new(EventBus::new());
        let approvals = ChatApprovals::default().with_events(bus.clone());
        let mut tasks = Vec::new();
        for answer_with in [
            Some(ConfirmationAction::AllowOnce),
            Some(ConfirmationAction::Deny),
            None,
        ] {
            let (turn, mut receiver) = listening().await;
            let task = high_risk();
            let _registered = approvals.register(task.id, "session-1", turn);
            let verification = partial();
            tokio::join!(
                approvals.decide(&task, &verification, &[], &RISKY),
                answer(&mut receiver, answer_with)
            );
            tasks.push(task);
        }
        let unregistered = high_risk();
        approvals
            .decide(&unregistered, &partial(), &[], &RISKY)
            .await;
        tasks.push(unregistered);

        let mut recorded = Vec::new();
        for task in &tasks {
            let decisions: Vec<_> = bus
                .events_for_task(task.id)
                .await
                .into_iter()
                .filter_map(|record| match record.event {
                    koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                    _ => None,
                })
                .collect();
            assert_eq!(decisions.len(), 1, "{decisions:?}");
            let decision = &decisions[0];
            assert_eq!(decision.point, DecisionPoint::MergeGate);
            assert_eq!(decision.action, DecisionAction::Merge);
            recorded.push((
                decision.outcome,
                decision.by,
                decision.reason.clone(),
                decision.session.clone(),
            ));
        }
        let asked = Some("session-1".to_string());
        assert_eq!(
            recorded,
            [
                (
                    DecisionOutcome::Allowed,
                    DecidedBy::Human,
                    String::new(),
                    asked.clone()
                ),
                (
                    DecisionOutcome::Denied,
                    DecidedBy::Human,
                    "the human declined".into(),
                    asked.clone()
                ),
                (
                    DecisionOutcome::Denied,
                    DecidedBy::Unanswered,
                    "no client answered".into(),
                    asked
                ),
                (
                    DecisionOutcome::Denied,
                    DecidedBy::Policy,
                    NO_APPROVER.into(),
                    None
                ),
            ]
        );
    }
}
