//! Records security decisions on the event bus, where the durable journal
//! keeps them as the audit trail (`docs/core/security-model.md`).
//!
//! WHY observational: a decision is made before it is recorded, and a
//! failed publish is logged, never turned into a different decision.

use std::sync::Arc;

use koteli_shared::event::{Event, SecurityDecision};
use koteli_shared::id::{AgentId, TaskId};
use tracing::warn;

use crate::event::EventBus;

/// Publishes the decisions of one decision point, filling in the task and
/// agent it serves when a decision does not name them.
#[derive(Clone)]
pub struct DecisionRecorder {
    bus: Arc<EventBus>,
    task_id: Option<TaskId>,
    agent: Option<AgentId>,
    session: Option<String>,
}

impl DecisionRecorder {
    pub fn new(bus: Arc<EventBus>) -> Self {
        Self {
            bus,
            task_id: None,
            agent: None,
            session: None,
        }
    }

    /// Decisions without a task are about `task_id`.
    pub fn for_task(mut self, task_id: TaskId) -> Self {
        self.task_id = Some(task_id);
        self
    }

    /// Decisions without an agent are about `agent`.
    pub fn for_agent(mut self, agent: AgentId) -> Self {
        self.agent = Some(agent);
        self
    }

    /// Decisions without a chat session are about `session`, the
    /// conversation a chat turn belongs to.
    pub fn for_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    pub async fn record(&self, mut decision: SecurityDecision) {
        decision.task_id = decision.task_id.or(self.task_id);
        decision.agent = decision.agent.or(self.agent);
        decision.session = decision.session.or_else(|| self.session.clone());
        publish_decision(&self.bus, decision).await;
    }
}

/// Publish `decision` on `bus`, logging a failure.
pub async fn publish_decision(bus: &EventBus, decision: SecurityDecision) {
    let agent = decision.agent;
    let point = decision.point.as_str();
    if let Err(error) = bus
        .publish(Event::SecurityDecision(decision), agent, None, None)
        .await
    {
        warn!(%point, %error, "could not record a security decision");
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::{DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint};

    use super::*;

    fn denied_write(path: &str) -> SecurityDecision {
        SecurityDecision::new(
            DecisionOutcome::Denied,
            DecisionPoint::Capability,
            DecidedBy::Policy,
            path,
            DecisionAction::Write,
        )
    }

    #[tokio::test]
    async fn a_recorded_decision_names_the_recorders_task_and_agent() {
        let bus = Arc::new(EventBus::new());
        let task = TaskId::new();
        let agent = AgentId::new();
        let recorder = DecisionRecorder::new(bus.clone())
            .for_task(task)
            .for_agent(agent);

        recorder.record(denied_write("src/other.rs")).await;

        let records = bus.events_for_task(task).await;
        assert_eq!(records.len(), 1, "one record for the task");
        assert_eq!(records[0].agent_id, Some(agent));
        let Event::SecurityDecision(decision) = &records[0].event else {
            panic!("expected a security decision, got {:?}", records[0].event);
        };
        assert_eq!(decision.task_id, Some(task));
        assert_eq!(decision.agent, Some(agent));
        assert_eq!(decision.subject, "src/other.rs");
    }

    #[tokio::test]
    async fn a_recorded_decision_names_the_recorders_session_unless_it_has_one() {
        let bus = Arc::new(EventBus::new());
        let recorder = DecisionRecorder::new(bus.clone()).for_session("conv-1");
        let mut subscription = bus.subscribe(crate::event::EventFilter::All);

        recorder.record(denied_write("a.rs")).await;
        recorder
            .record(denied_write("b.rs").with_session("conv-2"))
            .await;

        let mut sessions = Vec::new();
        for _ in 0..2 {
            let event = subscription.recv().await.unwrap();
            let Event::SecurityDecision(decision) = event else {
                panic!("expected a security decision, got {event:?}");
            };
            sessions.push(decision.session);
        }
        assert_eq!(
            sessions,
            vec![Some("conv-1".to_owned()), Some("conv-2".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_decision_keeps_the_task_it_already_names() {
        let bus = Arc::new(EventBus::new());
        let own = TaskId::new();
        let recorder = DecisionRecorder::new(bus.clone()).for_task(TaskId::new());

        recorder.record(denied_write("a.rs").with_task(own)).await;

        assert_eq!(bus.events_for_task(own).await.len(), 1);
    }

    #[test]
    fn a_long_reason_is_cut_and_the_line_reads_in_order() {
        let decision = denied_write("a.rs").with_reason("x".repeat(600));
        assert_eq!(
            decision.reason.chars().count(),
            513,
            "512 kept plus the ellipsis"
        );

        let line = denied_write("a.rs").with_reason("outside grant").summary();
        assert_eq!(
            line,
            "denied capability by policy: write a.rs — outside grant"
        );
    }
}
