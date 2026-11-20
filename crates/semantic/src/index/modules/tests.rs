use std::collections::{BTreeMap, BTreeSet, HashSet};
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
fn dependents_of_many_files_are_each_files_dependents_in_one_pass() {
    let index = workspace();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);

    let asked = BTreeSet::from([A_GRAPH, A_EDGE, "a/src/missing.rs"]);
    let pairs = view.dependents_of(&asked);

    assert_eq!(
        pairs,
        vec![
            (A_GRAPH, A_EDGE),
            (A_EDGE, A_GRAPH),
            (A_LIB, A_GRAPH),
            (A_MAIN, A_GRAPH),
            (B_LIB, A_GRAPH),
            (B_LIB, A_EDGE),
        ]
    );
    // The same pairs `file_dependents` gives one file at a time.
    let mut one_by_one: Vec<(&str, &str)> = [A_GRAPH, A_EDGE]
        .into_iter()
        .flat_map(|named| {
            view.file_dependents(named)
                .unwrap()
                .into_iter()
                .filter_map(move |edge| match edge.node {
                    ModuleNode::File(dependent) => Some((dependent, named)),
                    _ => None,
                })
        })
        .collect();
    one_by_one.sort();
    assert_eq!(pairs, one_by_one);
    assert!(view.dependents_of(&BTreeSet::from([A_MAIN])).is_empty());
}

#[test]
fn dependent_lines_are_the_pairs_of_one_pass_with_each_first_line() {
    let index = workspace();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);
    let asked = BTreeSet::from([A_GRAPH, A_EDGE]);

    let found = view.dependent_lines(&asked);
    let pairs: Vec<(&str, &str)> = found
        .iter()
        .map(|(dependent, named, _)| (*dependent, *named))
        .collect();
    assert_eq!(pairs, view.dependents_of(&asked));
    for (dependent, named, line) in &found {
        let first = view
            .file_dependents(named)
            .unwrap()
            .into_iter()
            .find(|edge| edge.node == ModuleNode::File(dependent))
            .and_then(|edge| edge.sites.first().map(|(_, line)| *line));
        assert_eq!(Some(*line), first, "{dependent} names {named}");
    }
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

const R_LIB: &str = "r/src/lib.rs";
const R_ENGINE: &str = "r/src/engine.rs";
const R_PARTS: &str = "r/src/engine/parts.rs";
const R_SHAPES: &str = "r/src/shapes.rs";
const R_USER: &str = "r/src/user.rs";
const R_C4: &str = "r/src/c4.rs";
const R_LOOPY: &str = "r/src/loopy.rs";
const R_DRILL: &str = "r/src/tools/drill.rs";

/// A crate whose root is a facade: it re-exports a function, a glob, a
/// renamed module, and two names along a chain through `c1` … `c5`.
fn facade() -> CodeIndex {
    let mut files = vec![
        (
            R_LIB.to_owned(),
            r#"mod engine;
mod shapes;
mod user;
mod loopy;
pub use engine::start;
pub use shapes::*;
pub use engine::parts as kit;
use engine::hidden;
pub fn helper() {}
pub use c1::{near, far};
pub use engine as eng;
pub use tools::*;
"#
            .to_owned(),
        ),
        (
            R_ENGINE.to_owned(),
            "pub mod parts;\npub fn start() {}\npub fn hidden() {}\n".to_owned(),
        ),
        (R_PARTS.to_owned(), "pub fn bolt() {}\n".to_owned()),
        (
            R_SHAPES.to_owned(),
            "pub struct Circle;\npub fn helper() {}\n".to_owned(),
        ),
        (
            R_LOOPY.to_owned(),
            "pub use crate::loopy::spin;\n".to_owned(),
        ),
        (
            R_USER.to_owned(),
            r#"use crate::start;
use crate::Circle;
use crate::kit::bolt;
use crate::hidden;
use crate::helper;
fn call() { crate::kit::bolt(); }
use crate::near;
use crate::far;
use crate::loopy::spin;
use crate::eng::parts::bolt;
use crate::drill::spin;
"#
            .to_owned(),
        ),
    ];
    // `c1` … `c3` re-export both names from the next; `c4` defines `near`
    // and re-exports `far` from `c5`, which defines it.
    for hop in 1..=3 {
        files.push((
            format!("r/src/c{hop}.rs"),
            format!("pub use crate::c{}::{{near, far}};\n", hop + 1),
        ));
    }
    files.push((
        R_C4.to_owned(),
        "pub fn near() {}\npub use crate::c5::far;\n".to_owned(),
    ));
    files.push(("r/src/c5.rs".to_owned(), "pub fn far() {}\n".to_owned()));
    files.push(("r/src/tools.rs".to_owned(), "pub mod drill;\n".to_owned()));
    files.push((R_DRILL.to_owned(), "pub fn spin() {}\n".to_owned()));
    let mut index = CodeIndex::new();
    for (path, source) in files {
        let symbols = extract_rust(&source, Duration::from_secs(5)).expect("fixture parses");
        index.insert(path, STAMP, symbols);
    }
    index.set_crates(BTreeMap::from([("r".to_owned(), R_LIB.to_owned())]));
    index
}

#[test]
fn a_path_through_a_re_export_leads_to_the_module_that_defines_its_item() {
    let index = facade();
    let empty = BTreeMap::new();
    let hidden = HashSet::new();
    let view = index.view(&empty, &hidden);

    // A named `pub use` (line 1), a glob's (2), a renamed module, by `use`
    // and by a qualified call (3, 6). A private `use` re-exports nothing,
    // and the root's own item is the root's (4, 5). `near` takes four
    // re-exports to `c4`, which defines it; `far` would take a fifth, past
    // MAX_REEXPORT_HOPS, so it stops at `c4` too (7, 8). A cycle of
    // re-exports ends at the module it cycles through (9). A re-exported
    // module's path walks on into its children (10); the root's own
    // `helper` shadows the one its glob brings (5); a glob brings a child
    // module too (11).
    assert_eq!(MAX_REEXPORT_HOPS, 4);
    assert_eq!(
        edges(view.file_dependencies(R_USER)),
        vec![
            (ModuleNode::File(R_C4), vec![7, 8]),
            (ModuleNode::File(R_ENGINE), vec![1]),
            (ModuleNode::File(R_PARTS), vec![3, 6, 10]),
            (ModuleNode::File(R_LIB), vec![4, 5]),
            (ModuleNode::File(R_LOOPY), vec![9]),
            (ModuleNode::File(R_SHAPES), vec![2]),
            (ModuleNode::File(R_DRILL), vec![11]),
        ]
    );
    assert_eq!(
        edges(view.file_dependents(R_ENGINE)),
        vec![
            (ModuleNode::File(R_LIB), vec![5, 8, 11]),
            (ModuleNode::File(R_USER), vec![1]),
        ]
    );
}
