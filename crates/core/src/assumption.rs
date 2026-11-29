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

use crate::world::{EntityTable, WorldError};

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
    /// change made.
    Invalidated { invalidated_at: u64 },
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
}

/// The entities a worker may state assumptions about, and the world version
/// now.
#[async_trait]
pub trait EntityLookup: Send + Sync {
    /// The current world version and every tracked entity.
    async fn entities_now(&self) -> Result<(u64, EntityTable), WorldError>;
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
pub fn highest_number(assumptions: &[Assumption]) -> usize {
    assumptions
        .iter()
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

    /// A tally for an attempt that continues an earlier one: it keeps that
    /// attempt's open and invalidated assumptions, with their ids.
    ///
    /// WHY not withdrawn ones: the continued attempt took them back already;
    /// they stay in the earlier attempt's record.
    pub fn continuing(task: TaskId, earlier: usize, kept: &[Assumption]) -> Self {
        let tally = Self::new(task, earlier);
        tally.lock().assumptions = kept
            .iter()
            .filter(|assumption| assumption.state != AssumptionState::Withdrawn)
            .cloned()
            .collect();
        tally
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
            assumption.entity == entity && assumption.state != AssumptionState::Withdrawn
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
            .filter(|assumption| assumption.state != AssumptionState::Withdrawn)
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
            assumption.entity == entity && assumption.state != AssumptionState::Withdrawn
        }) else {
            return Err(format!("you hold no assumption about {entity}"));
        };
        existing.state = AssumptionState::Withdrawn;
        Ok(existing.clone())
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
    fn a_recorded_assumption_reads_back_with_its_state() {
        let assumption = Assumption {
            id: "t-a1".into(),
            entity: "file:a".into(),
            statement: "holds".into(),
            world_version: 4,
            entity_version: 2,
            state: AssumptionState::Invalidated { invalidated_at: 6 },
        };
        let json = serde_json::to_value(&assumption).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"id": "t-a1", "entity": "file:a", "statement": "holds",
                "world_version": 4, "entity_version": 2, "state": "invalidated",
                "invalidated_at": 6})
        );
        assert_eq!(
            serde_json::from_value::<Assumption>(json).unwrap(),
            assumption
        );
    }
}
