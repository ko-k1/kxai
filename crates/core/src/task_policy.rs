//! Deterministic choice of how a task is executed.
//!
//! The policy step of adaptive orchestration's decision sequence (ADR-0013,
//! slice AO2): rules over the task's brief and its structure pick an
//! execution mode and the shape that runs it today. The same task and
//! structure always get the same decision. What the rules cannot settle is
//! recorded as unresolved, for the LLM gateway to answer, never guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use koteli_shared::task::{RiskLevel, Task};

/// How a task's work is structured, independent of what runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// One agent reasons, executes, and verifies alone.
    Single,
    /// A few workers share the work.
    SmallMultiAgent,
    /// Specialists with separate contexts, managed by the root.
    FullOrchestrated,
}

impl ExecutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::SmallMultiAgent => "small-multi-agent",
            Self::FullOrchestrated => "full-orchestrated",
        }
    }
}

/// The agent behavior that runs a decision today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionShape {
    /// One `CodeWorkerAgent`.
    Worker,
    /// A `CoordinatorAgent` with one child per group of coupled targets.
    Coordinator,
}

impl ExecutionShape {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Coordinator => "coordinator",
        }
    }
}

/// One target calling code that another target defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEdge {
    pub caller: String,
    pub callee: String,
}

/// How a task's writable targets depend on one another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coupling {
    /// Every call between two targets that the analysis found.
    pub edges: Vec<CallEdge>,
    /// Whether every target was analyzed, so that targets without an edge
    /// are known to be independent rather than merely not seen coupled.
    pub complete: bool,
    /// The targets the analysis read from its index: files that exist. A
    /// Rust module target outside it may be new, so it joins the targets
    /// that may declare it ([`module_joins`], I-084 R2).
    pub indexed: BTreeSet<String>,
}

impl Coupling {
    /// Nothing is known about the targets' structure.
    pub fn unknown() -> Self {
        Self::default()
    }
}

/// One rule that shaped a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyReason {
    /// The task writes at most one target.
    OneTarget,
    /// Every target is coupled to the others, so splitting them could change
    /// one side of a call without the other.
    AllTargetsCoupled,
    /// The task's risk assessment is high.
    HighRisk,
    /// Groups of targets that can change independently of one another.
    SeparableGroups(usize),
    /// The mode is not built yet; the decision runs on the nearest shape.
    ModeNotBuilt(ExecutionMode),
    /// The task is one step of its parent's plan, which already grouped it.
    ParentPlanStep,
    /// The LLM gateway's grouping completed an unknown coupling.
    GatewayGrouped,
    /// A retry after the task's change failed validation: its earlier steps
    /// already merged, so one worker fixes what fails across them.
    IntegrationRetry,
    /// Coupled targets run as this many ordered steps: what they call
    /// changes first, and their callers wait for it (I-051 S4b).
    OrderedSteps(usize),
    /// The Planner's answer ordered the steps (I-052 S3).
    PlannerOrdered,
    /// The plan's steps run under this many Domain Leads, one per area
    /// (I-052 S4).
    DomainLeads(usize),
    /// This step of a Domain Lead's plan coordinates its own steps (I-052 S4).
    DomainLead,
    /// A Tester writes tests for the change after every other step
    /// (I-052 S2).
    TesterStep,
}

impl fmt::Display for PolicyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OneTarget => f.write_str("one writable target"),
            Self::AllTargetsCoupled => f.write_str("all targets are coupled"),
            Self::HighRisk => f.write_str("high risk"),
            Self::SeparableGroups(count) => write!(f, "{count} separable groups"),
            Self::ModeNotBuilt(mode) => write!(f, "{} is not built yet", mode.as_str()),
            Self::ParentPlanStep => f.write_str("a step of its parent's plan"),
            Self::GatewayGrouped => f.write_str("the LLM gateway grouped the targets"),
            Self::IntegrationRetry => f.write_str("a retry after its change failed validation"),
            Self::OrderedSteps(count) => write!(f, "{count} ordered steps"),
            Self::PlannerOrdered => f.write_str("the planner ordered the steps"),
            Self::DomainLeads(count) => write!(f, "{count} domain leads"),
            Self::DomainLead => f.write_str("a domain lead"),
            Self::TesterStep => f.write_str("a tester step"),
        }
    }
}

/// A question the rules could not settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresolved {
    /// Whether the targets depend on one another is not fully known.
    CouplingUnknown,
}

impl Unresolved {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CouplingUnknown => "coupling of the targets is unknown",
        }
    }
}

/// The policy's answer for one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeDecision {
    pub mode: ExecutionMode,
    pub runs_as: ExecutionShape,
    pub reasons: Vec<PolicyReason>,
    pub unresolved: Vec<Unresolved>,
}

/// How sure the LLM gateway is of its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertainty {
    Low,
    Medium,
    High,
}

impl Uncertainty {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// The LLM gateway's structured answer to a decision's unresolved questions.
///
/// Input to the policy, never a decision: only `groups` changes routing, and
/// only by joining the task's own targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayAnswer {
    /// Targets that must change together; a target in no group is
    /// independent of the others.
    pub groups: Vec<Vec<String>>,
    pub uncertainty: Uncertainty,
    pub rationale: String,
    /// The mode the model would pick; recorded, never applied.
    pub recommended_mode: Option<ExecutionMode>,
    pub missing_information: Vec<String>,
    /// Pairs `(a, b)`: the step holding target `a` changes before the step
    /// holding `b` (the Planner, I-052 S3). Used only when they form no
    /// cycle between steps.
    pub before: Vec<(String, String)>,
}

impl GatewayAnswer {
    /// Whether the policy uses this answer to complete `coupling`.
    ///
    /// WHY not on high uncertainty: a guess the model itself doubts must not
    /// settle what the rules could not.
    pub fn accepted_for(&self, coupling: &Coupling) -> bool {
        !coupling.complete && self.uncertainty != Uncertainty::High
    }

    /// `coupling` completed by this answer's groups.
    ///
    /// WHY only added edges: the answer can join targets the analysis did
    /// not see coupled, never split ones it did.
    fn complete(&self, coupling: &Coupling) -> Coupling {
        let mut edges = coupling.edges.clone();
        // WHY every pair: a path outside the task joins nothing, so it must
        // not break the chain between the task's targets around it.
        for group in &self.groups {
            for (position, first) in group.iter().enumerate() {
                edges.extend(group[position + 1..].iter().map(|second| CallEdge {
                    caller: first.clone(),
                    callee: second.clone(),
                }));
            }
        }
        Coupling {
            edges,
            complete: true,
            indexed: coupling.indexed.clone(),
        }
    }
}

/// Decide how `task` is executed, given how its targets are coupled.
///
/// The first matching rule wins: a step of a parent's plan, a single target,
/// then targets that all form one coupled group, run on one worker; a
/// high-risk task asks for Full Orchestrated; any other multi-target task is
/// Small Multi-Agent. File counts only tell one target from several — they
/// never pick between the multi-agent modes.
pub fn decide(task: &Task, coupling: &Coupling) -> ModeDecision {
    decide_with_answer(task, coupling, None)
}

/// [`decide`], with the LLM gateway's answer to an incomplete coupling.
pub fn decide_with_answer(
    task: &Task,
    coupling: &Coupling,
    answer: Option<&GatewayAnswer>,
) -> ModeDecision {
    // WHY first: the parent's plan grouped this task's targets; deciding
    // again, on a changed index or a different gateway answer, could split
    // a group that must change together.
    if task.parent.is_some() {
        return single(PolicyReason::ParentPlanStep);
    }
    // WHY one worker: the runtime retries a task only when its validated
    // change failed softly, so a split task's steps have all merged. Running
    // every step again cost one worker per step on finished work, each seeing
    // only its own files, while the failure is in how they fit together.
    // Only the runtime's retry carries feedback; `task retry` starts clean.
    if !task.retry_feedback.is_empty() {
        return single(PolicyReason::IntegrationRetry);
    }
    match answered_coupling(coupling, answer) {
        Some(answered) => {
            // WHY unordered: the gateway's groups join targets in no
            // direction, so its edges say nothing about what calls what.
            let mut decision = rules(task, &answered, false);
            decision.reasons.push(PolicyReason::GatewayGrouped);
            decision
        }
        None => rules(task, coupling, true),
    }
}

/// Decide how a step of a Domain Lead's area runs: it coordinates its own
/// steps when the analysis covered its targets (never the gateway, so it
/// cannot split what its parent kept together) and found two or more;
/// otherwise it runs Single as every step does (I-052 S4).
pub fn decide_area_step(task: &Task, coupling: &Coupling) -> ModeDecision {
    if coupling.complete {
        let decision = rules(task, coupling, true);
        if decision.runs_as == ExecutionShape::Coordinator {
            return ModeDecision {
                mode: ExecutionMode::SmallMultiAgent,
                runs_as: ExecutionShape::Coordinator,
                reasons: vec![PolicyReason::DomainLead],
                unresolved: Vec::new(),
            };
        }
    }
    single(PolicyReason::ParentPlanStep)
}

/// `coupling` completed by `answer`, when the policy accepts the answer.
pub fn answered_coupling(coupling: &Coupling, answer: Option<&GatewayAnswer>) -> Option<Coupling> {
    answer
        .filter(|answer| answer.accepted_for(coupling))
        .map(|answer| answer.complete(coupling))
}

/// Whether a plan may order its steps by `coupling`: only edges the analysis
/// found, all of them (I-051 S4b).
pub fn orders_by(coupling: &Coupling, answered: bool) -> bool {
    coupling.complete && !answered
}

fn rules(task: &Task, coupling: &Coupling, may_order: bool) -> ModeDecision {
    let (groups, testers) = without_testers(target_groups(task, coupling));
    // WHY a Tester only beside other targets: it tests what they change.
    let tests_something = !groups.is_empty();
    let decision = implementer_rules(groups, coupling, may_order, task);
    if testers.is_empty() || !tests_something {
        return decision;
    }
    with_tester(decision)
}

/// `decision` with a Tester step after its steps: a coordinator runs it
/// (I-052 S2).
fn with_tester(mut decision: ModeDecision) -> ModeDecision {
    if decision.runs_as == ExecutionShape::Worker {
        decision.runs_as = ExecutionShape::Coordinator;
        decision.mode = ExecutionMode::SmallMultiAgent;
    }
    decision.reasons.push(PolicyReason::TesterStep);
    decision
}

/// Whether `target` is a file a Tester writes: `koteli_*.rs` directly in a
/// `tests` directory, the name the delegation gives it (I-052 S2).
pub fn is_tester_target(target: &str) -> bool {
    let target = separators(target);
    let (directory, file) = target.rsplit_once('/').unwrap_or(("", &target));
    (directory == "tests" || directory.ends_with("/tests"))
        && file.starts_with("koteli_")
        && file.ends_with(".rs")
}

/// `groups` without their Tester targets, and those targets in path order.
pub fn without_testers(groups: Vec<Vec<String>>) -> (Vec<Vec<String>>, Vec<String>) {
    let mut testers = Vec::new();
    let groups = groups
        .into_iter()
        .filter_map(|group| {
            let (tests, rest): (Vec<String>, Vec<String>) = group
                .into_iter()
                .partition(|target| is_tester_target(target));
            testers.extend(tests);
            (!rest.is_empty()).then_some(rest)
        })
        .collect();
    testers.sort();
    (groups, testers)
}

fn implementer_rules(
    groups: Vec<Vec<String>>,
    coupling: &Coupling,
    may_order: bool,
    task: &Task,
) -> ModeDecision {
    let targets: usize = groups.iter().map(Vec::len).sum();
    if targets < 2 {
        return single(PolicyReason::OneTarget);
    }
    // WHY only on a complete coupling: an order drawn from edges the
    // analysis may have missed could run a caller before what it calls.
    let ordered = if may_order && orders_by(coupling, false) {
        ordered_plan(&groups, &coupling.edges)
    } else {
        Vec::new()
    };
    let extra_steps = ordered.len().saturating_sub(groups.len());
    if groups.len() == 1 && extra_steps == 0 {
        return single(PolicyReason::AllTargetsCoupled);
    }
    let unresolved = if coupling.complete {
        Vec::new()
    } else {
        vec![Unresolved::CouplingUnknown]
    };
    if task.brief.risk.level == RiskLevel::High {
        // WHY the coordinator: routing changes only where the mode differs;
        // until Full Orchestrated is built (AO7) the task keeps the shape it
        // ran on before.
        return ModeDecision {
            mode: ExecutionMode::FullOrchestrated,
            runs_as: ExecutionShape::Coordinator,
            reasons: ordered_reasons(
                vec![
                    PolicyReason::HighRisk,
                    PolicyReason::ModeNotBuilt(ExecutionMode::FullOrchestrated),
                ],
                ordered.len(),
                extra_steps,
            ),
            unresolved,
        };
    }
    ModeDecision {
        mode: ExecutionMode::SmallMultiAgent,
        runs_as: ExecutionShape::Coordinator,
        reasons: ordered_reasons(
            if groups.len() > 1 {
                vec![PolicyReason::SeparableGroups(groups.len())]
            } else {
                Vec::new()
            },
            ordered.len(),
            extra_steps,
        ),
        unresolved,
    }
}

/// File names of the build manifests that tie a package's files together.
const BUILD_MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Makefile",
];

/// Pairs of indexes into `names` (`/`-separated paths) that a build
/// manifest joins: each manifest with every other name under its directory.
///
/// WHY: a manifest and the sources it builds validate only together — a new
/// `Cargo.toml` alone has no target, a new `src/main.rs` alone has no
/// manifest — and neither has call edges to join them (I-083 R2: a new crate
/// split per file failed in every live run).
fn manifest_joins(names: &[String]) -> Vec<(usize, usize)> {
    let mut joins = Vec::new();
    for (manifest, name) in names.iter().enumerate() {
        let (directory, file) = match name.rsplit_once('/') {
            Some((directory, file)) => (Some(directory), file),
            None => (None, name.as_str()),
        };
        if !BUILD_MANIFESTS.contains(&file) {
            continue;
        }
        for (member, other) in names.iter().enumerate() {
            let inside = directory.is_none_or(|directory| {
                other
                    .strip_prefix(directory)
                    .is_some_and(|rest| rest.starts_with('/'))
            });
            if member != manifest && inside {
                joins.push((manifest, member));
            }
        }
    }
    joins
}

/// Directories whose `.rs` files are crate roots: each a binary, test,
/// example, or benchmark of its own, declared by no module.
const ROOT_DIRECTORIES: &[&str] = &["bin", "tests", "examples", "benches"];

/// Pairs of indexes into `names` (`/`-separated paths) that Rust's module
/// tree joins: a module file with each target that may declare it.
///
/// `D/x.rs` and `D/x/mod.rs` are declared (`mod x;`) by `D/lib.rs`,
/// `D/main.rs`, `D/mod.rs`, or the file `D.rs` beside the directory. A
/// crate root (`lib.rs`, `main.rs`, and the files directly in a
/// [`ROOT_DIRECTORIES`] directory) is declared by none.
///
/// WHY: a new module and the file declaring it validate only together —
/// the declaration without the file fails `E0583`, the file without it is
/// never compiled — and a new file has no call edges to join them (I-084
/// R2: live, `src/csv.rs` and `src/lib.rs` ran as parallel steps; one
/// worker removed the declaration it was asked for to make its step pass).
/// Only files that can declare a module count, so sibling modules stay apart.
///
/// WHY not a module in `indexed`: a file the index read exists, so its
/// declaration does too, and the code graph's edges and ordering already
/// say how it and its parent change (a crate root waits for the module it
/// calls, I-051 S4b).
fn module_joins(names: &[String], indexed: &BTreeSet<String>) -> Vec<(usize, usize)> {
    let mut joins = Vec::new();
    for (module, name) in names.iter().enumerate() {
        if indexed.contains(name) {
            continue;
        }
        let Some(path) = name.strip_suffix(".rs") else {
            continue;
        };
        let (directory, file) = match path.rsplit_once('/') {
            Some((directory, file)) => (Some(directory), file),
            None => (None, path),
        };
        // `D/x/mod.rs` is module `x` of `D`; `D/x.rs` is module `x` of `D`.
        let declaring = match (file, directory) {
            ("lib" | "main", _) => continue,
            ("mod", Some(directory)) => directory.rsplit_once('/').map(|(parent, _)| parent),
            ("mod", None) => continue,
            (_, directory) => {
                let root = directory
                    .and_then(|directory| directory.rsplit('/').next())
                    .is_some_and(|last| ROOT_DIRECTORIES.contains(&last));
                if root {
                    continue;
                }
                directory
            }
        };
        let within = |file: &str| match declaring {
            Some(directory) => format!("{directory}/{file}"),
            None => file.to_owned(),
        };
        let mut parents: Vec<String> = ["lib.rs", "main.rs", "mod.rs"]
            .into_iter()
            .map(within)
            .collect();
        if let Some(directory) = declaring {
            parents.push(format!("{directory}.rs"));
        }
        for (parent, other) in names.iter().enumerate() {
            if parent != module && parents.contains(other) {
                joins.push((parent, module));
            }
        }
    }
    joins
}

/// Why two targets must change together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKind {
    /// The first target uses code the second defines: a call, or a path
    /// that names it.
    Uses,
    /// The first target is a build manifest that builds the second
    /// ([`manifest_joins`]).
    Builds,
    /// The first target may declare the second, a Rust module the index has
    /// not read ([`module_joins`]).
    Declares,
}

/// Two targets that must change together, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetJoin {
    pub from: String,
    pub to: String,
    pub kind: JoinKind,
}

impl fmt::Display for TargetJoin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (from, to) = (&self.from, &self.to);
        match self.kind {
            JoinKind::Uses => write!(f, "`{from}` uses `{to}`"),
            JoinKind::Builds => write!(f, "`{from}` builds `{to}`"),
            JoinKind::Declares => write!(f, "`{from}` declares the new module `{to}`"),
        }
    }
}

/// Two names, by index, that must change together, and why.
type IndexJoin = (usize, usize, JoinKind);

/// Every pair of `names` (`/`-separated, distinct) that must change
/// together, and why: the coupling's edges, and the build structure the
/// code graph cannot see (a build manifest above them, a Rust module the
/// index has not read with the files that may declare it).
fn joins(names: &[String], coupling: &Coupling) -> Vec<IndexJoin> {
    let index = |name: &str| names.iter().position(|known| *known == separators(name));
    let mut joins: Vec<IndexJoin> = coupling
        .edges
        .iter()
        .filter_map(|edge| Some((index(&edge.caller)?, index(&edge.callee)?, JoinKind::Uses)))
        .collect();
    joins.extend(
        manifest_joins(names)
            .into_iter()
            .map(|(manifest, member)| (manifest, member, JoinKind::Builds)),
    );
    joins.extend(
        module_joins(names, &coupling.indexed)
            .into_iter()
            .map(|(parent, module)| (parent, module, JoinKind::Declares)),
    );
    joins
}

/// The groups `joins` make of `count` names, as indexes in index order,
/// and the joins that merged two groups: the fewest that explain them.
fn union(count: usize, joins: &[IndexJoin]) -> (Vec<Vec<usize>>, Vec<IndexJoin>) {
    let mut parent: Vec<usize> = (0..count).collect();
    let mut merging = Vec::new();
    for &(from, to, kind) in joins {
        let (a, b) = (root(&parent, from), root(&parent, to));
        if a == b {
            continue;
        }
        // INVARIANT: the smaller index is the root, so each group's root
        // is its first name.
        parent[a.max(b)] = a.min(b);
        merging.push((from, to, kind));
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for position in 0..count {
        groups
            .entry(root(&parent, position))
            .or_default()
            .push(position);
    }
    (groups.into_values().collect(), merging)
}

/// The task's distinct writable targets, grouped so that targets joined by a
/// chain of call edges, or by the build structure ([`joins`]: a build
/// manifest above them, a Rust module and its declaring file), share a
/// group.
///
/// Groups and their members are in path order, so the same task and
/// coupling always give the same groups. Targets are named as the task
/// names them; edges match them with `/` separators on every platform.
pub fn target_groups(task: &Task, coupling: &Coupling) -> Vec<Vec<String>> {
    let targets: BTreeMap<String, String> = task
        .writable_paths()
        .iter()
        .map(|path| {
            let target = path.to_string_lossy().into_owned();
            (separators(&target), target)
        })
        .collect();
    let names: Vec<String> = targets.keys().cloned().collect();
    let (groups, _) = union(names.len(), &joins(&names, coupling));
    groups
        .into_iter()
        .map(|group| {
            group
                .into_iter()
                .map(|position| targets[&names[position]].clone())
                .collect()
        })
        .collect()
}

/// Why a chat turn's delegation is refused: its work is one agent's, and
/// the turn is that agent (I-087 S3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationRefusal {
    /// The only target is one file.
    OneFile(String),
    /// Every target joins the others into one group: `files` in path order,
    /// and the joins that connect them, one fewer than the files.
    OneGroup {
        files: Vec<String>,
        joins: Vec<TargetJoin>,
    },
}

/// Why a delegation of `targets` (`/`-separated, relative to one root) is
/// refused, or `None` when it is accepted: two or more groups that
/// [`target_groups`] would keep apart, or a lone directory.
///
/// WHY refused (D3 of the agentic core reset): one file or one coupled
/// group runs on one worker, which sees only its brief, while the turn that
/// delegates it can make the change itself with the conversation in hand;
/// and coupled work split across workers broke builds (`E0004`, `E0063` in
/// the local runs' project memory). WHY only on evidence: targets the
/// coupling did not join (non-Rust, new, or unindexed files) are separate
/// groups here, as in the plan, which may still join them by asking the
/// policy gateway.
pub fn delegation_refusal(targets: &[String], coupling: &Coupling) -> Option<DelegationRefusal> {
    let names: Vec<String> = targets
        .iter()
        .map(|target| separators(target))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    match names.as_slice() {
        [] => return None,
        // WHY a directory is accepted: it grants files the analysis never
        // read, so nothing shows its work is one group.
        [only] if only == "." || only.ends_with('/') => return None,
        [only] => return Some(DelegationRefusal::OneFile(only.clone())),
        _ => {}
    }
    let (groups, merging) = union(names.len(), &joins(&names, coupling));
    if groups.len() > 1 {
        return None;
    }
    Some(DelegationRefusal::OneGroup {
        joins: merging
            .into_iter()
            .map(|(from, to, kind)| TargetJoin {
                from: names[from].clone(),
                to: names[to].clone(),
                kind,
            })
            .collect(),
        files: names,
    })
}

/// Every join between `targets` that `coupling` and their paths show, each
/// once, by the same rules [`delegation_refusal`] groups targets by.
///
/// WHY public: a change agent's brief names what its part's files share
/// with the other parts' (ADR-0024 Decision 2), which is every join, not
/// only those that merged two groups.
pub fn target_joins(targets: &[String], coupling: &Coupling) -> Vec<TargetJoin> {
    let names: Vec<String> = targets
        .iter()
        .map(|target| separators(target))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    joins(&names, coupling)
        .into_iter()
        .filter(|(from, to, _)| from != to && seen.insert((*from, *to)))
        .map(|(from, to, kind)| TargetJoin {
            from: names[from].clone(),
            to: names[to].clone(),
            kind,
        })
        .collect()
}

/// `reasons`, plus the ordered steps when ordering added any.
fn ordered_reasons(
    mut reasons: Vec<PolicyReason>,
    steps: usize,
    extra_steps: usize,
) -> Vec<PolicyReason> {
    if extra_steps > 0 {
        reasons.push(PolicyReason::OrderedSteps(steps));
    }
    reasons
}

/// One step of an ordered plan: its targets, and the steps (by index in the
/// plan) it waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedStep {
    pub writes: Vec<String>,
    pub after: Vec<usize>,
}

/// `groups` as ordered steps: each group splits by its call edges, what is
/// called before its callers (I-051 S4b).
///
/// Within a group, targets that call each other in a cycle stay one step;
/// every other step waits for the steps of earlier layers in its group. A
/// group with no order is one step, as before. Steps are by group, then by
/// layer, then by first target in path order, so the same task and coupling
/// always give the same plan.
pub fn ordered_plan(groups: &[Vec<String>], edges: &[CallEdge]) -> Vec<OrderedStep> {
    let mut plan: Vec<OrderedStep> = Vec::new();
    for group in groups {
        let offset = plan.len();
        let layered = layer_group(group, edges);
        let mut by_layer: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, (layer, _)) in layered.iter().enumerate() {
            by_layer.entry(*layer).or_default().push(offset + index);
        }
        for (layer, writes) in layered {
            let after = by_layer
                .range(..layer)
                .flat_map(|(_, steps)| steps.iter().copied())
                .collect();
            plan.push(OrderedStep { writes, after });
        }
    }
    plan
}

/// `group`'s strongly connected parts under `edges` (caller depends on
/// callee), each with its layer: 0 for one that calls nothing else in the
/// group, else one more than the deepest part it calls. Sorted by layer,
/// then by first target.
fn layer_group(group: &[String], edges: &[CallEdge]) -> Vec<(usize, Vec<String>)> {
    let names: Vec<String> = group.iter().map(|target| separators(target)).collect();
    let index = |name: &str| names.iter().position(|known| *known == separators(name));
    let count = group.len();
    let mut calls: Vec<Vec<usize>> = vec![Vec::new(); count];
    for edge in edges {
        if let (Some(caller), Some(callee)) = (index(&edge.caller), index(&edge.callee))
            && caller != callee
            && !calls[caller].contains(&callee)
        {
            calls[caller].push(callee);
        }
    }
    // WHY both ways: a manifest and its package are one strongly connected
    // part, so ordering never runs the manifest as a step of its own.
    // INVARIANT: no module joins here: a plan is ordered only on a complete
    // analysis, which read every target, and `module_joins` joins only
    // targets the index has not read.
    for (manifest, member) in manifest_joins(&names) {
        for (from, to) in [(manifest, member), (member, manifest)] {
            if !calls[from].contains(&to) {
                calls[from].push(to);
            }
        }
    }
    let part = strongly_connected(&calls);
    let parts = part.iter().copied().max().map_or(0, |max| max + 1);
    let mut part_calls: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); parts];
    for (caller, callees) in calls.iter().enumerate() {
        for &callee in callees {
            if part[caller] != part[callee] {
                part_calls[part[caller]].insert(part[callee]);
            }
        }
    }
    // INVARIANT: the parts form a DAG, so this memoized depth ends.
    fn depth(part: usize, calls: &[BTreeSet<usize>], memo: &mut [Option<usize>]) -> usize {
        if let Some(known) = memo[part] {
            return known;
        }
        let deepest = calls[part]
            .iter()
            .map(|&callee| depth(callee, calls, memo) + 1)
            .max()
            .unwrap_or(0);
        memo[part] = Some(deepest);
        deepest
    }
    let mut memo = vec![None; parts];
    let mut members: Vec<Vec<String>> = vec![Vec::new(); parts];
    for (node, target) in group.iter().enumerate() {
        members[part[node]].push(target.clone());
    }
    let mut layered: Vec<(usize, Vec<String>)> = members
        .into_iter()
        .enumerate()
        .map(|(part, mut writes)| {
            writes.sort();
            (depth(part, &part_calls, &mut memo), writes)
        })
        .collect();
    layered.sort();
    layered
}

/// Each node's strongly connected part (Tarjan), numbered from 0.
fn strongly_connected(calls: &[Vec<usize>]) -> Vec<usize> {
    struct Walk<'a> {
        calls: &'a [Vec<usize>],
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        part: Vec<usize>,
        parts: usize,
    }
    impl Walk<'_> {
        fn visit(&mut self, node: usize) {
            self.index[node] = Some(self.next);
            self.low[node] = self.next;
            self.next += 1;
            self.stack.push(node);
            self.on_stack[node] = true;
            for &callee in &self.calls[node] {
                match self.index[callee] {
                    None => {
                        self.visit(callee);
                        self.low[node] = self.low[node].min(self.low[callee]);
                    }
                    Some(seen) if self.on_stack[callee] => {
                        self.low[node] = self.low[node].min(seen);
                    }
                    Some(_) => {}
                }
            }
            if Some(self.low[node]) == self.index[node] {
                while let Some(member) = self.stack.pop() {
                    self.on_stack[member] = false;
                    self.part[member] = self.parts;
                    if member == node {
                        break;
                    }
                }
                self.parts += 1;
            }
        }
    }
    let count = calls.len();
    let mut walk = Walk {
        calls,
        index: vec![None; count],
        low: vec![0; count],
        on_stack: vec![false; count],
        stack: Vec::new(),
        next: 0,
        part: vec![0; count],
        parts: 0,
    };
    for node in 0..count {
        if walk.index[node].is_none() {
            walk.visit(node);
        }
    }
    walk.part
}

fn root(parent: &[usize], mut node: usize) -> usize {
    while parent[node] != node {
        node = parent[node];
    }
    node
}

fn separators(target: &str) -> String {
    target.replace('\\', "/")
}

fn single(reason: PolicyReason) -> ModeDecision {
    ModeDecision {
        mode: ExecutionMode::Single,
        runs_as: ExecutionShape::Worker,
        reasons: vec![reason],
        unresolved: Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, RiskAssessment, RiskFactor, Scope, TaskBudget, TaskState,
        ToolPermissions,
    };

    pub(crate) fn task(targets: &[&str]) -> Task {
        Task {
            id: TaskId::new(),
            description: "change".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: targets
                .iter()
                .map(|id| ContextRef {
                    kind: ContextKind::File,
                    id: (*id).into(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            session: None,
            parent: None,
            resumes: None,
            brief: Default::default(),
        }
    }

    pub(crate) fn coupled(edges: &[(&str, &str)]) -> Coupling {
        Coupling {
            edges: edges
                .iter()
                .map(|(caller, callee)| CallEdge {
                    caller: (*caller).into(),
                    callee: (*callee).into(),
                })
                .collect(),
            complete: true,
            indexed: BTreeSet::new(),
        }
    }

    fn high_risk(mut task: Task) -> Task {
        task.brief.risk =
            RiskAssessment::from_factors(vec![RiskFactor::SecuritySensitive("src/auth.rs".into())]);
        task
    }

    #[test]
    fn one_target_runs_single_on_a_worker() {
        for targets in [&[][..], &["src/lib.rs"], &["src/lib.rs", "src/lib.rs"]] {
            let decision = decide(&task(targets), &Coupling::unknown());

            assert_eq!(decision.mode, ExecutionMode::Single, "{targets:?}");
            assert_eq!(decision.runs_as, ExecutionShape::Worker);
            assert_eq!(decision.reasons, vec![PolicyReason::OneTarget]);
            assert!(decision.unresolved.is_empty());
        }
    }

    #[test]
    fn targets_all_coupled_run_single_on_a_worker() {
        // WHY a cycle: targets that call each other cannot be ordered.
        let decision = decide(
            &task(&["src/a.rs", "src/b.rs", "src/c.rs"]),
            &coupled(&[
                ("src/a.rs", "src/b.rs"),
                ("src/b.rs", "src/a.rs"),
                ("src/c.rs", "src/b.rs"),
                ("src/b.rs", "src/c.rs"),
            ]),
        );

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
        assert_eq!(decision.reasons, vec![PolicyReason::AllTargetsCoupled]);
    }

    #[test]
    fn full_coupling_outranks_high_risk() {
        let decision = decide(
            &high_risk(task(&["src/a.rs", "src/b.rs"])),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/b.rs", "src/a.rs")]),
        );

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
    }

    #[test]
    fn high_risk_asks_for_full_orchestrated_and_runs_on_the_coordinator() {
        let decision = decide(
            &high_risk(task(&["src/auth.rs", "src/b.rs"])),
            &coupled(&[]),
        );

        assert_eq!(decision.mode, ExecutionMode::FullOrchestrated);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(
            decision.reasons,
            vec![
                PolicyReason::HighRisk,
                PolicyReason::ModeNotBuilt(ExecutionMode::FullOrchestrated),
            ]
        );
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn separable_groups_run_small_multi_agent_on_the_coordinator() {
        let decision = decide(
            &task(&["src/a.rs", "src/b.rs", "src/c.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/b.rs", "src/a.rs")]),
        );

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.reasons, vec![PolicyReason::SeparableGroups(2)]);
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn coupled_targets_with_a_direction_run_as_ordered_steps() {
        let chain = decide(
            &task(&["src/a.rs", "src/b.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs")]),
        );
        assert_eq!(chain.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(chain.runs_as, ExecutionShape::Coordinator);
        assert_eq!(chain.reasons, vec![PolicyReason::OrderedSteps(2)]);

        let mixed = decide(
            &task(&["src/a.rs", "src/b.rs", "src/c.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs")]),
        );
        assert_eq!(
            mixed.reasons,
            vec![
                PolicyReason::SeparableGroups(2),
                PolicyReason::OrderedSteps(3)
            ]
        );

        let mut unknown = coupled(&[("src/a.rs", "src/b.rs")]);
        unknown.complete = false;
        let unordered = decide(&task(&["src/a.rs", "src/b.rs"]), &unknown);
        assert_eq!(
            unordered.reasons,
            vec![PolicyReason::AllTargetsCoupled],
            "edges the analysis may have missed give no order"
        );
    }

    #[test]
    fn ordered_plan_layers_callees_first_and_keeps_cycles_whole() {
        let edges = |pairs: &[(&str, &str)]| -> Vec<CallEdge> {
            pairs
                .iter()
                .map(|(caller, callee)| CallEdge {
                    caller: (*caller).into(),
                    callee: (*callee).into(),
                })
                .collect()
        };
        let group = |targets: &[&str]| -> Vec<String> {
            targets.iter().map(|target| (*target).to_owned()).collect()
        };
        let shape = |plan: Vec<OrderedStep>| -> Vec<(Vec<String>, Vec<usize>)> {
            plan.into_iter()
                .map(|step| (step.writes, step.after))
                .collect()
        };

        // A diamond: d calls b and c, which both call a.
        let diamond = ordered_plan(
            &[group(&["a", "b", "c", "d"])],
            &edges(&[("b", "a"), ("c", "a"), ("d", "b"), ("d", "c")]),
        );
        assert_eq!(
            shape(diamond),
            vec![
                (group(&["a"]), vec![]),
                (group(&["b"]), vec![0]),
                (group(&["c"]), vec![0]),
                (group(&["d"]), vec![0, 1, 2]),
            ]
        );

        // b and c call each other; a calls them.
        let cycle = ordered_plan(
            &[group(&["a", "b", "c"]), group(&["x"])],
            &edges(&[("b", "c"), ("c", "b"), ("a", "b")]),
        );
        assert_eq!(
            shape(cycle),
            vec![
                (group(&["b", "c"]), vec![]),
                (group(&["a"]), vec![0]),
                (group(&["x"]), vec![]),
            ]
        );
    }

    #[test]
    fn a_build_manifest_keeps_the_targets_of_its_package_on_one_worker() {
        // WHY unknown coupling: a new crate's files have no call edges yet,
        // and a manifest never has any (I-083 R2, seen live).
        for targets in [
            &["td/Cargo.toml", "td/src/main.rs"][..],
            &["Cargo.toml", "README.md", "src/main.rs"][..],
            &[
                "tool/pyproject.toml",
                "tool/tool/__init__.py",
                "tool/tool/cli.py",
            ][..],
        ] {
            let decision = decide(&task(targets), &Coupling::unknown());

            assert_eq!(decision.mode, ExecutionMode::Single, "{targets:?}");
            assert_eq!(decision.runs_as, ExecutionShape::Worker, "{targets:?}");
            assert_eq!(decision.reasons, vec![PolicyReason::AllTargetsCoupled]);
        }
    }

    #[test]
    fn a_manifest_joins_only_the_targets_under_its_directory() {
        let groups = target_groups(
            &task(&["a/Cargo.toml", "a/src/lib.rs", "b/src/lib.rs", "docs/x.md"]),
            &Coupling::unknown(),
        );

        assert_eq!(
            groups,
            vec![
                vec!["a/Cargo.toml".to_owned(), "a/src/lib.rs".to_owned()],
                vec!["b/src/lib.rs".to_owned()],
                vec!["docs/x.md".to_owned()],
            ]
        );
        // Ordering by edges never runs the manifest as a step of its own.
        let ordered = decide(
            &task(&["Cargo.toml", "src/lib.rs", "src/main.rs"]),
            &coupled(&[("src/main.rs", "src/lib.rs")]),
        );
        assert_eq!(ordered.mode, ExecutionMode::Single, "{ordered:?}");
        // A file merely named like a manifest joins nothing.
        let split = decide(
            &task(&["src/Cargo.toml.rs", "src/b.rs"]),
            &Coupling::unknown(),
        );
        assert_eq!(split.mode, ExecutionMode::SmallMultiAgent);
    }

    #[test]
    fn a_rust_module_joins_the_targets_that_may_declare_it() {
        // WHY unknown coupling: a new module has no edges yet; split from its
        // declaring file, neither step compiles alone (I-084 R2, seen live).
        for targets in [
            &["src/csv.rs", "src/lib.rs"][..],
            &["src/csv.rs", "src/main.rs"][..],
            &["src/a/b.rs", "src/a.rs"][..],
            &["src/a/b.rs", "src/a/mod.rs"][..],
            &["src/a/mod.rs", "src/main.rs"][..],
            &["crates/x/src/net/tcp.rs", "crates/x/src/net.rs"][..],
            &["src/bin/tool/helper.rs", "src/bin/tool/main.rs"][..],
            &[
                "src/csv.rs",
                "src/item.rs",
                "src/lib.rs",
                "src/main.rs",
                "src/report.rs",
                "src/store.rs",
            ][..],
        ] {
            let decision = decide(&task(targets), &Coupling::unknown());

            assert_eq!(decision.mode, ExecutionMode::Single, "{targets:?}");
            assert_eq!(
                decision.reasons,
                vec![PolicyReason::AllTargetsCoupled],
                "{targets:?}"
            );
        }
        // A gateway answer that groups nothing keeps the join.
        let answer = GatewayAnswer {
            groups: Vec::new(),
            uncertainty: Uncertainty::Low,
            rationale: String::new(),
            recommended_mode: None,
            missing_information: Vec::new(),
            before: Vec::new(),
        };
        let answered = decide_with_answer(
            &task(&["src/csv.rs", "src/lib.rs"]),
            &Coupling::unknown(),
            Some(&answer),
        );
        assert_eq!(answered.mode, ExecutionMode::Single, "{answered:?}");
    }

    #[test]
    fn a_module_the_index_read_keeps_its_own_ordered_step() {
        // WHY: an existing module is declared already, so its crate root
        // waits for it as a step of its own (I-051 S4b) instead of joining.
        let targets = ["src/lib.rs", "src/parser.rs"];
        let existing = Coupling {
            indexed: targets.iter().map(|target| (*target).to_owned()).collect(),
            ..coupled(&[("src/lib.rs", "src/parser.rs")])
        };

        let decision = decide(&task(&targets), &existing);

        assert_eq!(
            decision.mode,
            ExecutionMode::SmallMultiAgent,
            "{decision:?}"
        );
        let fresh = decide(
            &task(&["src/lib.rs", "src/stats.rs"]),
            &Coupling {
                indexed: BTreeSet::from(["src/lib.rs".to_owned()]),
                ..Coupling::unknown()
            },
        );
        assert_eq!(fresh.mode, ExecutionMode::Single, "{fresh:?}");
    }

    #[test]
    fn a_rust_module_joins_nothing_that_cannot_declare_it() {
        for targets in [
            // Siblings declare each other only through their parent.
            &["src/a.rs", "src/b.rs"][..],
            // Declared in src/a.rs or src/a/mod.rs, not the crate root.
            &["src/a/b.rs", "src/lib.rs"][..],
            // Binaries and integration tests are crate roots of their own.
            &["src/bin/x.rs", "src/lib.rs"][..],
            &["src/bin/x.rs", "src/bin/main.rs"][..],
            &["tests/x.rs", "src/lib.rs"][..],
            // Another package's root, and a file that is not Rust.
            &["src/csv.rs", "other/src/lib.rs"][..],
            &["src/csv.md", "src/lib.rs"][..],
        ] {
            let decision = decide(&task(targets), &Coupling::unknown());

            assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent, "{targets:?}");
        }
    }

    #[test]
    fn incomplete_coupling_is_recorded_as_unresolved() {
        let decision = decide(&task(&["docs/a.md", "docs/b.md"]), &Coupling::unknown());

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(decision.runs_as, ExecutionShape::Coordinator);
        assert_eq!(decision.unresolved, vec![Unresolved::CouplingUnknown]);
    }

    pub(crate) fn answer(groups: &[&[&str]], uncertainty: Uncertainty) -> GatewayAnswer {
        GatewayAnswer {
            groups: groups
                .iter()
                .map(|group| group.iter().map(|&path| path.to_owned()).collect())
                .collect(),
            uncertainty,
            rationale: "they share a heading".into(),
            recommended_mode: None,
            missing_information: Vec::new(),
            before: Vec::new(),
        }
    }

    #[test]
    fn a_gateway_answer_joins_targets_and_settles_unknown_coupling() {
        let targets = task(&["docs/a.md", "docs/b.md", "docs/c.md"]);

        // `docs/x.md` is no target; it must not break the group around it.
        let decision = decide_with_answer(
            &targets,
            &Coupling::unknown(),
            Some(&answer(
                &[&["docs/c.md", "docs/x.md", "docs/a.md"]],
                Uncertainty::Medium,
            )),
        );

        assert_eq!(decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(
            decision.reasons,
            vec![
                PolicyReason::SeparableGroups(2),
                PolicyReason::GatewayGrouped
            ]
        );
        assert!(decision.unresolved.is_empty());

        let all = decide_with_answer(
            &targets,
            &Coupling::unknown(),
            Some(&answer(
                &[&["docs/a.md", "docs/b.md", "docs/c.md"]],
                Uncertainty::Low,
            )),
        );
        assert_eq!(all.mode, ExecutionMode::Single);
        assert_eq!(
            all.reasons,
            vec![
                PolicyReason::AllTargetsCoupled,
                PolicyReason::GatewayGrouped
            ]
        );
    }

    #[test]
    fn a_doubtful_answer_or_a_complete_coupling_ignores_the_gateway() {
        let targets = task(&["docs/a.md", "docs/b.md"]);
        let doubtful = answer(&[&["docs/a.md", "docs/b.md"]], Uncertainty::High);

        assert_eq!(
            decide_with_answer(&targets, &Coupling::unknown(), Some(&doubtful)),
            decide(&targets, &Coupling::unknown())
        );

        let sure = answer(&[&["src/a.rs", "src/b.rs"]], Uncertainty::Low);
        let sources = task(&["src/a.rs", "src/b.rs"]);
        assert_eq!(
            decide_with_answer(&sources, &coupled(&[]), Some(&sure)),
            decide(&sources, &coupled(&[]))
        );
    }

    #[test]
    fn a_step_of_a_parent_plan_runs_on_one_worker() {
        let mut child = task(&["docs/a.md", "docs/b.md"]);
        child.parent = Some(TaskId::new());

        let decision = decide(&child, &Coupling::unknown());

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
        assert_eq!(decision.reasons, vec![PolicyReason::ParentPlanStep]);
        assert!(decision.unresolved.is_empty());
    }

    #[test]
    fn a_retry_after_failed_validation_runs_on_one_worker_without_the_gateway() {
        let mut split = task(&["src/a.rs", "src/b.rs"]);
        assert_eq!(
            decide(&split, &coupled(&[])).runs_as,
            ExecutionShape::Coordinator,
            "the first attempt splits"
        );
        split.retry_feedback =
            vec!["Your previous attempt failed validation:\n- Tests: failed".into()];

        let decision = decide(&split, &Coupling::unknown());

        assert_eq!(decision.mode, ExecutionMode::Single);
        assert_eq!(decision.runs_as, ExecutionShape::Worker);
        assert_eq!(decision.reasons, vec![PolicyReason::IntegrationRetry]);
        assert!(decision.unresolved.is_empty(), "nothing for the gateway");
        let plan = crate::execution_plan::compile(&split, &Coupling::unknown());
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].writes, ["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn groups_join_chains_and_keep_path_order() {
        let groups = target_groups(
            &task(&["src/e.rs", "src/c.rs", "src/a.rs", "src/d.rs", "src/b.rs"]),
            &coupled(&[("src/a.rs", "src/c.rs"), ("src/e.rs", "src/c.rs")]),
        );

        assert_eq!(
            groups,
            vec![
                vec!["src/a.rs", "src/c.rs", "src/e.rs"],
                vec!["src/b.rs"],
                vec!["src/d.rs"],
            ]
        );
    }

    #[test]
    fn groups_name_targets_as_the_task_does_and_ignore_foreign_edges() {
        let groups = target_groups(
            &task(&[r"src\a.rs", "src/b.rs"]),
            &coupled(&[("src/a.rs", "src/b.rs"), ("src/x.rs", "src/a.rs")]),
        );

        assert_eq!(groups, vec![vec![r"src\a.rs", "src/b.rs"]]);
    }

    fn refusal(targets: &[&str], coupling: &Coupling) -> Option<DelegationRefusal> {
        let targets: Vec<String> = targets.iter().map(|target| (*target).into()).collect();
        delegation_refusal(&targets, coupling)
    }

    fn join(from: &str, to: &str, kind: JoinKind) -> TargetJoin {
        TargetJoin {
            from: from.into(),
            to: to.into(),
            kind,
        }
    }

    fn indexed(mut coupling: Coupling, files: &[&str]) -> Coupling {
        coupling.indexed = files.iter().map(|file| (*file).into()).collect();
        coupling
    }

    /// I-087 S3: one file, or targets joined into one group, is one agent's
    /// work, and each join that connects the group is named.
    #[test]
    fn a_delegation_of_one_file_or_one_joined_group_is_refused_with_its_joins() {
        let files = |names: &[&str]| names.iter().map(|name| (*name).into()).collect();
        let cases = [
            (
                vec!["src/util.rs"],
                Coupling::unknown(),
                DelegationRefusal::OneFile("src/util.rs".into()),
            ),
            // Separators and duplicates are folded before counting files.
            (
                vec![r"src\util.rs", "src/util.rs"],
                Coupling::unknown(),
                DelegationRefusal::OneFile("src/util.rs".into()),
            ),
            (
                vec!["src/util.rs", "src/lib.rs"],
                indexed(
                    coupled(&[("src/lib.rs", "src/util.rs")]),
                    &["src/lib.rs", "src/util.rs"],
                ),
                DelegationRefusal::OneGroup {
                    files: files(&["src/lib.rs", "src/util.rs"]),
                    joins: vec![join("src/lib.rs", "src/util.rs", JoinKind::Uses)],
                },
            ),
            // A chain is named by the joins that connect it, not every edge.
            (
                vec!["src/a.rs", "src/b.rs", "src/c.rs"],
                coupled(&[
                    ("src/a.rs", "src/b.rs"),
                    ("src/b.rs", "src/c.rs"),
                    ("src/a.rs", "src/c.rs"),
                ]),
                DelegationRefusal::OneGroup {
                    files: files(&["src/a.rs", "src/b.rs", "src/c.rs"]),
                    joins: vec![
                        join("src/a.rs", "src/b.rs", JoinKind::Uses),
                        join("src/b.rs", "src/c.rs", JoinKind::Uses),
                    ],
                },
            ),
            (
                vec!["Cargo.toml", "src/bin/qol.rs"],
                Coupling::unknown(),
                DelegationRefusal::OneGroup {
                    files: files(&["Cargo.toml", "src/bin/qol.rs"]),
                    joins: vec![join("Cargo.toml", "src/bin/qol.rs", JoinKind::Builds)],
                },
            ),
            (
                vec!["src/stats.rs", "src/lib.rs"],
                indexed(Coupling::unknown(), &["src/lib.rs"]),
                DelegationRefusal::OneGroup {
                    files: files(&["src/lib.rs", "src/stats.rs"]),
                    joins: vec![join("src/lib.rs", "src/stats.rs", JoinKind::Declares)],
                },
            ),
        ];
        for (targets, coupling, expected) in cases {
            assert_eq!(refusal(&targets, &coupling), Some(expected), "{targets:?}");
        }
    }

    /// I-087 S3: two groups kept apart, or a lone directory, is accepted;
    /// targets the analysis did not join are not refused as one group.
    #[test]
    fn a_delegation_of_independent_groups_or_one_directory_is_accepted() {
        let cases = [
            (vec!["src/"], Coupling::unknown()),
            (vec!["."], Coupling::unknown()),
            (vec![], Coupling::unknown()),
            (vec!["src/a.rs", "src/b.rs"], coupled(&[])),
            (vec!["src/util.rs", "notes/a.md"], Coupling::unknown()),
            (
                vec!["src/a.rs", "src/b.rs", "src/c.rs"],
                coupled(&[("src/a.rs", "src/b.rs")]),
            ),
            // A module the index read is declared already: no join.
            (
                vec!["src/stats.rs", "src/lib.rs"],
                indexed(coupled(&[]), &["src/lib.rs", "src/stats.rs"]),
            ),
            (
                vec!["src/lib.rs", "src/stats.rs", "notes/a.md"],
                indexed(Coupling::unknown(), &["src/lib.rs"]),
            ),
            // An edge to a file outside the targets joins nothing.
            (
                vec!["src/a.rs", "src/b.rs"],
                coupled(&[("src/a.rs", "src/x.rs"), ("src/x.rs", "src/b.rs")]),
            ),
        ];
        for (targets, coupling) in cases {
            assert_eq!(refusal(&targets, &coupling), None, "{targets:?}");
        }
    }

    #[test]
    fn each_join_reads_as_what_ties_the_files() {
        assert_eq!(
            join("src/lib.rs", "src/util.rs", JoinKind::Uses).to_string(),
            "`src/lib.rs` uses `src/util.rs`"
        );
        assert_eq!(
            join("Cargo.toml", "src/main.rs", JoinKind::Builds).to_string(),
            "`Cargo.toml` builds `src/main.rs`"
        );
        assert_eq!(
            join("src/lib.rs", "src/stats.rs", JoinKind::Declares).to_string(),
            "`src/lib.rs` declares the new module `src/stats.rs`"
        );
    }
}
