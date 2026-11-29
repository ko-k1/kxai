//! The Semantic World section of a worker's compiled context (I-060 S3):
//! the definitions in its target files, each with the world version its
//! block last changed at and its latest evidence, marked `STALE` when that
//! evidence predates the block and `UNKNOWN` when there is none.

use koteli_core::world::{EntityKind, EntityTable, Evidence, EvidenceKind, EvidenceOutcome};

/// The most definitions listed before the budget applies.
pub const WORLD_FACT_LINES: usize = 40;

/// The section's first line.
pub const WORLD_FACTS_PREAMBLE: &str = "Semantic World: the definitions in these files, the world version \
    each one's code last changed at, and the latest evidence koteli recorded about it (a statement marked \
    model:<role> quotes a model; STALE evidence predates the code it is about):";

/// What the section says, and what its header notes add.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorldFacts {
    /// The preamble and one line per definition; `None` when no target
    /// holds one.
    pub text: Option<String>,
    /// `STALE:` and `UNKNOWN:` lines for the compiled context's header.
    pub notes: Vec<String>,
}

/// The section for `targets` (`/`-separated project paths) of a task
/// described by `description`.
pub fn world_facts(
    table: &EntityTable,
    evidence: &[Evidence],
    by: &std::collections::HashMap<u64, String>,
    targets: &[String],
    description: &str,
) -> WorldFacts {
    let mut notes = Vec::new();
    for target in targets {
        if !table.entities.values().any(|entity| &entity.path == target) {
            notes.push(format!(
                "UNKNOWN: Semantic World ({target} is not tracked yet)"
            ));
        }
    }
    let mut definitions: Vec<(&String, &koteli_core::world::EntityRecord)> = table
        .entities
        .iter()
        .filter(|(_, entity)| {
            entity.kind == EntityKind::RustSymbol && targets.contains(&entity.path)
        })
        .collect();
    let named = |id: &str| {
        crate::world::entity_names(id)
            .iter()
            .any(|name| crate::world::names_word(description, name))
    };
    // WHY named first, then newest: what the task is about, then what moved
    // most recently, is what the worker most needs if the budget cuts.
    definitions.sort_by(|(a_id, a), (b_id, b)| {
        named(b_id)
            .cmp(&named(a_id))
            .then(b.version.cmp(&a.version))
            .then(a_id.cmp(b_id))
    });
    let mut lines = Vec::new();
    let mut stale = 0;
    for (id, entity) in definitions.into_iter().take(WORLD_FACT_LINES) {
        let latest = evidence
            .iter()
            .rev()
            .find(|item| item.about.iter().any(|about| about == id));
        let fact = match latest {
            None => "UNKNOWN: no evidence recorded".to_owned(),
            Some(item) => {
                let mut fact = format!(
                    "{} {} — {} ({}, v{})",
                    kind(item.kind),
                    outcome(item.outcome),
                    one_line(&item.statement),
                    // WHY the source for a change no task made (I-081 S2).
                    item.task
                        .map(|task| task.to_string())
                        .or_else(|| item.source.clone())
                        .unwrap_or_default(),
                    item.world_version
                );
                if item.provenance != "system" {
                    fact.push_str(&format!(" ({})", item.provenance));
                }
                if item.world_version < entity.version {
                    stale += 1;
                    fact = format!(
                        "STALE: {fact}, before the block changed at v{}",
                        entity.version
                    );
                }
                fact
            }
        };
        let changer = match by.get(&entity.version).map(String::as_str) {
            Some("outside koteli") => " outside koteli".to_owned(),
            Some(by) => format!(" by {by}"),
            None => String::new(),
        };
        lines.push(format!(
            "{} (block changed at v{}{changer}): {fact}",
            display(id),
            entity.version
        ));
    }
    if stale > 0 {
        let definitions = if stale == 1 {
            "1 definition's"
        } else {
            "definitions'"
        };
        let count = if stale == 1 {
            String::new()
        } else {
            format!("{stale} ")
        };
        notes.push(format!(
            "STALE: Semantic World ({count}{definitions} latest evidence predates its code)"
        ));
    }
    WorldFacts {
        text: (!lines.is_empty()).then(|| format!("{WORLD_FACTS_PREAMBLE}\n{}", lines.join("\n"))),
        notes,
    }
}

/// `rust:src/lib.rs::add#function` as `function src/lib.rs::add`.
pub(crate) fn display(id: &str) -> String {
    let body = id.strip_prefix("rust:").unwrap_or(id);
    match body.rsplit_once('#') {
        Some((path, kind)) => format!("{kind} {path}"),
        None => body.to_owned(),
    }
}

fn kind(kind: EvidenceKind) -> &'static str {
    match kind {
        EvidenceKind::Check => "check",
        EvidenceKind::Review => "review",
        EvidenceKind::Commit => "commit",
    }
}

fn outcome(outcome: EvidenceOutcome) -> &'static str {
    match outcome {
        EvidenceOutcome::Passed => "passed",
        EvidenceOutcome::Failed => "failed",
        EvidenceOutcome::Skipped => "skipped",
    }
}

fn one_line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cut: String = joined.chars().take(160).collect();
    if cut.len() < joined.len() {
        cut.push('…');
    }
    cut
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use chrono::Utc;
    use koteli_core::world::EntityRecord;
    use koteli_shared::id::TaskId;

    use super::*;

    fn entity(path: &str, kind: EntityKind, version: u64) -> EntityRecord {
        EntityRecord {
            kind,
            path: path.into(),
            span: None,
            hash: "h".into(),
            version,
        }
    }

    fn evidence(
        about: &str,
        kind: EvidenceKind,
        outcome: EvidenceOutcome,
        version: u64,
        provenance: &str,
    ) -> Evidence {
        Evidence {
            format: 1,
            id: "e".into(),
            kind,
            outcome,
            statement: "TypeCheck\n passed".into(),
            provenance: provenance.into(),
            task: Some(TaskId::new()),
            source: None,
            attempt: 1,
            world_version: version,
            about: vec![about.into()],
            at: Utc::now(),
        }
    }

    fn table() -> EntityTable {
        let mut entities = BTreeMap::new();
        entities.insert(
            "file:src/lib.rs".into(),
            entity("src/lib.rs", EntityKind::File, 9),
        );
        entities.insert(
            "rust:src/lib.rs::add#function".into(),
            entity("src/lib.rs", EntityKind::RustSymbol, 5),
        );
        entities.insert(
            "rust:src/lib.rs::sub#function".into(),
            entity("src/lib.rs", EntityKind::RustSymbol, 9),
        );
        entities.insert(
            "rust:src/lib.rs::mul#function".into(),
            entity("src/lib.rs", EntityKind::RustSymbol, 7),
        );
        entities.insert(
            "rust:src/other.rs::div#function".into(),
            entity("src/other.rs", EntityKind::RustSymbol, 8),
        );
        EntityTable {
            format: 1,
            entities,
        }
    }

    #[test]
    fn definitions_named_first_then_newest_with_their_latest_evidence_and_its_staleness() {
        let log = vec![
            evidence(
                "rust:src/lib.rs::sub#function",
                EvidenceKind::Check,
                EvidenceOutcome::Failed,
                3,
                "system",
            ),
            evidence(
                "rust:src/lib.rs::sub#function",
                EvidenceKind::Review,
                EvidenceOutcome::Failed,
                7,
                "model:reviewer",
            ),
            evidence(
                "rust:src/lib.rs::add#function",
                EvidenceKind::Commit,
                EvidenceOutcome::Passed,
                5,
                "system",
            ),
        ];

        let mut by = std::collections::HashMap::new();
        by.insert(9, "chat chat-1".to_owned());
        by.insert(7, "outside koteli".to_owned());
        let facts = world_facts(
            &table(),
            &log,
            &by,
            &["src/lib.rs".into(), "src/new.rs".into()],
            "Make add saturate.",
        );

        let text = facts.text.expect("a section");
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[0].starts_with(
                "function src/lib.rs::add (block changed at v5): commit passed — TypeCheck passed"
            ),
            "{text}"
        );
        assert!(
            lines[1].starts_with(
                "function src/lib.rs::sub (block changed at v9 by chat chat-1): STALE: review failed"
            ),
            "{text}"
        );
        assert!(
            lines[1].contains("(model:reviewer)")
                && lines[1].ends_with("before the block changed at v9"),
            "{text}"
        );
        assert_eq!(
            lines[2],
            "function src/lib.rs::mul (block changed at v7 outside koteli): UNKNOWN: no evidence recorded"
        );
        assert!(
            !text.contains("div"),
            "another file's definition is left out"
        );
        assert_eq!(
            facts.notes,
            [
                "UNKNOWN: Semantic World (src/new.rs is not tracked yet)",
                "STALE: Semantic World (1 definition's latest evidence predates its code)",
            ]
        );
    }

    #[test]
    fn at_most_forty_definitions_and_none_for_a_file_without_any() {
        let mut entities = BTreeMap::new();
        for index in 0..50 {
            entities.insert(
                format!("rust:src/big.rs::f{index}#function"),
                entity("src/big.rs", EntityKind::RustSymbol, 1),
            );
        }
        entities.insert(
            "file:README.md".into(),
            entity("README.md", EntityKind::File, 1),
        );
        let table = EntityTable {
            format: 1,
            entities,
        };
        let facts = world_facts(&table, &[], &Default::default(), &["src/big.rs".into()], "");
        assert_eq!(facts.text.unwrap().lines().count(), 1 + WORLD_FACT_LINES);
        assert_eq!(
            world_facts(&table, &[], &Default::default(), &["README.md".into()], ""),
            WorldFacts::default()
        );
    }
}
