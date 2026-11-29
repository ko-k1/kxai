//! A worker's assumptions about definitions it relies on and did not
//! change (I-077, [design]).
//!
//! A code worker states one with its `assume` tool and takes it back with
//! `withdraw`. Each is bound to the world version and the entity's version
//! when it was stated, so a later change to that entity can be found by
//! comparing versions. What an attempt assumed is collected in an
//! [`AssumptionTally`] the runtime records with the attempt, whichever way
//! it ends, as it does the questions an attempt asked.
//!
//! [design]: ../../../docs/semantic/cognitive-state.md

use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use koteli_shared::id::TaskId;

use crate::world::{CausalEdge, EntityTable, WorldError};

/// The tool that states an assumption.
pub const ASSUME_TOOL: &str = "assume";

/// The tool that takes one back.
pub const WITHDRAW_TOOL: &str = "withdraw";

/// The most assumptions one attempt keeps open.
///
/// WHY: an assumption is checked against every commit while the attempt
/// runs; a worker that states dozens is listing what it saw, not what it
/// relies on (design decision 2).
pub const MAX_OPEN_ASSUMPTIONS: usize = 20;

/// The longest statement, in characters.
pub const MAX_STATEMENT_CHARS: usize = 200;

/// Where an assumption stands.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum AssumptionState {
    /// Stated and not taken back; nothing has changed its entity since.
    Open,
    /// A change to its entity made it out of date: the world version that
    /// change made, and who made it (`task <id>`, `chat <session>`, `outside
    /// koteli`) when known (I-077 S3).
    Invalidated {
        invalidated_at: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// The worker took it back.
    Withdrawn,
}

impl AssumptionState {
    /// `open`, `invalidated`, or `withdrawn`.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Invalidated { .. } => "invalidated",
            Self::Withdrawn => "withdrawn",
        }
    }
}

/// One assumption, as recorded with the attempt that stated it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Assumption {
    /// `<task>-a<n>`, unique within the task.
    pub id: String,
    /// The entity it is about (`rust:…#kind` or `file:…`).
    pub entity: String,
    /// What the worker assumes, on one line.
    pub statement: String,
    /// The world version current when it was stated.
    pub world_version: u64,
    /// The world version at which the entity's block last changed then.
    pub entity_version: u64,
    #[serde(flatten)]
    pub state: AssumptionState,
    /// The parent task whose worker stated it, for one this attempt was
    /// handed (I-078); absent for its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_task: Option<TaskId>,
    /// The step whose worker stated it, for one a staged step rolled up to
    /// this task (I-078 S3); absent for its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_step: Option<TaskId>,
}

impl Assumption {
    /// `handed`, as the child holds it: open, from `from`.
    pub fn inherited(handed: &koteli_shared::task::HandedAssumption, from: TaskId) -> Self {
        Self {
            id: handed.id.clone(),
            entity: handed.entity.clone(),
            statement: handed.statement.clone(),
            world_version: handed.world_version,
            entity_version: handed.entity_version,
            state: AssumptionState::Open,
            from_task: Some(from),
            from_step: None,
        }
    }

    /// As a parent hands it to a child.
    pub fn handed(&self) -> koteli_shared::task::HandedAssumption {
        koteli_shared::task::HandedAssumption {
            id: self.id.clone(),
            entity: self.entity.clone(),
            statement: self.statement.clone(),
            world_version: self.world_version,
            entity_version: self.entity_version,
        }
    }
}

/// The entities a worker may state assumptions about, and the world version
/// now.
#[async_trait]
pub trait EntityLookup: Send + Sync {
    /// The current world version and every tracked entity.
    async fn entities_now(&self) -> Result<(u64, EntityTable), WorldError>;
}

/// The world as an assumption's invalidation needs it: who made a version,
/// and where its `invalidated_by` edges go (I-077 S3).
#[async_trait]
pub trait AssumptionWorld: EntityLookup {
    /// Who made world version `version` (`task <id>`, `chat <session>`,
    /// `outside koteli`), when the world knows.
    async fn made_by(&self, version: u64) -> Option<String>;
    /// Keep `edges` in the causal graph: assumptions' invalidations
    /// (I-077) and attempts' interruptions (I-079).
    async fn record_edges(&self, edges: Vec<CausalEdge>) -> Result<(), WorldError>;
    /// The id `entity` continues as after its renames or moves, at most
    /// ten links (I-080 S3); `None` when it was never renamed.
    async fn renamed(&self, entity: &str) -> Option<String>;
    /// The entities `content` would hold as `path`, each with its block's
    /// hash, as the world extracts them (I-078 S3: a staged change is not
    /// in the world until its ancestor commits).
    async fn blocks_in(&self, path: &str, content: &[u8]) -> Vec<(String, String)>;
}

/// The world version whose change makes `assumption` out of date in
/// `table`, now at `now`: the entity's own version when its block moved
/// past the one assumed, `now` when the entity vanished; `None` while it
/// holds.
pub fn changed_at(assumption: &Assumption, table: &EntityTable, now: u64) -> Option<u64> {
    match table.entities.get(&assumption.entity) {
        Some(record) if record.version > assumption.entity_version => Some(record.version),
        Some(_) => None,
        None => Some(now),
    }
}

/// Why each of `assumptions` keeps an attempt from committing, checked
/// against `table` at `now`: invalidated and neither restated nor
/// withdrawn, or open while its entity moved on (a notice missed) — the
/// `assumptions` check (design decision 6).
///
/// WHY versions, not states alone: the attempt's worker may have ended
/// before a commit changed the entity, so no notice marked it.
pub fn unresolved(assumptions: &[Assumption], table: &EntityTable, now: u64) -> Vec<String> {
    assumptions
        .iter()
        .filter_map(|assumption| {
            let at = match &assumption.state {
                AssumptionState::Withdrawn => return None,
                AssumptionState::Invalidated { invalidated_at, .. } => *invalidated_at,
                AssumptionState::Open => changed_at(assumption, table, now)?,
            };
            let by = match &assumption.state {
                AssumptionState::Invalidated { by: Some(by), .. } => format!(" by {by}"),
                _ => String::new(),
            };
            let step = assumption
                .from_step
                .map(|step| format!(" assumed by step {step}"))
                .unwrap_or_default();
            Some(format!(
                "{} \"{}\"{step} (changed at world v{at}{by})",
                display_entity(&assumption.entity),
                assumption.statement
            ))
        })
        .collect()
}

/// `entity` without its `rust:` or `file:` prefix, as a worker names it.
pub fn display_entity(entity: &str) -> &str {
    entity
        .strip_prefix("rust:")
        .or_else(|| entity.strip_prefix("file:"))
        .unwrap_or(entity)
}

/// The causal edge recording that `assumption` was invalidated at
/// `version`: `assumption:<id>` `invalidated_by` `world:<version>`.
pub fn invalidation_edge(
    assumption: &Assumption,
    version: u64,
    at: chrono::DateTime<chrono::Utc>,
) -> CausalEdge {
    CausalEdge::new(
        format!("assumption:{}", assumption.id),
        crate::world::CausalKind::InvalidatedBy,
        format!("world:{version}"),
        at,
    )
}

/// The causal edge recording that `assumption` was invalidated by `task`'s
/// staged change: `assumption:<id>` `invalidated_by` `task:<id>` (I-078 S3).
pub fn invalidation_by_task_edge(
    assumption: &Assumption,
    task: TaskId,
    at: chrono::DateTime<chrono::Utc>,
) -> CausalEdge {
    CausalEdge::new(
        format!("assumption:{}", assumption.id),
        crate::world::CausalKind::InvalidatedBy,
        format!("task:{task}"),
        at,
    )
}

/// The id of the entity `about` names in `table`: a full id (`rust:…` or
/// `file:…`), `<path>::<name>` with an optional `#<kind>`, or a whole
/// `<path>`. Paths are project-relative.
///
/// # Errors
///
/// What to tell the worker when `about` names no tracked entity, or names
/// several (listing them, so it can pick one).
pub fn resolve(table: &EntityTable, about: &str) -> Result<String, String> {
    let about = about.trim().replace('\\', "/");
    let about = about.strip_prefix("./").unwrap_or(&about);
    if about.is_empty() {
        return Err("`about` is empty: name a definition as <path>::<name>, or a file".into());
    }
    if about.starts_with("rust:") || about.starts_with("file:") {
        return if table.entities.contains_key(about) {
            Ok(about.to_owned())
        } else {
            Err(format!("{about} is not tracked by the Semantic World"))
        };
    }
    if !about.contains("::") {
        let id = format!("file:{about}");
        return if table.entities.contains_key(&id) {
            Ok(id)
        } else {
            Err(format!("{about} is not a file the Semantic World tracks"))
        };
    }
    let (body, kind) = match about.split_once('#') {
        Some((body, kind)) => (body, Some(kind)),
        None => (about, None),
    };
    let matching: Vec<&String> = table
        .entities
        .keys()
        .filter(|id| {
            id.strip_prefix("rust:")
                .and_then(|rest| rest.split_once('#'))
                .is_some_and(|(id_body, id_kind)| {
                    id_body == body && kind.is_none_or(|kind| kind == id_kind)
                })
        })
        .collect();
    match matching.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!(
            "{about} names no definition the Semantic World tracks (a non-test Rust \
             definition, as <path>::<name>, or a whole file as <path>)"
        )),
        several => Err(format!(
            "{about} names several definitions; add the kind: {}",
            several
                .iter()
                .map(|id| id.strip_prefix("rust:").unwrap_or(id))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The highest `<n>` of the `<task>-a<n>` ids in `assumptions`, so the
/// next attempt numbers on from it; 0 for none.
///
/// WHY not inherited ones: they keep their parent's ids.
pub fn highest_number(assumptions: &[Assumption]) -> usize {
    assumptions
        .iter()
        .filter(|assumption| assumption.from_task.is_none())
        .filter_map(|assumption| assumption.id.rsplit_once("-a")?.1.parse().ok())
        .max()
        .unwrap_or(0)
}

/// The assumptions one attempt stated, shared between its tools and the
/// runtime, which records them however the attempt ends.
#[derive(Debug, Clone)]
pub struct AssumptionTally {
    inner: Arc<Mutex<TallyState>>,
}

#[derive(Debug)]
struct TallyState {
    task: TaskId,
    /// The number the next new assumption takes.
    next: usize,
    assumptions: Vec<Assumption>,
}

impl AssumptionTally {
    /// An empty tally for an attempt of `task`, whose earlier attempts
    /// stated `earlier` assumptions in all.
    pub fn new(task: TaskId, earlier: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TallyState {
                task,
                next: earlier + 1,
                assumptions: Vec::new(),
            })),
        }
    }

    /// A tally for a fresh attempt of a task that was handed `handoff`: it
    /// starts holding the handed assumptions as open (I-078 decision 4).
    ///
    /// WHY every fresh attempt, not only the first: they are the parent's
    /// reliance, not something an earlier attempt of this task concluded.
    pub fn handed(
        task: TaskId,
        earlier: usize,
        handoff: Option<&koteli_shared::task::Handoff>,
    ) -> Self {
        let tally = Self::new(task, earlier);
        if let Some(handoff) = handoff {
            tally.lock().assumptions = handoff
                .assumptions
                .iter()
                .map(|handed| Assumption::inherited(handed, handoff.from))
                .collect();
        }
        tally
    }

    /// The assumptions not withdrawn, as a parent hands them to a child.
    pub fn handed_down(&self) -> Vec<koteli_shared::task::HandedAssumption> {
        self.lock()
            .assumptions
            .iter()
            .filter(|assumption| assumption.state == AssumptionState::Open)
            .map(Assumption::handed)
            .collect()
    }

    /// A tally for an attempt that continues an earlier one: it keeps that
    /// attempt's open and invalidated assumptions, with their ids.
    ///
    /// WHY not withdrawn ones: the continued attempt took them back already;
    /// they stay in the earlier attempt's record.
    pub fn continuing(task: TaskId, earlier: usize, kept: &[Assumption]) -> Self {
        let tally = Self::new(task, earlier);
        // WHY not rolled-up ones: a continued attempt cannot restate or
        // withdraw a step's assumption, and its steps roll theirs up again
        // when they run again (I-078 S3).
        tally.lock().assumptions = kept
            .iter()
            .filter(|assumption| {
                assumption.state != AssumptionState::Withdrawn && assumption.from_step.is_none()
            })
            .cloned()
            .collect();
        tally
    }

    /// Add what a staged step `step` assumed, as this task's, marked
    /// `from_step` (I-078 decision 5); one rolled up from a step of its own
    /// keeps that step.
    pub fn roll_up(&self, step: TaskId, assumptions: Vec<Assumption>) {
        let mut state = self.lock();
        for mut assumption in assumptions {
            assumption.from_step.get_or_insert(step);
            assumption.from_task = None;
            state.assumptions.retain(|held| held.id != assumption.id);
            state.assumptions.push(assumption);
        }
    }

    /// Record that the worker assumes `statement` about `entity`, which last
    /// changed at `entity_version`, at `world_version`. An assumption about
    /// the same entity that is not withdrawn is replaced, keeping its id.
    ///
    /// # Errors
    ///
    /// What to tell the worker when the statement is empty or too long, or
    /// [`MAX_OPEN_ASSUMPTIONS`] are already open.
    pub fn state(
        &self,
        entity: String,
        statement: &str,
        world_version: u64,
        entity_version: u64,
    ) -> Result<Assumption, String> {
        let statement = statement.split_whitespace().collect::<Vec<_>>().join(" ");
        if statement.is_empty() {
            return Err("`statement` is empty: say what you rely on".into());
        }
        let length = statement.chars().count();
        if length > MAX_STATEMENT_CHARS {
            return Err(format!(
                "`statement` is {length} characters; keep it to {MAX_STATEMENT_CHARS}"
            ));
        }
        let mut state = self.lock();
        if let Some(existing) = state.assumptions.iter_mut().find(|assumption| {
            assumption.entity == entity
                && assumption.state != AssumptionState::Withdrawn
                && assumption.from_step.is_none()
        }) {
            existing.statement = statement;
            existing.world_version = world_version;
            existing.entity_version = entity_version;
            existing.state = AssumptionState::Open;
            return Ok(existing.clone());
        }
        let open = state
            .assumptions
            .iter()
            .filter(|assumption| {
                assumption.state != AssumptionState::Withdrawn && assumption.from_step.is_none()
            })
            .count();
        if open >= MAX_OPEN_ASSUMPTIONS {
            return Err(format!(
                "{MAX_OPEN_ASSUMPTIONS} assumptions are open; withdraw one first, or state only \
                 what your change relies on"
            ));
        }
        let assumption = Assumption {
            id: format!("{}-a{}", state.task, state.next),
            entity,
            statement,
            world_version,
            entity_version,
            state: AssumptionState::Open,
            from_task: None,
            from_step: None,
        };
        state.next += 1;
        state.assumptions.push(assumption.clone());
        Ok(assumption)
    }

    /// Take back the assumption about `entity`.
    ///
    /// # Errors
    ///
    /// What to tell the worker when it holds none about `entity`.
    pub fn withdraw(&self, entity: &str) -> Result<Assumption, String> {
        let mut state = self.lock();
        let Some(existing) = state.assumptions.iter_mut().find(|assumption| {
            assumption.entity == entity
                && assumption.state != AssumptionState::Withdrawn
                && assumption.from_step.is_none()
        }) else {
            return Err(format!("you hold no assumption about {entity}"));
        };
        existing.state = AssumptionState::Withdrawn;
        Ok(existing.clone())
    }

    /// Mark each open assumption whose entity changed in `table`, now at
    /// `now`, invalidated ([`changed_at`]); the ones newly marked. Who made
    /// the change is named afterwards ([`Self::attribute`]).
    ///
    /// WHY only open ones: an invalidated one already waits for the worker,
    /// and its first cause is the one it was told.
    pub fn invalidate_changed(&self, table: &EntityTable, now: u64) -> Vec<Assumption> {
        let mut state = self.lock();
        let mut marked = Vec::new();
        for assumption in state
            .assumptions
            .iter_mut()
            .filter(|assumption| assumption.state == AssumptionState::Open)
        {
            if let Some(at) = changed_at(assumption, table, now) {
                assumption.state = AssumptionState::Invalidated {
                    invalidated_at: at,
                    by: None,
                };
                marked.push(assumption.clone());
            }
        }
        marked
    }

    /// Move the open assumption about `from` to `to`, whose block last
    /// changed at `entity_version`, keeping its id and statement (I-080
    /// decision 3); the moved one, or `None` when none is open about `from`.
    ///
    /// WHY open stays open: the rename changed the name, not what the
    /// worker relied on, which the name-masked match checked.
    pub fn follow(&self, from: &str, to: &str, entity_version: u64) -> Option<Assumption> {
        let mut state = self.lock();
        let assumption = state.assumptions.iter_mut().find(|assumption| {
            assumption.entity == from
                && assumption.state == AssumptionState::Open
                && assumption.from_step.is_none()
        })?;
        assumption.entity = to.to_owned();
        assumption.entity_version = entity_version;
        Some(assumption.clone())
    }

    /// Name who made the change that invalidated `id` at `version`.
    pub fn attribute(&self, id: &str, version: u64, by: String) {
        let mut state = self.lock();
        if let Some(assumption) = state.assumptions.iter_mut().find(|a| a.id == id)
            && let AssumptionState::Invalidated {
                invalidated_at,
                by: who @ None,
            } = &mut assumption.state
            && *invalidated_at == version
        {
            *who = Some(by);
        }
    }

    /// Whether the attempt holds no assumption.
    pub fn is_empty(&self) -> bool {
        self.lock().assumptions.is_empty()
    }

    /// The assumptions so far, in the order first stated.
    pub fn snapshot(&self) -> Vec<Assumption> {
        self.lock().assumptions.clone()
    }

    fn lock(&self) -> MutexGuard<'_, TallyState> {
        // WHY recover: the list holds plain values, and a panic elsewhere
        // must not lose what the attempt assumed.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{EntityKind, EntityRecord};
    use std::collections::BTreeMap;

    fn table(ids: &[&str]) -> EntityTable {
        EntityTable {
            format: crate::world::WORLD_FORMAT_VERSION,
            entities: ids
                .iter()
                .map(|id| {
                    let kind = if id.starts_with("file:") {
                        EntityKind::File
                    } else {
                        EntityKind::RustSymbol
                    };
                    (
                        (*id).to_owned(),
                        EntityRecord {
                            kind,
                            path: "src/lib.rs".into(),
                            span: None,
                            hash: "h".into(),
                            version: 3,
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn a_name_resolves_to_the_one_entity_it_names() {
        let table = table(&[
            "file:src/lib.rs",
            "rust:src/lib.rs::Calc#struct",
            "rust:src/lib.rs::Calc#impl",
            "rust:src/lib.rs::Calc::add#method",
            "rust:src/lib.rs::parse#function",
        ]);
        let cases = [
            ("src/lib.rs::parse", Ok("rust:src/lib.rs::parse#function")),
            (
                "./src/lib.rs::Calc::add",
                Ok("rust:src/lib.rs::Calc::add#method"),
            ),
            ("src\\lib.rs::parse", Ok("rust:src/lib.rs::parse#function")),
            (
                "src/lib.rs::Calc#struct",
                Ok("rust:src/lib.rs::Calc#struct"),
            ),
            ("src/lib.rs", Ok("file:src/lib.rs")),
            (
                "rust:src/lib.rs::parse#function",
                Ok("rust:src/lib.rs::parse#function"),
            ),
        ];
        for (about, expected) in cases {
            assert_eq!(
                resolve(&table, about).as_deref(),
                expected.map_err(|_: ()| String::new()).as_deref(),
                "{about}"
            );
        }
    }

    #[test]
    fn a_name_that_is_untracked_or_ambiguous_is_refused_with_why() {
        let table = table(&[
            "file:src/lib.rs",
            "rust:src/lib.rs::Calc#struct",
            "rust:src/lib.rs::Calc#impl",
        ]);
        let ambiguous = resolve(&table, "src/lib.rs::Calc").unwrap_err();
        assert!(ambiguous.contains("several"), "{ambiguous}");
        assert!(ambiguous.contains("src/lib.rs::Calc#struct"), "{ambiguous}");
        assert!(ambiguous.contains("src/lib.rs::Calc#impl"), "{ambiguous}");
        for about in [
            "src/lib.rs::missing",
            "src/other.rs",
            "rust:src/lib.rs::x#function",
            " ",
        ] {
            assert!(resolve(&table, about).is_err(), "{about}");
        }
    }

    #[test]
    fn an_assumption_is_numbered_per_task_and_restating_it_keeps_its_id() {
        let task = TaskId::new();
        let tally = AssumptionTally::new(task, 2);
        let first = tally
            .state("rust:a#function".into(), "  returns   Result ", 7, 3)
            .unwrap();
        assert_eq!(first.id, format!("{task}-a3"));
        assert_eq!(first.statement, "returns Result");
        assert_eq!((first.world_version, first.entity_version), (7, 3));
        let again = tally
            .state("rust:a#function".into(), "returns Option", 9, 8)
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!((again.world_version, again.entity_version), (9, 8));
        let second = tally.state("file:b".into(), "is unused", 9, 1).unwrap();
        assert_eq!(second.id, format!("{task}-a4"));
        assert_eq!(tally.snapshot().len(), 2);
        assert_eq!(
            tally.withdraw("rust:a#function").unwrap().state,
            AssumptionState::Withdrawn
        );
        let states: Vec<&str> = tally.snapshot().iter().map(|a| a.state.label()).collect();
        assert_eq!(states, ["withdrawn", "open"]);
    }

    #[test]
    fn statements_past_the_bounds_and_unheld_withdrawals_are_refused() {
        let tally = AssumptionTally::new(TaskId::new(), 0);
        assert!(tally.state("file:a".into(), "   ", 1, 1).is_err());
        let long = "x".repeat(MAX_STATEMENT_CHARS + 1);
        assert!(
            tally
                .state("file:a".into(), &long, 1, 1)
                .unwrap_err()
                .contains("characters")
        );
        assert!(tally.withdraw("file:a").is_err());
        for n in 0..MAX_OPEN_ASSUMPTIONS {
            tally.state(format!("file:{n}"), "holds", 1, 1).unwrap();
        }
        let full = tally.state("file:extra".into(), "holds", 1, 1).unwrap_err();
        assert!(full.contains("withdraw one"), "{full}");
        // A withdrawn one frees its place.
        tally.withdraw("file:0").unwrap();
        assert!(tally.state("file:extra".into(), "holds", 1, 1).is_ok());
    }

    #[test]
    fn a_continuing_attempt_keeps_what_was_not_withdrawn_with_its_ids() {
        let task = TaskId::new();
        let earlier = AssumptionTally::new(task, 0);
        earlier.state("file:a".into(), "holds", 1, 1).unwrap();
        earlier.state("file:b".into(), "holds", 1, 1).unwrap();
        earlier.withdraw("file:b").unwrap();
        let kept = earlier.snapshot();
        let tally = AssumptionTally::continuing(task, kept.len(), &kept);
        let snapshot = tally.snapshot();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].id, format!("{task}-a1"));
        let next = tally.state("file:c".into(), "holds", 2, 1).unwrap();
        assert_eq!(next.id, format!("{task}-a3"));
    }

    #[test]
    fn a_changed_or_vanished_entity_invalidates_only_open_assumptions_once() {
        let task = TaskId::new();
        let tally = AssumptionTally::new(task, 0);
        // `table` holds every entity at version 3.
        let mut table = table(&["file:src/lib.rs", "rust:src/lib.rs::parse#function"]);
        tally
            .state("rust:src/lib.rs::parse#function".into(), "holds", 3, 3)
            .unwrap();
        tally
            .state("file:src/lib.rs".into(), "holds", 3, 3)
            .unwrap();
        tally
            .state("file:src/gone.rs".into(), "holds", 3, 1)
            .unwrap();
        tally.withdraw("file:src/gone.rs").unwrap();
        assert!(
            tally.invalidate_changed(&table, 3).is_empty(),
            "nothing moved"
        );

        table
            .entities
            .get_mut("rust:src/lib.rs::parse#function")
            .unwrap()
            .version = 5;
        table.entities.remove("file:src/lib.rs");
        let marked = tally.invalidate_changed(&table, 6);
        let at: Vec<(&str, &AssumptionState)> = marked
            .iter()
            .map(|assumption| (assumption.entity.as_str(), &assumption.state))
            .collect();
        let invalidated = |at| AssumptionState::Invalidated {
            invalidated_at: at,
            by: None,
        };
        assert_eq!(
            at,
            [
                ("rust:src/lib.rs::parse#function", &invalidated(5)),
                // Vanished: the version now.
                ("file:src/lib.rs", &invalidated(6)),
            ]
        );
        assert!(
            tally.invalidate_changed(&table, 7).is_empty(),
            "an invalidated one is told once"
        );
        tally.attribute(&format!("{task}-a1"), 5, "task t2".into());
        tally.attribute(&format!("{task}-a2"), 5, "wrong version".into());
        let states: Vec<AssumptionState> = tally.snapshot().into_iter().map(|a| a.state).collect();
        assert_eq!(
            states[..2],
            [
                AssumptionState::Invalidated {
                    invalidated_at: 5,
                    by: Some("task t2".into())
                },
                invalidated(6),
            ]
        );

        let unresolved = unresolved(&tally.snapshot(), &table, 7);
        assert_eq!(
            unresolved,
            [
                "src/lib.rs::parse#function \"holds\" (changed at world v5 by task t2)",
                "src/lib.rs \"holds\" (changed at world v6)",
            ]
        );
        // Restated at the current version, it no longer refuses the commit.
        tally
            .state("rust:src/lib.rs::parse#function".into(), "holds", 7, 5)
            .unwrap();
        tally.withdraw("file:src/lib.rs").unwrap();
        assert!(super::unresolved(&tally.snapshot(), &table, 7).is_empty());
    }

    #[test]
    fn a_handed_tally_holds_the_parents_assumptions_and_numbers_its_own() {
        let parent = TaskId::new();
        let child = TaskId::new();
        let parents = AssumptionTally::new(parent, 0);
        parents
            .state("file:src/a.rs".into(), "holds", 4, 2)
            .unwrap();
        parents.state("file:src/b.rs".into(), "gone", 4, 2).unwrap();
        parents.withdraw("file:src/b.rs").unwrap();
        let handed = parents.handed_down();
        assert_eq!(handed.len(), 1, "only open ones are handed");

        let handoff = koteli_shared::task::Handoff {
            from: parent,
            assumptions: handed,
            ..Default::default()
        };
        let tally = AssumptionTally::handed(child, 0, Some(&handoff));
        let own = tally.state("file:src/c.rs".into(), "holds", 5, 5).unwrap();
        let held = tally.snapshot();
        assert_eq!(held.len(), 2);
        assert_eq!(held[0].id, format!("{parent}-a1"), "keeps its parent's id");
        assert_eq!(held[0].from_task, Some(parent));
        assert_eq!(held[0].state, AssumptionState::Open);
        assert_eq!(own.id, format!("{child}-a1"));
        assert_eq!(
            highest_number(&held),
            1,
            "inherited ids are not numbered on"
        );
        assert!(AssumptionTally::handed(child, 0, None).is_empty());
    }

    #[test]
    fn a_recorded_assumption_reads_back_with_its_state() {
        let assumption = Assumption {
            id: "t-a1".into(),
            entity: "file:a".into(),
            statement: "holds".into(),
            world_version: 4,
            entity_version: 2,
            state: AssumptionState::Invalidated {
                invalidated_at: 6,
                by: Some("task t2".into()),
            },
            from_task: None,
            from_step: None,
        };
        let json = serde_json::to_value(&assumption).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"id": "t-a1", "entity": "file:a", "statement": "holds",
                "world_version": 4, "entity_version": 2, "state": "invalidated",
                "invalidated_at": 6, "by": "task t2"})
        );
        assert_eq!(
            serde_json::from_value::<Assumption>(json).unwrap(),
            assumption
        );
    }
}
