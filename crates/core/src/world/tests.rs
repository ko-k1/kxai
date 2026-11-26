use super::*;

fn found(id: &str, hash: &str, span: Option<(usize, usize)>) -> FoundEntity {
    FoundEntity {
        id: id.into(),
        kind: if span.is_some() {
            EntityKind::RustSymbol
        } else {
            EntityKind::File
        },
        span,
        hash: hash.into(),
    }
}

#[test]
fn a_changed_block_takes_the_new_version_and_an_unchanged_one_keeps_its_own() {
    let mut table = EntityTable::default();
    let first = advance(
        &mut table,
        "src/lib.rs",
        vec![
            found("file:src/lib.rs", "f1", None),
            found("rust:src/lib.rs::add#function", "a1", Some((1, 1))),
            found("rust:src/lib.rs::sub#function", "s1", Some((3, 3))),
        ],
        1,
    );
    assert_eq!(first.len(), 3, "every entity is new at v1");

    let second = advance(
        &mut table,
        "src/lib.rs",
        vec![
            found("file:src/lib.rs", "f2", None),
            found("rust:src/lib.rs::add#function", "a2", Some((2, 2))),
            found("rust:src/lib.rs::sub#function", "s1", Some((5, 5))),
        ],
        2,
    );

    assert_eq!(second, ["file:src/lib.rs", "rust:src/lib.rs::add#function"]);
    let sub = &table.entities["rust:src/lib.rs::sub#function"];
    assert_eq!(
        (sub.version, sub.span),
        (1, Some((5, 5))),
        "moved, not changed"
    );
    assert_eq!(table.entities["rust:src/lib.rs::add#function"].version, 2);
}

#[test]
fn a_renamed_definition_is_a_new_entity_and_the_old_one_vanishes() {
    let mut table = EntityTable::default();
    advance(
        &mut table,
        "src/lib.rs",
        vec![found("rust:src/lib.rs::add#function", "a", Some((1, 1)))],
        1,
    );
    advance(
        &mut table,
        "src/other.rs",
        vec![found("file:src/other.rs", "o", None)],
        1,
    );

    let changed = advance(
        &mut table,
        "src/lib.rs",
        vec![found("rust:src/lib.rs::plus#function", "a", Some((1, 1)))],
        2,
    );

    assert_eq!(
        changed,
        [
            "rust:src/lib.rs::add#function",
            "rust:src/lib.rs::plus#function"
        ]
    );
    assert!(!table.entities.contains_key("rust:src/lib.rs::add#function"));
    assert!(
        table.entities.contains_key("file:src/other.rs"),
        "other files are untouched"
    );
}
