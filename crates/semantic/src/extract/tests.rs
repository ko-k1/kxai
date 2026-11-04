use super::*;

const BUDGET: Duration = Duration::from_secs(5);

#[test]
fn stored_results_pin_their_extraction_version() {
    const PINNED: &str = r#"
pub(crate) struct S;
impl S {
    fn go(&self) { self.go(); other.run(); S::make(); helper(); log!("x"); }
}
#[cfg(test)]
mod tests { fn t() {} }
use crate::util::{helper as assist};
pub use crate::prelude::*;
"#;
    let stored = serde_json::to_string(&extract_rust(PINNED, BUDGET).unwrap()).unwrap();

    assert_eq!(
        (EXTRACTION_VERSION, stored.as_str()),
        (
            4,
            concat!(
                r#"{"definitions":["#,
                r#"{"name":"S","kind":"struct","owner":null,"module_path":[],"visibility":"pub_crate","line":2,"end_line":2,"is_test":false},"#,
                r#"{"name":"go","kind":"method","owner":"S","module_path":[],"visibility":"private","line":4,"end_line":4,"is_test":false},"#,
                r#"{"name":"tests","kind":"module","owner":null,"module_path":[],"visibility":"private","line":7,"end_line":7,"is_test":true},"#,
                r#"{"name":"t","kind":"function","owner":null,"module_path":["tests"],"visibility":"private","line":7,"end_line":7,"is_test":true}],"#,
                r#""calls":["#,
                r#"{"name":"go","kind":"self_method","line":4,"caller":1},"#,
                r#"{"name":"run","kind":"method","line":4,"caller":1},"#,
                r#"{"name":"make","kind":{"qualified":"S"},"line":4,"caller":1,"path":["S"]},"#,
                r#"{"name":"helper","kind":"plain","line":4,"caller":1},"#,
                r#"{"name":"log","kind":"macro","line":4,"caller":1}],"#,
                r#""imports":["#,
                r#"{"name":"assist","path":["crate","util","helper"],"module_path":[],"function":null,"line":8,"visibility":"private","glob":false},"#,
                r#"{"name":"*","path":["crate","prelude"],"module_path":[],"function":null,"line":9,"visibility":"public","glob":true}],"#,
                r#""has_errors":false}"#,
            )
        ),
        "this source now extracts or serializes differently: bump EXTRACTION_VERSION, then update both"
    );
}

const SOURCE: &str = r#"pub mod outer {
    pub(crate) struct Parser;
    impl Parser {
        pub fn new() -> Self { Self::build() }
        fn build() -> Self { Parser }
    }
    impl std::fmt::Display for Parser {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "p") }
    }
}
pub trait Visit {
    type Output;
    const LIMIT: usize = 3;
    fn visit(&self);
    fn walk(&self) { self.visit() }
}
enum Mode { A }
type Alias = u8;
static COUNT: u32 = 0;
macro_rules! shout { () => {} }
fn free() {
    fn nested() {}
    helper();
    Parser::new();
    outer::Parser::new();
    shout!();
    let parsed = "1".parse::<u8>();
}
const LATE: u8 = compute();
"#;

fn extracted() -> FileSymbols {
    let symbols = extract_rust(SOURCE, BUDGET).expect("the fixture parses");
    assert!(!symbols.has_errors, "the fixture is valid Rust");
    symbols
}

#[test]
fn every_definition_kind_is_found_with_its_owner_module_and_line() {
    let symbols = extracted();

    let found: Vec<_> = symbols
        .definitions
        .iter()
        .map(|symbol| {
            (
                symbol.name.as_str(),
                symbol.kind,
                symbol.owner.as_deref(),
                symbol.module_path.join("::"),
                symbol.visibility,
                symbol.line,
            )
        })
        .collect();
    let outer = String::from("outer");
    let top = String::new();
    use SymbolKind as K;
    use Visibility as V;
    assert_eq!(
        found,
        [
            ("outer", K::Module, None, top.clone(), V::Public, 1),
            ("Parser", K::Struct, None, outer.clone(), V::PubCrate, 2),
            (
                "new",
                K::Method,
                Some("Parser"),
                outer.clone(),
                V::Public,
                4
            ),
            (
                "build",
                K::Method,
                Some("Parser"),
                outer.clone(),
                V::Private,
                5
            ),
            // A trait impl's methods belong to the implementing type.
            (
                "fmt",
                K::Method,
                Some("Parser"),
                outer.clone(),
                V::Private,
                8
            ),
            ("Visit", K::Trait, None, top.clone(), V::Public, 11),
            (
                "Output",
                K::Type,
                Some("Visit"),
                top.clone(),
                V::Private,
                12
            ),
            (
                "LIMIT",
                K::Const,
                Some("Visit"),
                top.clone(),
                V::Private,
                13
            ),
            // A signature without a body is still a method of its trait.
            (
                "visit",
                K::Method,
                Some("Visit"),
                top.clone(),
                V::Private,
                14
            ),
            (
                "walk",
                K::Method,
                Some("Visit"),
                top.clone(),
                V::Private,
                15
            ),
            ("Mode", K::Enum, None, top.clone(), V::Private, 17),
            ("Alias", K::Type, None, top.clone(), V::Private, 18),
            ("COUNT", K::Static, None, top.clone(), V::Private, 19),
            ("shout", K::Macro, None, top.clone(), V::Private, 20),
            ("free", K::Function, None, top.clone(), V::Private, 21),
            // A function nested in a function is free, not a method.
            ("nested", K::Function, None, top.clone(), V::Private, 22),
            ("LATE", K::Const, None, top, V::Private, 29),
        ]
    );
    let new = &symbols.definitions[2];
    assert_eq!(new.qualified_name(), "Parser::new");
    assert_eq!(new.end_line, 4);
}

#[test]
fn every_call_kind_is_found_with_its_enclosing_function() {
    let symbols = extracted();
    let caller_name = |call: &CallSite| {
        call.caller
            .map(|index| symbols.definitions[index].qualified_name())
    };

    let found: Vec<_> = symbols
        .calls
        .iter()
        .map(|call| {
            (
                call.name.as_str(),
                call.kind.clone(),
                call.line,
                caller_name(call),
            )
        })
        .collect();
    let qualified = |owner: &str| CallKind::Qualified(owner.into());
    let within = |name: &str| Some(name.to_owned());
    assert_eq!(
        found,
        [
            // `Self` is the enclosing impl's type.
            ("build", qualified("Parser"), 4, within("Parser::new")),
            ("write", CallKind::Macro, 8, within("Parser::fmt")),
            // A call on `self` is told apart from one on any other value.
            ("visit", CallKind::SelfMethod, 15, within("Visit::walk")),
            ("helper", CallKind::Plain, 23, within("free")),
            ("new", qualified("Parser"), 24, within("free")),
            // Only the segment before the name is kept.
            ("new", qualified("Parser"), 25, within("free")),
            ("shout", CallKind::Macro, 26, within("free")),
            // A turbofish method call is still a method call.
            ("parse", CallKind::Method, 27, within("free")),
            // Outside any function there is no caller.
            ("compute", CallKind::Plain, 29, None),
        ]
    );
}

#[test]
fn a_call_on_self_is_told_apart_from_one_on_a_field_of_self() {
    let source = "impl Walker {\n    fn walk(&self) { self.step(); self.inner.step(); Self::step(self); }\n}\n";

    let symbols = extract_rust(source, BUDGET).unwrap();

    let kinds: Vec<_> = symbols.calls.iter().map(|call| call.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            CallKind::SelfMethod,
            CallKind::Method,
            CallKind::Qualified("Walker".into()),
        ]
    );
}

#[test]
fn test_code_is_marked_by_its_attributes_and_by_its_module() {
    let source = r#"fn shipped() {}
#[test]
fn unit() {}
#[tokio::test(flavor = "multi_thread")]
async fn asynchronous() {}
#[cfg(test)]
/// A doc comment between the attribute and the item.
fn only_in_tests() {}
#[cfg(test)]
mod tests {
    fn helper() {}
    struct Fixture;
}
#[cfg(test)]
impl Shipped {
    fn fake() -> Self { Shipped }
}
#[derive(Debug)]
struct Shipped;
#[testing]
fn not_a_test_attribute() {}
"#;

    let symbols = extract_rust(source, BUDGET).unwrap();

    let marked: Vec<_> = symbols
        .definitions
        .iter()
        .map(|symbol| (symbol.name.as_str(), symbol.is_test))
        .collect();
    assert_eq!(
        marked,
        [
            ("shipped", false),
            ("unit", true),
            ("asynchronous", true),
            ("only_in_tests", true),
            ("tests", true),
            ("helper", true),
            ("Fixture", true),
            ("fake", true),
            ("Shipped", false),
            ("not_a_test_attribute", false),
        ]
    );
}

#[test]
fn a_malformed_file_keeps_what_recovery_found_and_says_so() {
    let source = "fn good() { helper(); }\nfn broken( {\n";

    let symbols = extract_rust(source, BUDGET).expect("error recovery still yields a tree");

    assert!(symbols.has_errors);
    assert!(
        symbols
            .definitions
            .iter()
            .any(|symbol| symbol.name == "good"),
        "{:?}",
        symbols.definitions
    );
    assert!(symbols.calls.iter().any(|call| call.name == "helper"));
}

#[test]
fn an_exhausted_budget_is_an_error_not_a_partial_result() {
    let source = "fn f() { a(); }\n".repeat(20_000);

    let outcome = extract_rust(&source, Duration::ZERO);

    assert_eq!(outcome, Err(ExtractError::Budget(Duration::ZERO)));
}

#[test]
fn deep_nesting_is_walked_without_recursion() {
    // Deep enough to overflow a recursive walk on a test thread's stack.
    let depth = 50_000;
    let source = format!(
        "fn f() {{ {}inner(){} }}",
        "(".repeat(depth),
        ")".repeat(depth)
    );

    let symbols = extract_rust(&source, Duration::from_secs(30)).expect("deep nesting parses");

    assert!(symbols.calls.iter().any(|call| call.name == "inner"));
}

#[test]
fn an_empty_file_defines_nothing() {
    let symbols = extract_rust("", BUDGET).unwrap();

    assert_eq!(symbols, FileSymbols::default());
}

#[test]
fn use_declarations_list_each_imported_name_with_its_path_and_scope() {
    const USES: &str = r#"use crate::graph::{self, Node as GraphNode, edge::{weight, Edge}};
use std::collections::*;
use super::run;
pub use ::outer::Thing;
mod inner {
    use crate::util::clamp;
}
fn work() {
    use self::local::step;
    step();
}
"#;
    let symbols = extract_rust(USES, BUDGET).unwrap();
    assert!(!symbols.has_errors);

    let found: Vec<_> = symbols
        .imports
        .iter()
        .map(|import| {
            (
                import.name.as_str(),
                import.path.join("::"),
                import.module_path.join("::"),
                import
                    .function
                    .map(|index| symbols.definitions[index].name.as_str()),
                import.line,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("graph", "crate::graph".to_owned(), String::new(), None, 1),
            (
                "GraphNode",
                "crate::graph::Node".to_owned(),
                String::new(),
                None,
                1
            ),
            (
                "weight",
                "crate::graph::edge::weight".to_owned(),
                String::new(),
                None,
                1
            ),
            (
                "Edge",
                "crate::graph::edge::Edge".to_owned(),
                String::new(),
                None,
                1
            ),
            ("*", "std::collections".to_owned(), String::new(), None, 2),
            ("run", "super::run".to_owned(), String::new(), None, 3),
            ("Thing", "outer::Thing".to_owned(), String::new(), None, 4),
            (
                "clamp",
                "crate::util::clamp".to_owned(),
                "inner".to_owned(),
                None,
                6
            ),
            (
                "step",
                "self::local::step".to_owned(),
                String::new(),
                Some("work"),
                9
            ),
        ],
        "a glob (`std::collections::*`) is kept as the module it names"
    );
    let flagged: Vec<_> = symbols
        .imports
        .iter()
        .filter(|import| import.glob || import.visibility != Visibility::Private)
        .map(|import| (import.name.as_str(), import.visibility, import.glob))
        .collect();
    assert_eq!(
        flagged,
        [
            ("*", Visibility::Private, true),
            ("Thing", Visibility::Public, false),
        ]
    );
}

#[test]
fn glob_imports_inside_groups_and_re_exports_keep_their_module_and_visibility() {
    let symbols = extract_rust(
        "pub(crate) use crate::a::{b::*, c};\npub use self::*;\nuse *;\n",
        BUDGET,
    )
    .unwrap();
    let found: Vec<_> = symbols
        .imports
        .iter()
        .map(|import| {
            (
                import.name.as_str(),
                import.path.join("::"),
                import.visibility,
                import.glob,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("*", "crate::a::b".to_owned(), Visibility::PubCrate, true),
            ("c", "crate::a::c".to_owned(), Visibility::PubCrate, false),
            ("*", "self".to_owned(), Visibility::Public, true),
        ],
        "a glob with no module names nothing to record"
    );
}

#[test]
fn deeply_nested_use_trees_are_walked_without_recursion_and_long_paths_dropped() {
    let nested =
        |depth: usize| format!("use a::{}leaf{};", "{b::".repeat(depth), "}".repeat(depth));
    let started = std::time::Instant::now();
    let deep =
        extract_rust(&nested(20_000), Duration::from_secs(30)).expect("deep use tree parses");
    assert!(deep.imports.is_empty(), "a path past the limit is not kept");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the walk does not copy a path for every level: {:?}",
        started.elapsed()
    );

    // `a`, then one `b` per group, then `leaf`.
    let longest = extract_rust(&nested(30), BUDGET).unwrap();
    assert_eq!(longest.imports.len(), 1);
    assert_eq!(longest.imports[0].path.len(), 32);
    assert!(
        extract_rust(&nested(31), BUDGET)
            .unwrap()
            .imports
            .is_empty()
    );
}

#[test]
fn a_qualified_call_keeps_its_whole_qualifier_path() {
    const CALLS: &str = r#"impl Walker {
    fn walk() {
        Self::make();
        a::b::run();
        super::super::go();
        crate::top();
        Vec::<u8>::new();
        ::rooted();
        plain();
    }
}
"#;
    let symbols = extract_rust(CALLS, BUDGET).unwrap();
    let paths: Vec<_> = symbols
        .calls
        .iter()
        .map(|call| (call.name.as_str(), call.path.join("::")))
        .collect();
    assert_eq!(
        paths,
        [
            ("make", "Walker".to_owned()),
            ("run", "a::b".to_owned()),
            ("go", "super::super".to_owned()),
            ("top", "crate".to_owned()),
            ("new", String::new()),
            ("rooted", String::new()),
            ("plain", String::new()),
        ],
        "`Self` is the impl's type; a generic qualifier is not a plain path"
    );
    assert_eq!(
        symbols.calls[2].kind,
        CallKind::Qualified("super".into()),
        "the qualifier itself is still the last segment"
    );
}
