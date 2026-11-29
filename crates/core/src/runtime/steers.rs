//! A human's steers kept with the attempt they changed, as causes (I-079
//! S3, [design] decision 3).
//!
//! [design]: ../../../../docs/semantic/causal-graph.md

use chrono::Utc;
use koteli_shared::context::truncate_chars;
use koteli_shared::id::AgentId;
use koteli_shared::message::{AgentSteer, Message};
use tracing::{info, warn};

use super::Runtime;
use super::timing::{MAX_STEER_CHARS, MAX_STEERS, SteerRecord, TaskTiming};
use crate::world::{CausalEdge, CausalKind};

/// The action and words `message` keeps, when it is a steer that changes
/// the course: `Release` and `Approve` let the attempt go on and are not.
fn kept(message: &Message) -> Option<(&'static str, Option<String>)> {
    let Message::Steer(steer) = message else {
        return None;
    };
    match steer {
        AgentSteer::Interrupt => Some(("interrupt", None)),
        AgentSteer::TakeControl => Some(("take_control", None)),
        AgentSteer::Ask { text } => Some(("ask", Some(text.clone()))),
        AgentSteer::Deny { reason, .. } => Some(("deny", reason.clone())),
        AgentSteer::Release | AgentSteer::Approve { .. } => None,
    }
}

impl Runtime {
    /// Keep `message`, delivered to `agent_id`, with its task's running
    /// attempt when it changes the attempt's course, and record
    /// `attempt:<task>/<n>` `interrupted_by` `steer:<task>/<n>/<k>`.
    ///
    /// WHY after delivery: a steer the mailbox refused changed nothing.
    pub(super) async fn record_steer(&self, agent_id: AgentId, message: &Message) {
        let Some((action, text)) = kept(message) else {
            return;
        };
        let Some(task_id) = self.running_agents.read().await.get(&agent_id).copied() else {
            return;
        };
        let (attempt, k) = {
            let mut timing = self.task_timing.write().await;
            let Some(timing) = timing.get_mut(&task_id) else {
                return;
            };
            let attempt = timing.attempts.len();
            let Some(running) = timing_running(timing) else {
                return;
            };
            if running.steers.len() >= MAX_STEERS {
                warn!(task = %task_id, "a steer was not kept: the attempt keeps {MAX_STEERS}");
                return;
            }
            running.steers.push(SteerRecord {
                action: action.to_owned(),
                text: text.map(|text| truncate_chars(text.trim(), MAX_STEER_CHARS)),
                at: Utc::now(),
            });
            (attempt, running.steers.len())
        };
        info!(task = %task_id, attempt, action, "a human steer changed the attempt's course");
        let Some(world) = &self.assumption_world else {
            return;
        };
        let edge = CausalEdge::new(
            format!("attempt:{task_id}/{attempt}"),
            CausalKind::InterruptedBy,
            format!("steer:{task_id}/{attempt}/{k}"),
            Utc::now(),
        );
        if let Err(error) = world.record_edges(vec![edge]).await {
            warn!(task = %task_id, %error, "an interrupted_by edge was not recorded");
        }
    }
}

fn timing_running(timing: &mut TaskTiming) -> Option<&mut super::timing::AttemptTiming> {
    TaskTiming::running(timing)
}
