use std::time::Duration;

use super::*;
use crate::extract_rust;

const STAMP: FileStamp = FileStamp {
    len: 0,
    modified: 0,
};

const PARSER: &str = r#"pub struct Parser;
impl Parser {
    pub fn new() -> Self { Self::build() }
    fn build() -> Self { helper(); Parser }
    pub fn run(&self) { self.step(); }
    fn step(&self) {}
}
fn helper() {}
"#;

const LEXER: &str = r#"pub struct Lexer;
impl Lexer {
    pub fn new() -> Self { Lexer }
    fn step(&self) {}
}
pub fn helper() {}
pub fn tokenize() {
    let lexer = Lexer::new();
    lexer.step();
    helper();
    parser::helper();
    shout!();
    Vec::<u8>::new();
}
macro_rules! shout { () => {} }
"#;

const SELF_CALLS: &str = r#"pub struct Walker;
impl Walker {
    pub fn walk(&self) { self.step(); self.visit(); }
    fn step(&self) {}
}
pub struct Visitor;
impl Visitor {
    fn visit(&self) {}
}
trait Shape {
    fn area(&self) -> f64;
    fn describe(&self) { self.area(); }
}
"#;

const MIXED: &str = r#"pub struct Cache;
impl Cache {
    fn get(&self) {}
    fn warm(&self, other: &Cache) { other.get(); self.get(); other.get(); self.get(); }
}
fn outer(cache: &Cache) { inner(cache); }
fn inner(cache: &Cache) { cache.get(); }
"#;

const CYCLE: &str = r#"fn a() { b(); }
fn b() { c(); a(); }
fn c() { b(); }
fn d() { a(); a(); }
"#;

fn index_of(files: &[(&str, &str)]) -> CodeIndex {
    let mut index = CodeIndex::new();
    for (path, source) in files {
        let symbols = extract_rust(source, Duration::from_secs(5)).expect("fixture parses");
        index.insert((*path).to_owned(), STAMP, symbols);
    }
    index
}

fn fixture() -> CodeIndex {
    index_of(&[("src/parser.rs", PARSER), ("src/lexer.rs", LEXER)])
}

fn no_overlay() -> (BTreeMap<String, FileSymbols>, HashSet<String>) {
    (BTreeMap::new(), HashSet::new())
}

/// The one definition `query` names; the fixture must make it unique.
fn only<'a>(view: &IndexView<'a>, query: &str, file: &str) -> Definition<'a> {
    let found: Vec<_> = view
        .find_symbol(query, None)
        .into_iter()
        .filter(|definition| definition.file == file)
        .collect();
    assert_eq!(found.len(), 1, "{query} in {file}: {found:?}");
    found[0]
}

/// `(qualified name @ file, provenance, candidates, sites)` for each node of
/// a tree level.
fn level(nodes: &[CallNode<'_>]) -> Vec<(String, &'static str, usize, usize)> {
    nodes
        .iter()
        .map(|node| {
            (
                format!(
                    "{} @ {}",
                    node.symbol.symbol.qualified_name(),
                    node.symbol.file
                ),
                node.provenance.describe(),
                node.candidates,
                node.sites,
            )
        })
        .collect()
}

fn name_only<'a>(functions: usize, names: &[&'a str], candidates: usize) -> NameOnly<'a> {
    NameOnly {
        functions,
        names: names.to_vec(),
        candidates,
    }
}

#[test]
fn symbols_are_found_by_name_owner_and_kind() {
    let index = fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    let names = |query: &str, kind: Option<SymbolKind>| -> Vec<String> {
        view.find_symbol(query, kind)
            .iter()
            .map(|definition| format!("{}:{}", definition.file, definition.symbol.line))
            .collect()
    };

    // Path then line order.
    assert_eq!(names("new", None), ["src/lexer.rs:3", "src/parser.rs:3"]);
    assert_eq!(names("Parser::new", None), ["src/parser.rs:3"]);
    assert_eq!(names("crate::lexer::Lexer::new", None), ["src/lexer.rs:3"]);
    assert_eq!(
        names("helper", Some(SymbolKind::Function)),
        ["src/lexer.rs:6", "src/parser.rs:8"]
    );
    assert!(names("helper", Some(SymbolKind::Method)).is_empty());
    assert_eq!(
        names("Parser", Some(SymbolKind::Struct)),
        ["src/parser.rs:1"]
    );
    assert!(names("missing", None).is_empty());

    // A free item is qualified by a module or file it lives in, as call
    // sites qualify it; a leading `::` qualifies nothing.
    assert_eq!(names("lexer::helper", None), ["src/lexer.rs:6"]);
    assert_eq!(names("parser::helper", None), ["src/parser.rs:8"]);
    assert!(
        names("lexer::build", None).is_empty(),
        "an owned item needs its owner"
    );
    assert!(names("parser::tokenize", None).is_empty());
    assert_eq!(names("::tokenize", None), ["src/lexer.rs:7"]);
    assert_eq!(
        names("crate::helper", None),
        ["src/lexer.rs:6", "src/parser.rs:8"]
    );
    assert_eq!(view.file_count(), 2);
}

#[test]
fn references_list_every_call_site_by_name_with_its_caller() {
    let index = fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let found: Vec<_> = view
        .references("helper")
        .iter()
        .map(|reference| {
            (
                reference.file,
                reference.call.line,
                reference
                    .caller
                    .map(|caller| caller.symbol.qualified_name()),
            )
        })
        .collect();

    assert_eq!(
        found,
        [
            ("src/lexer.rs", 10, Some("tokenize".to_owned())),
            ("src/lexer.rs", 11, Some("tokenize".to_owned())),
            ("src/parser.rs", 4, Some("Parser::build".to_owned())),
        ]
    );
    assert!(view.references("missing").is_empty());
}

#[test]
fn each_call_form_is_matched_and_tagged_by_its_own_rule() {
    let index = fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    let tokenize = only(&view, "tokenize", "src/lexer.rs");

    let callees = view.call_graph(tokenize, Direction::Callees, 1, 50);

    assert_eq!(
        level(&callees.nodes),
        [
            // The qualifier picks the owner, not every `new`.
            ("Lexer::new @ src/lexer.rs".into(), "qualified", 1, 1),
            // A plain call prefers the calling file's function.
            ("helper @ src/lexer.rs".into(), "by name", 1, 1),
            // A module path names the file the function lives in.
            ("helper @ src/parser.rs".into(), "qualified", 1, 1),
            ("shout @ src/lexer.rs".into(), "macro", 1, 1),
        ],
        "`Vec::<u8>::new()` names nothing in the index, so it has no edge"
    );
    assert_eq!(
        callees.name_only,
        name_only(2, &["step"], 2),
        "`lexer.step()` may reach either `step`: summarized, not listed"
    );
    assert!(!callees.truncated);

    let tight = view.call_graph(tokenize, Direction::Callees, 1, 4);
    assert_eq!(tight.nodes.len(), 4);
    assert!(
        !tight.truncated,
        "name-only calls take no part of the budget"
    );
    let tighter = view.call_graph(tokenize, Direction::Callees, 1, 3);
    assert!(tighter.truncated);
    assert_eq!(tighter.name_only, name_only(2, &["step"], 2));
}

#[test]
fn callers_follow_the_same_rules_backwards() {
    let index = fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let build = only(&view, "Parser::build", "src/parser.rs");
    let callers = view.call_graph(build, Direction::Callers, 1, 50);
    assert_eq!(
        level(&callers.nodes),
        [("Parser::new @ src/parser.rs".into(), "qualified", 1, 1)],
        "`Self::build()` is qualified by the impl's type"
    );
    assert!(callers.name_only.is_empty());

    let helper = only(&view, "helper", "src/parser.rs");
    let callers = view.call_graph(helper, Direction::Callers, 1, 50);
    assert_eq!(
        level(&callers.nodes),
        [
            ("tokenize @ src/lexer.rs".into(), "qualified", 1, 1),
            ("Parser::build @ src/parser.rs".into(), "by name", 1, 1),
        ],
        "the plain `helper()` in lexer.rs reaches lexer's own helper instead"
    );

    let step = only(&view, "Parser::step", "src/parser.rs");
    let callers = view.call_graph(step, Direction::Callers, 1, 50);
    assert_eq!(
        level(&callers.nodes),
        [("Parser::run @ src/parser.rs".into(), "self method", 1, 1)]
    );
    assert_eq!(
        callers.name_only,
        name_only(1, &["step"], 2),
        "`lexer.step()` in tokenize may reach this `step` or Lexer's"
    );
}

#[test]
fn self_calls_reach_the_callers_own_type_before_any_same_named_method() {
    let index = index_of(&[("src/walk.rs", SELF_CALLS)]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let walk = only(&view, "Walker::walk", "src/walk.rs");
    let callees = view.call_graph(walk, Direction::Callees, 1, 50);
    assert_eq!(
        level(&callees.nodes),
        [("Walker::step @ src/walk.rs".into(), "self method", 1, 1)]
    );
    assert_eq!(
        callees.name_only,
        name_only(1, &["visit"], 1),
        "Walker has no `visit`, so `self.visit()` is matched by name only"
    );

    let describe = only(&view, "Shape::describe", "src/walk.rs");
    let callees = view.call_graph(describe, Direction::Callees, 1, 50);
    assert_eq!(
        level(&callees.nodes),
        [("Shape::area @ src/walk.rs".into(), "self method", 1, 1)],
        "in a default method, `self` has the trait's own methods"
    );
}

#[test]
fn a_precise_match_outranks_a_name_only_one_to_the_same_function() {
    let index = index_of(&[("src/cache.rs", MIXED)]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let warm = only(&view, "Cache::warm", "src/cache.rs");
    let callees = view.call_graph(warm, Direction::Callees, 1, 50);
    assert_eq!(
        level(&callees.nodes),
        [("Cache::get @ src/cache.rs".into(), "self method", 1, 2)],
        "two `self.get()` calls count; the two `other.get()` calls do not"
    );
    assert!(callees.name_only.is_empty());

    let get = only(&view, "Cache::get", "src/cache.rs");
    let callers = view.call_graph(get, Direction::Callers, 1, 50);
    assert_eq!(
        level(&callers.nodes),
        [("Cache::warm @ src/cache.rs".into(), "self method", 1, 2)]
    );
    assert_eq!(
        callers.name_only,
        name_only(1, &["get"], 1),
        "`cache.get()` in inner is summarized"
    );

    let outer = only(&view, "outer", "src/cache.rs");
    let tree = view.call_graph(outer, Direction::Callees, 2, 50);
    assert_eq!(
        level(&tree.nodes),
        [("inner @ src/cache.rs".into(), "by name", 1, 1)]
    );
    assert!(tree.name_only.is_empty());
    assert!(tree.nodes[0].children.is_empty());
    assert_eq!(
        tree.nodes[0].name_only,
        name_only(1, &["get"], 1),
        "each node carries its own summary"
    );
}

#[test]
fn deep_trees_cut_cycles_count_repeat_calls_and_respect_the_budget() {
    let index = index_of(&[("src/cycle.rs", CYCLE)]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    let a = only(&view, "a", "src/cycle.rs");

    let tree = view.call_graph(a, Direction::Callees, 3, 50);

    // a → b → { c → b (seen), a (seen) }
    assert_eq!(tree.nodes.len(), 1);
    let b = &tree.nodes[0];
    assert_eq!(b.symbol.symbol.name, "b");
    assert!(!b.repeated);
    let below_b: Vec<_> = b
        .children
        .iter()
        .map(|node| (node.symbol.symbol.name.as_str(), node.repeated))
        .collect();
    assert_eq!(below_b, [("c", false), ("a", true)]);
    let below_c: Vec<_> = b.children[0]
        .children
        .iter()
        .map(|node| (node.symbol.symbol.name.as_str(), node.repeated))
        .collect();
    assert_eq!(below_c, [("b", true)]);

    let d = only(&view, "d", "src/cycle.rs");
    let twice = view.call_graph(d, Direction::Callees, 1, 50);
    assert_eq!(
        level(&twice.nodes),
        [("a @ src/cycle.rs".into(), "by name", 1, 2)]
    );

    let budgeted = view.call_graph(a, Direction::Callees, 3, 1);
    assert_eq!(budgeted.nodes.len(), 1);
    assert!(budgeted.nodes[0].children.is_empty());
    assert!(budgeted.truncated, "the budget ran out before c was added");

    let clamped = view.call_graph(a, Direction::Callees, 99, 50);
    assert_eq!(clamped.nodes[0].children[0].children.len(), 1);
    assert!(
        clamped.nodes[0].children[0].children[0].children.is_empty(),
        "depth is clamped to MAX_CALL_DEPTH"
    );
}

#[test]
fn an_overlay_replaces_adds_and_hides_files_for_one_view() {
    let index = index_of(&[
        ("src/lib.rs", "pub fn old_name() {}\n"),
        ("src/gone.rs", "pub fn doomed() {}\n"),
    ]);
    let overlay = BTreeMap::from([
        (
            "src/lib.rs".to_owned(),
            extract_rust("pub fn new_name() {}\n", Duration::from_secs(5)).unwrap(),
        ),
        (
            "src/extra.rs".to_owned(),
            extract_rust("pub fn added() {}\n", Duration::from_secs(5)).unwrap(),
        ),
    ]);
    let hidden = HashSet::from(["src/gone.rs".to_owned()]);

    let view = index.view(&overlay, &hidden);

    assert!(view.find_symbol("old_name", None).is_empty());
    assert_eq!(view.find_symbol("new_name", None).len(), 1);
    assert_eq!(view.find_symbol("added", None).len(), 1);
    assert!(view.find_symbol("doomed", None).is_empty());
    assert_eq!(view.file_count(), 2);
    // The index itself is untouched: another reader still sees the disk.
    let (none, nothing) = no_overlay();
    assert_eq!(
        index
            .view(&none, &nothing)
            .find_symbol("old_name", None)
            .len(),
        1
    );
}

#[test]
fn stamps_insertions_and_removals_track_what_is_indexed() {
    let mut index = CodeIndex::new();
    assert!(index.is_empty());
    let stamp = FileStamp {
        len: 10,
        modified: 42,
    };

    index.insert("src/a.rs".into(), stamp, FileSymbols::default());

    assert_eq!(index.stamp("src/a.rs"), Some(stamp));
    assert_eq!(index.stamp("src/b.rs"), None);
    assert_eq!(index.paths().collect::<Vec<_>>(), ["src/a.rs"]);
    assert!(index.remove("src/a.rs"));
    assert!(!index.remove("src/a.rs"));
    assert_eq!(index.len(), 0);
}

#[test]
fn definitions_in_lists_one_files_items_in_line_order() {
    let index = fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let names: Vec<_> = view
        .definitions_in("src/parser.rs")
        .expect("the file is indexed")
        .iter()
        .map(|definition| (definition.symbol.qualified_name(), definition.symbol.line))
        .collect();
    let expected = [
        ("Parser", 1),
        ("Parser::new", 3),
        ("Parser::build", 4),
        ("Parser::run", 5),
        ("Parser::step", 6),
        ("helper", 8),
    ]
    .map(|(name, line)| (name.to_owned(), line));
    assert_eq!(names, expected);

    assert!(view.definitions_in("src/missing.rs").is_none());
}

const ALPHA: &str = r#"pub fn helper() {}
pub fn run() {}
pub fn max() {}
pub struct Thing;
impl Thing { pub fn make() {} }
"#;

const BETA: &str = r#"pub fn helper() {}
pub fn run() {}
pub struct Other;
impl Other { pub fn make() {} }
"#;

const IMPORTER: &str = r#"use crate::beta::helper;
use crate::alpha::{run as start, Thing as T};
use std::cmp::max;
fn go() { helper(); start(); max(); T::make(); }
fn scoped() {
    use crate::alpha::helper;
    helper();
}
fn plain() { run(); }
"#;

fn imports_fixture() -> CodeIndex {
    index_of(&[
        ("src/alpha.rs", ALPHA),
        ("src/beta.rs", BETA),
        ("src/importer.rs", IMPORTER),
    ])
}

#[test]
fn a_plain_call_to_an_imported_name_reaches_the_module_the_import_names() {
    let index = imports_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let go = only(&view, "go", "src/importer.rs");
    assert_eq!(
        level(&view.call_graph(go, Direction::Callees, 1, 50).nodes),
        [
            // Without the import, both `helper`s would be candidates.
            ("helper @ src/beta.rs".into(), "import", 1, 1),
            // An alias calls the original name.
            ("run @ src/alpha.rs".into(), "import", 1, 1),
            // An import from outside the index keeps today's by-name match.
            ("max @ src/alpha.rs".into(), "by name", 1, 1),
            // An aliased qualifier names its original type.
            ("Thing::make @ src/alpha.rs".into(), "qualified", 1, 1),
        ]
    );

    let scoped = only(&view, "scoped", "src/importer.rs");
    assert_eq!(
        level(&view.call_graph(scoped, Direction::Callees, 1, 50).nodes),
        [("helper @ src/alpha.rs".into(), "import", 1, 1)],
        "a function's own `use` shadows the module's"
    );

    let plain = only(&view, "plain", "src/importer.rs");
    assert_eq!(
        level(&view.call_graph(plain, Direction::Callees, 1, 50).nodes),
        [
            ("run @ src/alpha.rs".into(), "by name", 2, 1),
            ("run @ src/beta.rs".into(), "by name", 2, 1),
        ],
        "a name nothing imports is still matched by name"
    );
}

#[test]
fn an_import_from_a_path_keyword_alone_is_matched_by_name() {
    let index = index_of(&[
        ("src/alpha.rs", ALPHA),
        ("src/beta.rs", BETA),
        ("src/rooted.rs", "use crate::run;\nfn root() { run(); }\n"),
    ]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let root = only(&view, "root", "src/rooted.rs");
    assert_eq!(
        level(&view.call_graph(root, Direction::Callees, 1, 50).nodes),
        [
            ("run @ src/alpha.rs".into(), "by name", 2, 1),
            ("run @ src/beta.rs".into(), "by name", 2, 1),
        ],
        "`crate` names no module the index can tell apart, so it claims no import edge"
    );
}

#[test]
fn an_import_covers_only_the_module_it_is_declared_in() {
    let index = index_of(&[
        ("src/alpha.rs", ALPHA),
        ("src/beta.rs", BETA),
        (
            "src/nested.rs",
            "mod inner {\n    use crate::alpha::run;\n    fn within() { run(); }\n}\nfn outside() { run(); }\n",
        ),
    ]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let within = only(&view, "within", "src/nested.rs");
    assert_eq!(
        level(&view.call_graph(within, Direction::Callees, 1, 50).nodes),
        [("run @ src/alpha.rs".into(), "import", 1, 1)]
    );
    let outside = only(&view, "outside", "src/nested.rs");
    assert_eq!(
        level(&view.call_graph(outside, Direction::Callees, 1, 50).nodes),
        [
            ("run @ src/alpha.rs".into(), "by name", 2, 1),
            ("run @ src/beta.rs".into(), "by name", 2, 1),
        ],
        "`inner`'s import does not reach the file's top level"
    );
}

#[test]
fn callers_are_found_through_an_import_alias() {
    let index = imports_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let run = only(&view, "run", "src/alpha.rs");
    assert_eq!(
        level(&view.call_graph(run, Direction::Callers, 1, 50).nodes),
        [
            ("go @ src/importer.rs".into(), "import", 1, 1),
            ("plain @ src/importer.rs".into(), "by name", 2, 1),
        ]
    );

    let beta_helper = only(&view, "helper", "src/beta.rs");
    assert_eq!(
        level(
            &view
                .call_graph(beta_helper, Direction::Callers, 1, 50)
                .nodes
        ),
        [("go @ src/importer.rs".into(), "import", 1, 1)],
        "`scoped` imports alpha's `helper`, so it does not call beta's"
    );
}

fn reexports_fixture() -> CodeIndex {
    index_of(&[
        ("src/engine.rs", "pub fn run() {}\npub fn stop() {}\n"),
        ("src/other.rs", "pub fn run() {}\npub fn stop() {}\n"),
        (
            "src/api.rs",
            "pub use crate::engine::run;\npub use crate::engine::stop as halt;\nuse crate::other::stop;\n",
        ),
        ("src/outer.rs", "pub use crate::api::run as launch;\n"),
        ("src/prelude.rs", "pub use crate::other::*;\n"),
        (
            "src/app.rs",
            r#"use crate::api::{halt, run, stop};
use crate::outer::launch;
fn reexported() { run(); }
fn renamed() { halt(); }
fn chained() { launch(); }
fn private() { stop(); }
fn prelude() { use crate::prelude::stop; stop(); }
"#,
        ),
        (
            "src/globber.rs",
            "use crate::engine::*;\nfn globbed() { run(); }\nmod inner {\n    fn not_in_scope() { run(); }\n}\n",
        ),
        (
            "src/shadow.rs",
            "use crate::engine::*;\nfn run() {}\nfn shadowed() { run(); }\n",
        ),
    ])
}

/// The callees of the one function `query` names in `file`.
fn callees(
    view: &IndexView<'_>,
    query: &str,
    file: &str,
) -> Vec<(String, &'static str, usize, usize)> {
    level(
        &view
            .call_graph(only(view, query, file), Direction::Callees, 1, 50)
            .nodes,
    )
}

#[test]
fn an_import_follows_pub_use_re_exports_to_the_definition() {
    let index = reexports_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "reexported", "src/app.rs"),
        [("run @ src/engine.rs".into(), "import", 1, 1)],
        "`api` defines no `run`; its `pub use` names engine's"
    );
    assert_eq!(
        callees(&view, "renamed", "src/app.rs"),
        [("stop @ src/engine.rs".into(), "import", 1, 1)],
        "`halt` is engine's `stop` under another name"
    );
    assert_eq!(
        callees(&view, "chained", "src/app.rs"),
        [("run @ src/engine.rs".into(), "import", 1, 1)],
        "`outer::launch` re-exports `api::run`, which re-exports engine's"
    );
    assert_eq!(
        callees(&view, "prelude", "src/app.rs"),
        [("stop @ src/other.rs".into(), "import", 1, 1)],
        "a glob re-export brings every name of its module"
    );
    assert_eq!(
        callees(&view, "private", "src/app.rs"),
        [
            ("stop @ src/engine.rs".into(), "by name", 2, 1),
            ("stop @ src/other.rs".into(), "by name", 2, 1),
        ],
        "a private `use` re-exports nothing, so the call is matched by name"
    );
}

#[test]
fn a_glob_import_reaches_the_module_it_names_unless_shadowed() {
    let index = reexports_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "globbed", "src/globber.rs"),
        [("run @ src/engine.rs".into(), "import", 1, 1)]
    );
    assert_eq!(
        callees(&view, "not_in_scope", "src/globber.rs"),
        [
            ("run @ src/engine.rs".into(), "by name", 3, 1),
            ("run @ src/other.rs".into(), "by name", 3, 1),
            ("run @ src/shadow.rs".into(), "by name", 3, 1),
        ],
        "a module-level glob does not reach an inline `mod`"
    );
    assert_eq!(
        callees(&view, "shadowed", "src/shadow.rs"),
        [("run @ src/shadow.rs".into(), "by name", 1, 1)],
        "the file's own `run` shadows the glob's"
    );
}

#[test]
fn callers_are_found_through_re_exports_and_globs() {
    let index = reexports_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let run = only(&view, "run", "src/engine.rs");
    assert_eq!(
        level(&view.call_graph(run, Direction::Callers, 1, 50).nodes),
        [
            ("reexported @ src/app.rs".into(), "import", 1, 1),
            ("chained @ src/app.rs".into(), "import", 1, 1),
            ("globbed @ src/globber.rs".into(), "import", 1, 1),
            ("not_in_scope @ src/globber.rs".into(), "by name", 3, 1),
        ]
    );
    let stop = only(&view, "stop", "src/engine.rs");
    assert_eq!(
        level(&view.call_graph(stop, Direction::Callers, 1, 50).nodes),
        [
            ("renamed @ src/app.rs".into(), "import", 1, 1),
            ("private @ src/app.rs".into(), "by name", 2, 1),
        ]
    );
}

#[test]
fn a_cycle_of_re_exports_ends_in_a_match_by_name() {
    let index = index_of(&[
        ("src/a.rs", "pub use crate::b::spin;\n"),
        ("src/b.rs", "pub use crate::a::spin;\n"),
        ("src/c.rs", "use crate::a::spin;\nfn turn() { spin(); }\n"),
        ("src/z.rs", "pub fn spin() {}\n"),
    ]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "turn", "src/c.rs"),
        [("spin @ src/z.rs".into(), "by name", 1, 1)]
    );
}

#[test]
fn a_chain_longer_than_the_hop_limit_is_matched_by_name() {
    // `m0` re-exports `m1`'s `go`, and so on, up to the module defining it.
    let chain = |defined_at: usize| {
        let mut files: Vec<(String, String)> = (0..defined_at)
            .map(|hop| {
                (
                    format!("src/m{hop}.rs"),
                    format!("pub use crate::m{}::go;\n", hop + 1),
                )
            })
            .collect();
        files.push((format!("src/m{defined_at}.rs"), "pub fn go() {}\n".into()));
        files.push(("src/other.rs".into(), "pub fn go() {}\n".into()));
        files.push((
            "src/user.rs".into(),
            "use crate::m0::go;\nfn call() { go(); }\n".into(),
        ));
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str()))
            .collect();
        index_of(&files)
    };
    let (overlay, hidden) = no_overlay();

    let longest = chain(MAX_REEXPORT_HOPS);
    let view = longest.view(&overlay, &hidden);
    assert_eq!(
        callees(&view, "call", "src/user.rs"),
        [(format!("go @ src/m{MAX_REEXPORT_HOPS}.rs"), "import", 1, 1)]
    );

    let too_long = chain(MAX_REEXPORT_HOPS + 1);
    let view = too_long.view(&overlay, &hidden);
    let found = callees(&view, "call", "src/user.rs");
    assert!(
        found
            .iter()
            .all(|(_, provenance, candidates, _)| *provenance == "by name" && *candidates == 2),
        "{found:?}"
    );
}

fn crates_fixture(named: bool) -> CodeIndex {
    let mut index = index_of(&[
        (
            "crates/core/src/lib.rs",
            "pub mod repository;\npub fn top() {}\npub use repository::fetch;\npub use repository::store as save;\nmod inner {\n    pub fn top() {}\n}\n",
        ),
        (
            "crates/core/src/repository.rs",
            "pub fn fetch() {}\npub fn store() {}\n",
        ),
        (
            "crates/other/src/lib.rs",
            "pub fn top() {}\npub fn fetch() {}\npub fn save() {}\n",
        ),
        (
            "crates/app/src/main.rs",
            "use koteli_core::{fetch, save, top};\nfn imported() { top(); fetch(); save(); }\nfn qualified() { koteli_core::top(); }\n",
        ),
        (
            "crates/app/src/extra.rs",
            "use mystery::fetch;\nfn unknown() { fetch(); }\n",
        ),
    ]);
    if named {
        index.set_crates(BTreeMap::from([
            ("koteli_core".into(), "crates/core/src/lib.rs".into()),
            ("koteli_other".into(), "crates/other/src/lib.rs".into()),
        ]));
    }
    index
}

#[test]
fn a_crate_name_reaches_its_root_and_what_the_root_re_exports() {
    let index = crates_fixture(true);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "imported", "crates/app/src/main.rs"),
        [
            ("top @ crates/core/src/lib.rs".into(), "import", 1, 1),
            (
                "fetch @ crates/core/src/repository.rs".into(),
                "import",
                1,
                1
            ),
            (
                "store @ crates/core/src/repository.rs".into(),
                "import",
                1,
                1
            ),
        ],
        "only the root's own top level, not an inline `mod` in it or another crate"
    );
    assert_eq!(
        callees(&view, "qualified", "crates/app/src/main.rs"),
        [("top @ crates/core/src/lib.rs".into(), "qualified", 1, 1)]
    );
    let found: Vec<_> = view
        .find_symbol("koteli_core::top", None)
        .iter()
        .map(|definition| definition.file)
        .collect();
    assert_eq!(found, ["crates/core/src/lib.rs"]);
    assert_eq!(
        callees(&view, "unknown", "crates/app/src/extra.rs"),
        [
            (
                "fetch @ crates/core/src/repository.rs".into(),
                "by name",
                2,
                1
            ),
            ("fetch @ crates/other/src/lib.rs".into(), "by name", 2, 1),
        ],
        "a crate the index was not told of is matched by name"
    );

    let store = only(&view, "store", "crates/core/src/repository.rs");
    assert_eq!(
        level(&view.call_graph(store, Direction::Callers, 1, 50).nodes),
        [("imported @ crates/app/src/main.rs".into(), "import", 1, 1)],
        "a call through the root's renamed re-export is a caller"
    );
}

#[test]
fn without_crate_names_a_path_through_a_crate_is_matched_by_name() {
    let index = crates_fixture(false);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "imported", "crates/app/src/main.rs"),
        [
            // The second is `inner::top`.
            ("top @ crates/core/src/lib.rs".into(), "by name", 3, 1),
            ("top @ crates/core/src/lib.rs".into(), "by name", 3, 1),
            ("top @ crates/other/src/lib.rs".into(), "by name", 3, 1),
            (
                "fetch @ crates/core/src/repository.rs".into(),
                "by name",
                2,
                1
            ),
            ("fetch @ crates/other/src/lib.rs".into(), "by name", 2, 1),
            ("save @ crates/other/src/lib.rs".into(), "by name", 1, 1),
        ]
    );
}

fn keywords_fixture() -> CodeIndex {
    index_of(&[
        (
            "src/lib.rs",
            r#"pub mod a;
pub mod m;
pub fn run() {}
pub use a::helper as assist;
fn root_self() { self::run(); }
fn root_crate() { crate::run(); }
"#,
        ),
        (
            "src/a.rs",
            r#"pub fn helper() {}
pub fn run() {}
mod b {
    use super::*;
    fn inner() { run(); }
    mod c {
        use super::super::run;
        fn deeper() { run(); }
    }
}
#[cfg(test)]
mod tests;
"#,
        ),
        (
            "src/a/tests.rs",
            "use super::*;\nfn unit() { run(); helper(); }\n",
        ),
        (
            "src/m/mod.rs",
            "use super::run;\nfn from_mod() { run(); }\n",
        ),
        ("src/other.rs", "pub fn run() {}\npub fn helper() {}\n"),
        (
            "src/user.rs",
            "use crate::{assist, run};\nfn rooted() { run(); assist(); }\n",
        ),
        (
            "tests/integration.rs",
            "use crate::run;\nfn outside() { run(); }\n",
        ),
    ])
}

#[test]
fn path_keywords_name_the_module_they_are_read_from() {
    let index = keywords_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    assert_eq!(
        callees(&view, "inner", "src/a.rs"),
        [("run @ src/a.rs".into(), "import", 1, 1)],
        "`super` of an inline `mod` is the module around it"
    );
    assert_eq!(
        callees(&view, "deeper", "src/a.rs"),
        [("run @ src/a.rs".into(), "import", 1, 1)],
        "`super::super` climbs twice"
    );
    assert_eq!(
        callees(&view, "unit", "src/a/tests.rs"),
        [
            ("run @ src/a.rs".into(), "import", 1, 1),
            ("helper @ src/a.rs".into(), "import", 1, 1),
        ],
        "`super` of `a/tests.rs` is the file declaring it, `a.rs`"
    );
    assert_eq!(
        callees(&view, "from_mod", "src/m/mod.rs"),
        [("run @ src/lib.rs".into(), "import", 1, 1)],
        "`super` of `m/mod.rs` is the crate root"
    );
    assert_eq!(
        callees(&view, "rooted", "src/user.rs"),
        [
            ("run @ src/lib.rs".into(), "import", 1, 1),
            ("helper @ src/a.rs".into(), "import", 1, 1),
        ],
        "`crate` is the root, and its re-exports are followed"
    );
    assert_eq!(
        callees(&view, "root_self", "src/lib.rs"),
        [("run @ src/lib.rs".into(), "qualified", 1, 1)]
    );
    assert_eq!(
        callees(&view, "root_crate", "src/lib.rs"),
        [("run @ src/lib.rs".into(), "qualified", 1, 1)]
    );
    assert_eq!(
        callees(&view, "outside", "tests/integration.rs"),
        [
            ("run @ src/a.rs".into(), "by name", 3, 1),
            ("run @ src/lib.rs".into(), "by name", 3, 1),
            ("run @ src/other.rs".into(), "by name", 3, 1),
        ],
        "a file outside any `src` has no crate root to resolve `crate` to"
    );
}

#[test]
fn callers_are_found_through_path_keywords() {
    let index = keywords_fixture();
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);

    let root_run = only(&view, "run", "src/lib.rs");
    assert_eq!(
        level(&view.call_graph(root_run, Direction::Callers, 1, 50).nodes),
        [
            ("root_self @ src/lib.rs".into(), "qualified", 1, 1),
            ("root_crate @ src/lib.rs".into(), "qualified", 1, 1),
            ("from_mod @ src/m/mod.rs".into(), "import", 1, 1),
            ("rooted @ src/user.rs".into(), "import", 1, 1),
            ("outside @ tests/integration.rs".into(), "by name", 3, 1),
        ]
    );
}

#[test]
fn a_qualified_call_through_super_climbs_as_many_modules_as_it_names() {
    let index = index_of(&[
        ("src/lib.rs", "pub mod a;\npub fn go() {}\n"),
        (
            "src/a.rs",
            r#"pub fn go() {}
mod b {
    pub fn go() {}
    fn one() { super::go(); }
    mod c {
        fn two() { super::super::go(); }
        fn three() { super::go(); }
        fn four() { self::go(); }
    }
}
"#,
        ),
    ]);
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    // Every `go` is in one of two files, so its inline modules tell them apart.
    let reached = |query: &str| -> Vec<(String, &'static str, usize)> {
        view.call_graph(only(&view, query, "src/a.rs"), Direction::Callees, 1, 50)
            .nodes
            .iter()
            .map(|node| {
                (
                    format!(
                        "{}::{}",
                        node.symbol.file,
                        node.symbol.symbol.module_path.join("::")
                    ),
                    node.provenance.describe(),
                    node.candidates,
                )
            })
            .collect()
    };

    assert_eq!(reached("one"), [("src/a.rs::".into(), "qualified", 1)]);
    assert_eq!(reached("two"), [("src/a.rs::".into(), "qualified", 1)]);
    assert_eq!(reached("three"), [("src/a.rs::b".into(), "qualified", 1)]);
    assert!(
        reached("four")
            .iter()
            .all(|(_, provenance, _)| *provenance == "qualified"),
        "`c` defines no `go`, so `self::go()` falls back to the qualifier's name"
    );
}

#[test]
fn a_path_from_a_crate_name_or_keyword_stays_in_that_crate() {
    let mut index = index_of(&[
        (
            "crates/core/src/lib.rs",
            "pub mod api;\npub mod repo;\npub mod user;\n",
        ),
        ("crates/core/src/api.rs", "pub use crate::repo::fetch;\n"),
        ("crates/core/src/repo.rs", "pub fn fetch() {}\n"),
        (
            "crates/core/src/user.rs",
            "use crate::repo::fetch;\nfn inside() { fetch(); }\nfn inside_qualified() { crate::repo::fetch(); }\n",
        ),
        ("crates/other/src/lib.rs", "pub mod api;\npub mod repo;\n"),
        ("crates/other/src/api.rs", "pub use crate::repo::fetch;\n"),
        ("crates/other/src/repo.rs", "pub fn fetch() {}\n"),
        (
            "crates/app/src/via.rs",
            "use koteli_core::api::fetch;\nfn through_api() { fetch(); }\n",
        ),
        (
            "crates/app/src/main.rs",
            r#"use koteli_core::repo::fetch;
fn imported() { fetch(); }
fn qualified() { koteli_core::repo::fetch(); }
fn unscoped() { repo::fetch(); }
"#,
        ),
    ]);
    index.set_crates(BTreeMap::from([
        ("koteli_core".into(), "crates/core/src/lib.rs".into()),
        ("koteli_other".into(), "crates/other/src/lib.rs".into()),
    ]));
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    let core = || ("fetch @ crates/core/src/repo.rs".to_owned(), 1, 1);
    let with = |provenance: &'static str| {
        let (name, candidates, sites) = core();
        [(name, provenance, candidates, sites)]
    };

    assert_eq!(
        callees(&view, "imported", "crates/app/src/main.rs"),
        with("import")
    );
    assert_eq!(
        callees(&view, "qualified", "crates/app/src/main.rs"),
        with("qualified")
    );
    assert_eq!(
        callees(&view, "through_api", "crates/app/src/via.rs"),
        with("import"),
        "only core's `api` re-exports are followed, and from there core's `repo`"
    );
    assert_eq!(
        callees(&view, "inside", "crates/core/src/user.rs"),
        with("import")
    );
    assert_eq!(
        callees(&view, "inside_qualified", "crates/core/src/user.rs"),
        with("qualified")
    );
    assert_eq!(
        callees(&view, "unscoped", "crates/app/src/main.rs"),
        [
            ("fetch @ crates/core/src/repo.rs".into(), "qualified", 2, 1),
            ("fetch @ crates/other/src/repo.rs".into(), "qualified", 2, 1),
        ],
        "a path from a bare module name may be any crate's"
    );
}

#[test]
fn a_renamed_dependency_reaches_its_crate_only_where_it_is_renamed() {
    let mut index = index_of(&[
        (
            "crates/core/src/lib.rs",
            "pub mod repo;\npub fn fetch() {}\n",
        ),
        ("crates/core/src/repo.rs", "pub fn fetch() {}\n"),
        (
            "crates/other/src/lib.rs",
            "pub mod repo;\npub fn fetch() {}\n",
        ),
        ("crates/other/src/repo.rs", "pub fn fetch() {}\n"),
        (
            "crates/app/src/main.rs",
            r#"use kc::fetch;
fn imported() { fetch(); }
fn qualified() { kc::fetch(); }
fn deep() { kc::repo::fetch(); }
"#,
        ),
        (
            "crates/tools/src/lib.rs",
            "fn lone() { kc::fetch(); }\nfn deep() { kc::repo::fetch(); }\n",
        ),
    ]);
    // `other` is the workspace crate named `kc`; `app` renames `core` to it.
    index.set_crates(BTreeMap::from([
        ("koteli_core".into(), "crates/core/src/lib.rs".into()),
        ("kc".into(), "crates/other/src/lib.rs".into()),
    ]));
    index.set_aliases(BTreeMap::from([(
        "crates/app/src/".into(),
        BTreeMap::from([("kc".into(), "crates/core/src/lib.rs".into())]),
    )]));
    let (overlay, hidden) = no_overlay();
    let view = index.view(&overlay, &hidden);
    let only =
        |file: &str, provenance: &'static str| [(format!("fetch @ {file}"), provenance, 1, 1)];

    assert_eq!(
        callees(&view, "imported", "crates/app/src/main.rs"),
        only("crates/core/src/lib.rs", "import")
    );
    assert_eq!(
        callees(&view, "qualified", "crates/app/src/main.rs"),
        only("crates/core/src/lib.rs", "qualified")
    );
    assert_eq!(
        callees(&view, "deep", "crates/app/src/main.rs"),
        only("crates/core/src/repo.rs", "qualified")
    );
    assert_eq!(
        callees(&view, "lone", "crates/tools/src/lib.rs"),
        only("crates/other/src/lib.rs", "qualified"),
        "outside `app`, `kc` is the crate of that name"
    );
    assert_eq!(
        callees(&view, "deep", "crates/tools/src/lib.rs"),
        only("crates/other/src/repo.rs", "qualified")
    );
}
