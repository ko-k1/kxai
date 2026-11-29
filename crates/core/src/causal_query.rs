//! "Why is this the way it is": a bounded walk back through the world's
//! causes (I-079, [design]).
//!
//! The walk joins what the world keeps in four places: the causal edges,
//! the world versions (which entities each changed, and who made it), the
//! evidence, and the task records. It follows typed steps only, in a fixed
//! order, so the answer reads as a chain, not a graph dump:
//!
//! - an entity → the world versions that changed it, newest first;
//! - a version → who made it (a task, a chat turn, an edit outside koteli),
//!   and the assumptions it invalidated;
//! - a task → its evidence, its retries and what triggered them, the
//!   assumptions its staged change invalidated, and its parent.
//!
//! [design]: ../../../docs/semantic/causal-graph.md

use std::collections::{HashMap, HashSet};

use koteli_shared::id::TaskId;

use crate::assumption::Assumption;
use crate::world::{CausalEdge, CausalKind, Evidence, EvidenceOutcome, WorldVersion};

/// The depth a query walks when the caller names none.
pub const DEFAULT_DEPTH: usize = 3;
/// The deepest a query walks.
pub const MAX_DEPTH: usize = 5;
/// The most versions shown per entity.
pub const MAX_VERSIONS: usize = 8;
/// The most nodes an answer holds.
pub const MAX_NODES: usize = 60;
/// The most rename links a query follows back (I-080 decision 2).
pub const MAX_RENAMES: usize = 10;

/// The commit id an observed outside edit records (`koteli_application::world::OUTSIDE_COMMIT`).
const OUTSIDE_COMMIT: &str = "outside";

/// What the query needs of a task.
#[derive(Debug, Clone, Default)]
pub struct TaskFacts {
    /// Its description's first line.
    pub label: String,
    /// `Merged`, `Failed`, …
    pub state: String,
    pub parent: Option<TaskId>,
    /// Every assumption its attempts held, for naming one an edge points at.
    pub assumptions: Vec<Assumption>,
    /// Each steer that changed an attempt's course, by its node id
    /// (`steer:<task>/<attempt>/<k>`), with its label (I-079 S3).
    pub steers: Vec<(String, String)>,
}

/// Where a query starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhyTarget {
    /// One entity or a file's entities, named `label`.
    Entities {
        label: String,
        ids: Vec<String>,
    },
    Task(TaskId),
}

/// One node of the answer, in walk order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhyNode {
    /// `entity:…`, `world:<v>`, `task:<id>`, `chat:<session>`, `outside`,
    /// `evidence:<id>`, `attempt:<task>/<n>`, `assumption:<id>`,
    /// `steer:<task>/<n>/<k>`.
    pub id: String,
    /// `entity`, `version`, `task`, `chat`, `outside`, `evidence`,
    /// `attempt`, `assumption`, or `steer`.
    pub kind: &'static str,
    pub label: String,
    /// 0 for the target.
    pub depth: usize,
    /// How it was reached from the node before it at `depth - 1`: an edge
    /// kind as `causal.jsonl` names it, or `changed_in`, `made_by`,
    /// `retried_in`, `split_from`, `renamed_from`, and `recorded_as` for the
    /// links the world keeps elsewhere (`world.jsonl`, attempt ids, task
    /// records, evidence items).
    pub via: Option<&'static str>,
}

/// The answer: its nodes in walk order, the edges between them, and what
/// a bound cut.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WhyGraph {
    pub nodes: Vec<WhyNode>,
    /// `(from, kind, to)` as walked.
    pub edges: Vec<(String, &'static str, String)>,
    /// What a bound left out, one line each (`4 older versions of …`).
    pub cut: Vec<String>,
}

/// The stores a query reads.
pub struct WhyInputs<'a> {
    /// Oldest first.
    pub versions: &'a [WorldVersion],
    pub edges: &'a [CausalEdge],
    pub evidence: &'a [Evidence],
    pub tasks: &'a HashMap<TaskId, TaskFacts>,
}

/// `kind` as `causal.jsonl` names it.
pub fn edge_name(kind: CausalKind) -> &'static str {
    match kind {
        CausalKind::CausedBy => "caused_by",
        CausalKind::VerifiedBy => "verified_by",
        CausalKind::TriggeredBy => "triggered_by",
        CausalKind::Supersedes => "supersedes",
        CausalKind::InvalidatedBy => "invalidated_by",
        CausalKind::InterruptedBy => "interrupted_by",
        CausalKind::RenamedTo => "renamed_to",
    }
}

struct Walk<'a> {
    inputs: &'a WhyInputs<'a>,
    by_from: HashMap<&'a str, Vec<&'a CausalEdge>>,
    by_to: HashMap<&'a str, Vec<&'a CausalEdge>>,
    evidence: HashMap<&'a str, &'a Evidence>,
    depth: usize,
    seen: HashSet<String>,
    graph: WhyGraph,
    /// Nodes a bound left out of `MAX_NODES`.
    over: usize,
}

/// Walk back from `target`, `depth` steps at most ([`MAX_DEPTH`]).
pub fn why(target: &WhyTarget, depth: usize, inputs: &WhyInputs<'_>) -> WhyGraph {
    let mut by_from: HashMap<&str, Vec<&CausalEdge>> = HashMap::new();
    let mut by_to: HashMap<&str, Vec<&CausalEdge>> = HashMap::new();
    for edge in inputs.edges {
        by_from.entry(edge.from.as_str()).or_default().push(edge);
        by_to.entry(edge.to.as_str()).or_default().push(edge);
    }
    let mut walk = Walk {
        inputs,
        by_from,
        by_to,
        evidence: inputs
            .evidence
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect(),
        depth: depth.clamp(1, MAX_DEPTH),
        seen: HashSet::new(),
        graph: WhyGraph::default(),
        over: 0,
    };
    match target {
        WhyTarget::Entities { label, ids } => {
            let id = format!("entity:{label}");
            walk.push(id.clone(), "entity", label.clone(), 0, None);
            let ids = walk.former(ids);
            walk.entity(&id, label, &ids, 1);
        }
        WhyTarget::Task(task) => {
            let id = format!("task:{task}");
            let label = walk.task_label(*task);
            walk.push(id, "task", label, 0, None);
            walk.task(*task, 1);
        }
    }
    if walk.over > 0 {
        walk.graph.cut.push(format!(
            "{} more nodes past the {MAX_NODES}-node bound",
            walk.over
        ));
    }
    walk.graph
}

impl<'a> Walk<'a> {
    /// Add a node, once; whether it was added (and so is walked on).
    fn push(
        &mut self,
        id: String,
        kind: &'static str,
        label: String,
        depth: usize,
        via: Option<&'static str>,
    ) -> bool {
        if self.seen.contains(&id) {
            return false;
        }
        if self.graph.nodes.len() >= MAX_NODES {
            self.over += 1;
            return false;
        }
        self.seen.insert(id.clone());
        self.graph.nodes.push(WhyNode {
            id,
            kind,
            label,
            depth,
            via,
        });
        true
    }

    /// Add the edge `from kind to` and the node `to` reached by it.
    #[allow(clippy::too_many_arguments)]
    fn reach(
        &mut self,
        from: &str,
        kind: &'static str,
        to: String,
        node_kind: &'static str,
        label: String,
        depth: usize,
    ) -> bool {
        self.graph.edges.push((from.to_owned(), kind, to.clone()));
        self.push(to, node_kind, label, depth, Some(kind))
    }

    /// `ids` with every id they were renamed or moved from (`renamed_to`
    /// edges followed back, at most [`MAX_RENAMES`] links), each shown as a
    /// `renamed_from` node under the target (I-080 S2).
    fn former(&mut self, ids: &[String]) -> Vec<String> {
        let mut all = ids.to_vec();
        let mut frontier = ids.to_vec();
        for _ in 0..MAX_RENAMES {
            let mut next = Vec::new();
            for id in &frontier {
                let to = format!("entity:{id}");
                let olds: Vec<String> = self
                    .by_to
                    .get(to.as_str())
                    .into_iter()
                    .flatten()
                    .filter(|edge| edge.kind == CausalKind::RenamedTo)
                    .filter_map(|edge| edge.from.strip_prefix("entity:").map(str::to_owned))
                    .collect();
                for old in olds {
                    if all.contains(&old) {
                        continue;
                    }
                    self.graph
                        .edges
                        .push((format!("entity:{old}"), "renamed_to", to.clone()));
                    self.push(
                        format!("entity:{old}"),
                        "entity",
                        crate::assumption::display_entity(&old).to_owned(),
                        1,
                        Some("renamed_from"),
                    );
                    all.push(old.clone());
                    next.push(old);
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        all
    }

    fn entity(&mut self, node: &str, label: &str, ids: &[String], depth: usize) {
        if depth > self.depth {
            return;
        }
        let changed: Vec<&WorldVersion> = self
            .inputs
            .versions
            .iter()
            .rev()
            .filter(|version| version.entities.iter().any(|entity| ids.contains(entity)))
            .collect();
        if changed.len() > MAX_VERSIONS {
            self.graph.cut.push(format!(
                "{} older versions of {label}",
                changed.len() - MAX_VERSIONS
            ));
        }
        for version in changed.into_iter().take(MAX_VERSIONS) {
            let id = format!("world:{}", version.world_version);
            let text = format!(
                "world v{} at {}: {}",
                version.world_version,
                version.at.format("%Y-%m-%d %H:%M:%S"),
                version.files.join(", ")
            );
            if self.reach(node, "changed_in", id.clone(), "version", text, depth) {
                self.version(&id, version, depth + 1);
            }
        }
    }

    fn version(&mut self, node: &str, version: &WorldVersion, depth: usize) {
        if depth > self.depth {
            return;
        }
        let made_by = self
            .by_from
            .get(node)
            .into_iter()
            .flatten()
            .find(|edge| edge.kind == CausalKind::CausedBy)
            .and_then(|edge| edge.to.strip_prefix("task:"))
            .and_then(|task| self.task_id(task));
        if let Some(task) = made_by {
            let label = self.task_label(task);
            if self.reach(
                node,
                "caused_by",
                format!("task:{task}"),
                "task",
                label,
                depth,
            ) {
                self.task(task, depth + 1);
            }
        } else if let Some(session) = &version.session {
            let maker = format!("chat:{session}");
            if self.reach(
                node,
                "made_by",
                maker.clone(),
                "chat",
                format!("a turn of chat {session}"),
                depth,
            ) {
                self.change_evidence(&maker, version.world_version, depth + 1);
            }
        } else if version.commit == OUTSIDE_COMMIT
            && self.reach(
                node,
                "made_by",
                "outside".into(),
                "outside",
                "an edit made outside koteli".into(),
                depth,
            )
        {
            self.change_evidence("outside", version.world_version, depth + 1);
        }
        self.invalidated(node, depth);
    }

    /// The evidence a change no task made left at `version` (I-081 S2),
    /// under its maker `node`: its commit item (`recorded_as`) and its
    /// checks (`verified_by`).
    fn change_evidence(&mut self, node: &str, version: u64, depth: usize) {
        if depth > self.depth {
            return;
        }
        let own: Vec<(String, &'static str)> = self
            .inputs
            .evidence
            .iter()
            .filter(|item| item.world_version == version && item.source.is_some())
            .map(|item| {
                let via = if item.kind == crate::world::EvidenceKind::Commit {
                    "recorded_as"
                } else {
                    "verified_by"
                };
                (format!("evidence:{}", item.id), via)
            })
            .collect();
        for (id, via) in own {
            let label = self.evidence_label(&id);
            self.reach(node, via, id, "evidence", label, depth);
        }
    }

    /// The assumptions whose `invalidated_by` edge ends at `node`.
    fn invalidated(&mut self, node: &str, depth: usize) {
        let ids: Vec<String> = self
            .by_to
            .get(node)
            .into_iter()
            .flatten()
            .filter(|edge| edge.kind == CausalKind::InvalidatedBy)
            .map(|edge| edge.from.clone())
            .collect();
        for from in ids {
            let label = self.assumption_label(&from);
            // WHY recorded as stored: the edge runs from the assumption.
            self.graph
                .edges
                .push((from.clone(), "invalidated_by", node.to_owned()));
            self.push(from, "assumption", label, depth, Some("invalidated_by"));
        }
    }

    fn task(&mut self, task: TaskId, depth: usize) {
        if depth > self.depth {
            return;
        }
        let node = format!("task:{task}");
        let verified: Vec<String> = self
            .by_from
            .get(node.as_str())
            .into_iter()
            .flatten()
            .filter(|edge| edge.kind == CausalKind::VerifiedBy)
            .map(|edge| edge.to.clone())
            .collect();
        for evidence in verified {
            let label = self.evidence_label(&evidence);
            self.reach(&node, "verified_by", evidence, "evidence", label, depth);
        }
        // Retries: `attempt:<task>/<n>` triggered_by evidence.
        let prefix = format!("attempt:{task}/");
        let mut retried: Vec<(&str, &str)> = self
            .inputs
            .edges
            .iter()
            .filter(|edge| edge.kind == CausalKind::TriggeredBy && edge.from.starts_with(&prefix))
            .map(|edge| (edge.from.as_str(), edge.to.as_str()))
            .collect();
        retried.sort_unstable();
        retried.dedup();
        for (attempt, evidence) in retried {
            let number = attempt.rsplit('/').next().unwrap_or_default();
            if self.push(
                attempt.to_owned(),
                "attempt",
                format!("attempt {number}"),
                depth,
                Some("retried_in"),
            ) {
                self.graph
                    .edges
                    .push((node.clone(), "retried_in", attempt.to_owned()));
            }
            if depth < self.depth {
                let label = self.evidence_label(evidence);
                self.reach(
                    attempt,
                    "triggered_by",
                    evidence.to_owned(),
                    "evidence",
                    label,
                    depth + 1,
                );
            }
        }
        // Interruptions: `attempt:<task>/<n>` interrupted_by `steer:…`,
        // shown under the task, each labelled with its attempt.
        let mut steered: Vec<(&str, &str)> = self
            .inputs
            .edges
            .iter()
            .filter(|edge| edge.kind == CausalKind::InterruptedBy && edge.from.starts_with(&prefix))
            .map(|edge| (edge.from.as_str(), edge.to.as_str()))
            .collect();
        steered.sort_unstable();
        steered.dedup();
        for (attempt, steer) in steered {
            let label = self
                .inputs
                .tasks
                .get(&task)
                .and_then(|facts| facts.steers.iter().find(|(id, _)| id == steer))
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| format!("{steer} (no record kept)"));
            self.graph
                .edges
                .push((attempt.to_owned(), "interrupted_by", steer.to_owned()));
            self.push(
                steer.to_owned(),
                "steer",
                label,
                depth,
                Some("interrupted_by"),
            );
        }
        self.invalidated(&node, depth);
        if let Some(parent) = self.inputs.tasks.get(&task).and_then(|facts| facts.parent) {
            let label = self.task_label(parent);
            self.reach(
                &node,
                "split_from",
                format!("task:{parent}"),
                "task",
                label,
                depth,
            );
        }
    }

    fn task_id(&self, raw: &str) -> Option<TaskId> {
        self.inputs
            .tasks
            .keys()
            .find(|task| task.to_string() == raw)
            .copied()
            .or_else(|| raw.parse().ok())
    }

    fn task_label(&self, task: TaskId) -> String {
        match self.inputs.tasks.get(&task) {
            Some(facts) => format!("task {task} ({}): {}", facts.state, facts.label),
            None => format!("task {task} (no record kept)"),
        }
    }

    fn evidence_label(&self, node: &str) -> String {
        let id = node.strip_prefix("evidence:").unwrap_or(node);
        match self.evidence.get(id) {
            Some(item) => {
                let outcome = match item.outcome {
                    EvidenceOutcome::Passed => "passed",
                    EvidenceOutcome::Failed => "failed",
                    EvidenceOutcome::Skipped => "skipped",
                };
                format!("{outcome}: {}", item.statement)
            }
            None => format!("evidence {id} (no longer kept)"),
        }
    }

    fn assumption_label(&self, node: &str) -> String {
        let id = node.strip_prefix("assumption:").unwrap_or(node);
        let owner = id.rsplit_once("-a").map(|(task, _)| task).unwrap_or(id);
        let found = self
            .task_id(owner)
            .and_then(|task| self.inputs.tasks.get(&task))
            .and_then(|facts| facts.assumptions.iter().find(|a| a.id == id));
        match found {
            Some(assumption) => format!(
                "assumption of task {owner} about {}: {:?}",
                crate::assumption::display_entity(&assumption.entity),
                assumption.statement
            ),
            None => format!("assumption {id}"),
        }
    }
}

#[cfg(test)]
mod tests;
