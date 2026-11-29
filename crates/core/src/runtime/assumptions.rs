//! Revalidating running attempts' assumptions when the world changes
//! (I-077 S3, [design] decisions 4 and 5).
//!
//! [design]: ../../../../docs/semantic/cognitive-state.md

use chrono::Utc;
use koteli_shared::event::{Event, FileChange, InvalidatedAssumption};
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
    // WHY before invalidating: a definition renamed or moved with its
    // block unchanged did not change what the worker relied on (I-080 S3).
    let mut renamed = Vec::new();
    for assumption in tally.snapshot().into_iter().filter(|assumption| {
        assumption.state == AssumptionState::Open
            && assumption.from_step.is_none()
            && !table.entities.contains_key(&assumption.entity)
    }) {
        let Some(new_id) = world.renamed(&assumption.entity).await else {
            continue;
        };
        let Some(record) = table.entities.get(&new_id) else {
            continue;
        };
        if let Some(moved) = tally.follow(&assumption.entity, &new_id, record.version) {
            info!(task = %to.task_id, assumption = %moved.id, from = %assumption.entity, to = %new_id, "an assumption followed its renamed definition");
            renamed.push(koteli_shared::event::RenamedAssumption {
                id: moved.id,
                from: assumption.entity,
                to: new_id,
                statement: moved.statement,
            });
        }
    }
    if !renamed.is_empty()
        && let Err(error) = to.mailbox.try_send(Message::AssumptionsRenamed(renamed))
    {
        warn!(task = %to.task_id, agent = %to.agent_id, "rename notice not delivered: {error}");
    }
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
        // WHY no notice for a step's: the worker cannot restate or
        // withdraw it; the commit check names it instead (I-078 S3).
        if assumption.from_step.is_none() {
            notices.push(InvalidatedAssumption {
                id: assumption.id,
                entity: assumption.entity,
                statement: assumption.statement,
                world_version: invalidated_at,
                by: made_by,
            });
        }
    }
    if let Err(error) = world.record_edges(edges).await {
        warn!(task = %to.task_id, %error, "invalidated_by edges not recorded");
    }
    if notices.is_empty() {
        return;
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

/// The project-relative path an entity id names: `src/a.rs` for
/// `rust:src/a.rs::f#function` or `file:src/a.rs`.
fn entity_path(entity: &str) -> &str {
    let rest = entity
        .strip_prefix("rust:")
        .or_else(|| entity.strip_prefix("file:"))
        .unwrap_or(entity);
    rest.split("::").next().unwrap_or(rest)
}

/// Whether `targets` (a task's writable paths, `/`-separated) cover `path`.
fn covers(targets: &[String], path: &str) -> bool {
    targets.iter().any(|target| {
        target == path || (target.ends_with('/') && path.starts_with(target.as_str()))
    })
}

fn writable(task: &koteli_shared::task::Task) -> Vec<String> {
    task.writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

impl Runtime {
    /// Roll what staged step `step_id` assumed up to its parent's running
    /// attempt (I-078 decision 5): its own assumptions about files it did
    /// not change, and what its own steps rolled up to it.
    ///
    /// WHY not inherited ones: its parent already holds them. WHY not
    /// about its own files: its change is what the parent lands.
    pub(super) async fn roll_up_assumptions(&self, step_id: TaskId) {
        let Some(step) = self.tasks.read().await.get(&step_id).cloned() else {
            return;
        };
        let Some(parent) = step.parent else {
            return;
        };
        let targets = writable(&step);
        let assumed: Vec<crate::assumption::Assumption> = self
            .task_timing
            .read()
            .await
            .get(&step_id)
            .and_then(|timing| timing.attempts.last())
            .map(|attempt| attempt.assumptions.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|assumption| {
                assumption.state != AssumptionState::Withdrawn
                    && assumption.from_task.is_none()
                    && (assumption.from_step.is_some()
                        || !covers(&targets, entity_path(&assumption.entity)))
            })
            .collect();
        if assumed.is_empty() {
            return;
        }
        let Some(tally) = self.live_assumptions.read().await.get(&parent).cloned() else {
            warn!(task = %parent, step = %step_id, "a step's assumptions not rolled up: its parent has no running attempt");
            return;
        };
        info!(
            task = %parent,
            step = %step_id,
            assumptions = ?assumed.iter().map(|a| &a.id).collect::<Vec<_>>(),
            "a staged step's assumptions rolled up to its parent"
        );
        tally.roll_up(step_id, assumed);
    }

    /// Mark each open assumption `task_id`'s attempt rolled up from a step
    /// invalidated when another step's staged change in `changes` rewrote
    /// its definition (I-078 decision 5); record `invalidated_by
    /// task:<that step>`, publish it for `task_id`, and keep the marks on the
    /// attempt's record. The assumptions with the marks.
    ///
    /// WHY here: a staged change is in no world version until this task
    /// commits it, so only the combined change shows it.
    pub(super) async fn invalidate_by_staged(
        &self,
        task_id: TaskId,
        agent_id: AgentId,
        changes: &[FileChange],
        mut assumptions: Vec<crate::assumption::Assumption>,
    ) -> Vec<crate::assumption::Assumption> {
        let Some(world) = &self.assumption_world else {
            return assumptions;
        };
        if !assumptions.iter().any(|assumption| {
            assumption.from_step.is_some() && assumption.state == AssumptionState::Open
        }) {
            return assumptions;
        }
        let (now, table) = match world.entities_now().await {
            Ok(found) => found,
            Err(error) => {
                warn!(task = %task_id, %error, "staged changes not compared with assumptions: the world could not be read");
                return assumptions;
            }
        };
        // Which descendant of `task_id` changes each path, other than the
        // step that assumed.
        let descendants: Vec<(TaskId, Vec<String>)> = {
            let tasks = self.tasks.read().await;
            tasks
                .values()
                .filter(|task| {
                    let mut parent = task.parent;
                    while let Some(id) = parent {
                        if id == task_id {
                            return true;
                        }
                        parent = tasks.get(&id).and_then(|task| task.parent);
                    }
                    false
                })
                .map(|task| (task.id, writable(task)))
                .collect()
        };
        let at = Utc::now();
        let mut edges = Vec::new();
        for assumption in assumptions.iter_mut().filter(|assumption| {
            assumption.from_step.is_some() && assumption.state == AssumptionState::Open
        }) {
            let path = entity_path(&assumption.entity);
            let Some(change) = changes.iter().find(|change| change.path == path) else {
                continue;
            };
            let Some(sibling) = descendants
                .iter()
                .filter(|(id, targets)| Some(*id) != assumption.from_step && covers(targets, path))
                // WHY the narrowest: a Domain Lead covers its steps' files.
                .min_by_key(|(_, targets)| targets.len())
                .map(|(id, _)| *id)
            else {
                continue;
            };
            let blocks = world.blocks_in(path, &change.new_content).await;
            let now_hash = blocks
                .iter()
                .find(|(id, _)| *id == assumption.entity)
                .map(|(_, hash)| hash);
            let was = table
                .entities
                .get(&assumption.entity)
                .map(|record| &record.hash);
            if now_hash.is_some() && now_hash == was {
                continue;
            }
            let by = format!("task {sibling}'s staged change");
            info!(task = %task_id, assumption = %assumption.id, entity = %assumption.entity, %by, "a step's staged change invalidated another step's assumption");
            assumption.state = AssumptionState::Invalidated {
                invalidated_at: now,
                by: Some(by.clone()),
            };
            edges.push(crate::assumption::invalidation_by_task_edge(
                assumption, sibling, at,
            ));
            self.publish_event(
                Event::TaskAssumptionInvalidated {
                    task_id,
                    agent_id,
                    assumption: assumption.id.clone(),
                    entity: assumption.entity.clone(),
                    world_version: now,
                    by: Some(by),
                },
                Some(agent_id),
                None,
            )
            .await;
        }
        if edges.is_empty() {
            return assumptions;
        }
        if let Err(error) = world.record_edges(edges).await {
            warn!(task = %task_id, %error, "invalidated_by edges not recorded");
        }
        if let Some(attempt) = self
            .task_timing
            .write()
            .await
            .get_mut(&task_id)
            .and_then(|timing| timing.attempts.last_mut())
        {
            attempt.assumptions = assumptions.clone();
        }
        assumptions
    }
}
