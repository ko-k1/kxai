//! Revalidating running attempts' assumptions when the world changes
//! (I-077 S3, [design] decisions 4 and 5).
//!
//! [design]: ../../../../docs/semantic/cognitive-state.md

use chrono::Utc;
use koteli_shared::event::{Event, InvalidatedAssumption};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::Message;
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::Runtime;
use super::outcome::StaleBy;
use crate::assumption::{AssumptionState, AssumptionTally, AssumptionWorld, invalidation_edge};
use crate::event::EventBus;

/// Where one attempt's invalidations go: its task, its agent, the agent's
/// mailbox, and the bus.
pub(super) struct Recipient<'a> {
    pub task_id: TaskId,
    pub agent_id: AgentId,
    pub mailbox: &'a mpsc::Sender<Message>,
    pub bus: &'a EventBus,
}

/// Mark each open assumption in `tally` whose entity the world changed
/// since it was stated; record its `invalidated_by` edge, publish
/// [`Event::TaskAssumptionInvalidated`], and tell the worker before its
/// next turn. `by` names who made the newest world version, when the
/// caller knows (a commit just landed); any other version's maker is looked
/// up in the world.
pub(super) async fn revalidate(
    world: &dyn AssumptionWorld,
    tally: &AssumptionTally,
    by: Option<&str>,
    to: Recipient<'_>,
) {
    if tally.is_empty() {
        return;
    }
    let (now, table) = match world.entities_now().await {
        Ok(found) => found,
        Err(error) => {
            // WHY on: the commit precondition compares versions again, so a
            // missed notice still refuses the commit.
            warn!(task = %to.task_id, %error, "assumptions not revalidated: the world could not be read");
            return;
        }
    };
    let marked = tally.invalidate_changed(&table, now);
    if marked.is_empty() {
        return;
    }
    let at = Utc::now();
    let mut edges = Vec::new();
    let mut notices = Vec::new();
    for assumption in marked {
        let AssumptionState::Invalidated { invalidated_at, .. } = assumption.state else {
            continue;
        };
        let made_by = match by {
            Some(by) if invalidated_at == now => Some(by.to_owned()),
            _ => world.made_by(invalidated_at).await,
        };
        if let Some(made_by) = &made_by {
            tally.attribute(&assumption.id, invalidated_at, made_by.clone());
        }
        info!(
            task = %to.task_id,
            assumption = %assumption.id,
            entity = %assumption.entity,
            world_version = invalidated_at,
            by = made_by.as_deref().unwrap_or("unknown"),
            "a change to the world invalidated an assumption"
        );
        edges.push(invalidation_edge(&assumption, invalidated_at, at));
        if let Err(error) = to
            .bus
            .publish(
                Event::TaskAssumptionInvalidated {
                    task_id: to.task_id,
                    agent_id: to.agent_id,
                    assumption: assumption.id.clone(),
                    entity: assumption.entity.clone(),
                    world_version: invalidated_at,
                    by: made_by.clone(),
                },
                Some(to.agent_id),
                None,
                None,
            )
            .await
        {
            warn!(task = %to.task_id, %error, "assumption invalidation not published");
        }
        notices.push(InvalidatedAssumption {
            id: assumption.id,
            entity: assumption.entity,
            statement: assumption.statement,
            world_version: invalidated_at,
            by: made_by,
        });
    }
    if let Err(error) = world.record_invalidations(edges).await {
        warn!(task = %to.task_id, %error, "invalidated_by edges not recorded");
    }
    if let Err(error) = to
        .mailbox
        .try_send(Message::AssumptionsInvalidated(notices))
    {
        warn!(task = %to.task_id, agent = %to.agent_id, "assumption notice not delivered: {error}");
    }
}

impl Runtime {
    /// After `by`'s commit landed: revalidate the assumptions of every
    /// other task's running attempt.
    ///
    /// WHY not the committing task's: its attempt ended, and its commit
    /// checked its assumptions under the commit lock.
    pub(super) async fn revalidate_assumptions(&self, by: &StaleBy) {
        let Some(world) = &self.assumption_world else {
            return;
        };
        let by_label = by.to_string();
        let tallies: Vec<(TaskId, AssumptionTally)> = self
            .live_assumptions
            .read()
            .await
            .iter()
            .filter(|(task_id, _)| !matches!(by, StaleBy::Task(by_task) if by_task == *task_id))
            .map(|(task_id, tally)| (*task_id, tally.clone()))
            .collect();
        for (task_id, tally) in tallies {
            let Some(agent_id) = self
                .running_agents
                .read()
                .await
                .iter()
                .find(|(_, running)| **running == task_id)
                .map(|(agent_id, _)| *agent_id)
            else {
                continue;
            };
            let Some(mailbox) = self.agent_mailboxes.read().await.get(&agent_id).cloned() else {
                continue;
            };
            revalidate(
                world.as_ref(),
                &tally,
                Some(&by_label),
                Recipient {
                    task_id,
                    agent_id,
                    mailbox: &mailbox,
                    bus: &self.event_bus,
                },
            )
            .await;
        }
    }
}
