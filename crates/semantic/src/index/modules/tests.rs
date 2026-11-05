use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use super::*;
use crate::extract_rust;
use crate::index::{CodeIndex, FileStamp};

const STAMP: FileStamp = FileStamp {
    len: 0,
    modified: 0,
};

const A_LIB: &str = "a/src/lib.rs";
const A_GRAPH: &str = "a/src/graph.rs";
const A_EDGE: &str = "a/src/graph/edge/mod.rs";
const A_MAIN: &str = "a/src/main.rs";
const B_LIB: &str = "b/src/lib.rs";
const B_TEST: &str = "b/tests/it.rs";

fn workspace() -> CodeIndex {
    let files = [
        (
            A_LIB,
            r#"pub mod graph;
use graph::Node;
use std::collections::HashMap;
pub mod util {
    pub fn helper() {}
}
use util::helper;
"#,
        ),
        (
            A_GRAPH,
            r#"pub mod edge;
pub struct Node;
use crate::util::helper;
use Kind::*;
fn build() {
    use self::edge::weight;
    crate::util::helper();
    Vec::<u8>::new();
    Node::default();
}
"#,
        ),
        (
            A_EDGE,
            r#"use super::*;
pub fn weight() {}
use self::weight as w;
"#,
        ),
        (
            A_MAIN,
            r#"use a::graph;
fn main() {}
"#,
        ),
        (
            B_LIB,
            r#"use alpha::graph::edge::weight;
use serde::Serialize;
use a::graph as g;
use g::edge;
fn run() {
    a::util::helper();
    g::Node::default();
}
"#,
        ),
        (
            B_TEST,
            r#"use b::run;
"#,
        ),
    ];
    let mut index = CodeIndex::new();
    for (path, source) in files {
        let symbols = extract_rust(source, Duration::from_secs(5)).expect("fixture parses");
        index.insert(path.to_owned(), STAMP, symbols);
    }
    index.set_crates(BTreeMap::from([
        ("a".to_owned(), A_LIB.to_owned()),
        ("b".to_owned(), B_LIB.to_owned()),
    ]));
    index.set_aliases(BTreeMap::from([(
        "b/src/".to_owned(),
        BTreeMap::from([("alpha".to_owned(), A_LIB.to_owned())]),
    )]));
    index
}

fn edges(found: Option<Vec<ModuleEdge<'_>>>) -> Vec<(ModuleNode<'_>, Vec<usize>)> {
    found
        .expect("the index holds the queried module")
        .into_iter()
        .map(|edge| {
            (
                edge.node,
                edge.sites.into_iter().map(|(_, line)| line).collect(),
            )
        })
        .collect()
}

#[test]
fn a_files_paths_lead_to_the_files_of_the_modules_they_name() {
    let index = workspace();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);

    // `graph::Node` is a child module's path; `std` is no file of the index;
    // `util::helper` names the root's own inline `mod`, not a crate `util`.
    assert_eq!(
        edges(view.file_dependencies(A_LIB)),
        vec![
            (ModuleNode::File(A_GRAPH), vec![2]),
            (ModuleNode::External("std"), vec![3]),
        ]
    );
    // `crate::util` is an inline `mod` of the root; `self::edge` is a child
    // file, from inside a function; the call through `crate::` counts, and
    // neither the type-led `use Kind::*` nor the calls through a type do.
    assert_eq!(
        edges(view.file_dependencies(A_GRAPH)),
        vec![
            (ModuleNode::File(A_EDGE), vec![6]),
            (ModuleNode::File(A_LIB), vec![3, 7]),
        ]
    );
    // `super` from `graph/edge/mod.rs` is `graph.rs`.
    assert_eq!(
        edges(view.file_dependencies(A_EDGE)),
        vec![(ModuleNode::File(A_GRAPH), vec![1])]
    );
    // A renamed dependency, a crate name, a name another `use` brought in,
    // and a call through a crate name all lead into crate `a`; a call
    // through the imported `g` repeats its `use` and is not counted again.
    assert_eq!(
        edges(view.file_dependencies(B_LIB)),
        vec![
            (ModuleNode::File(A_GRAPH), vec![3]),
            (ModuleNode::File(A_EDGE), vec![1, 4]),
            (ModuleNode::File(A_LIB), vec![6]),
            (ModuleNode::External("serde"), vec![2]),
        ]
    );
    assert_eq!(view.file_dependencies("a/src/missing.rs"), None);
}

#[test]
fn a_files_dependents_are_the_files_whose_paths_lead_to_it() {
    let index = workspace();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);

    assert_eq!(
        edges(view.file_dependents(A_GRAPH)),
        vec![
            (ModuleNode::File(A_EDGE), vec![1]),
            (ModuleNode::File(A_LIB), vec![2]),
            (ModuleNode::File(A_MAIN), vec![1]),
            (ModuleNode::File(B_LIB), vec![3]),
        ]
    );
    // `graph/edge/mod.rs` naming itself is no dependent of its own.
    assert_eq!(
        edges(view.file_dependents(A_EDGE)),
        vec![
            (ModuleNode::File(A_GRAPH), vec![6]),
            (ModuleNode::File(B_LIB), vec![1, 4]),
        ]
    );
    assert_eq!(
        edges(view.file_dependents(A_LIB)),
        vec![
            (ModuleNode::File(A_GRAPH), vec![3, 7]),
            (ModuleNode::File(B_LIB), vec![6]),
        ]
    );
}

#[test]
fn crates_depend_on_the_crates_their_files_paths_lead_into() {
    let index = workspace();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);

    // `src/main.rs` beside `src/lib.rs` is the same package: its path into
    // `a` stays inside. A file outside `src` belongs to no crate root.
    assert_eq!(
        edges(view.crate_dependencies(A_LIB)),
        vec![(ModuleNode::External("std"), vec![3])]
    );
    assert_eq!(
        edges(view.crate_dependencies(B_LIB)),
        vec![
            (ModuleNode::Crate(A_LIB), vec![1, 3, 4, 6]),
            (ModuleNode::External("serde"), vec![2]),
        ]
    );
    assert_eq!(
        edges(view.crate_dependents(A_LIB)),
        vec![(ModuleNode::Crate(B_LIB), vec![1, 3, 4, 6])]
    );
    assert_eq!(edges(view.crate_dependents(B_LIB)), vec![]);
    assert_eq!(view.crate_dependencies(A_GRAPH), None, "not a crate root");

    assert_eq!(view.crate_named("a"), Some(A_LIB));
    assert_eq!(view.crate_name(B_LIB), Some("b"));
    assert_eq!(view.crate_root_of(A_EDGE), Some(A_LIB));
    assert_eq!(view.crate_root_of(B_TEST), None);
}

#[test]
fn an_overlay_answers_with_the_readers_own_paths() {
    let index = workspace();
    let overlay = BTreeMap::from([(
        A_EDGE.to_owned(),
        extract_rust("use crate::util::helper;\n", Duration::from_secs(5)).unwrap(),
    )]);
    let hidden = HashSet::from([A_MAIN.to_owned()]);
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        edges(view.file_dependencies(A_EDGE)),
        vec![(ModuleNode::File(A_LIB), vec![1])]
    );
    assert_eq!(
        edges(view.file_dependents(A_GRAPH)),
        vec![
            (ModuleNode::File(A_LIB), vec![2]),
            (ModuleNode::File(B_LIB), vec![3]),
        ]
    );
}
