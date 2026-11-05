use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{Tool, ToolResult};
use koteli_infrastructure::repository::WorkingTreeRepository;
use serde_json::{Value, json};

use super::*;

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

fn write(root: &Path, relative: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn project() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/parser.rs", PARSER);
    write(root.path(), "src/lexer.rs", LEXER);
    root
}

struct Tools {
    find_symbol: Arc<dyn Tool>,
    find_references: Arc<dyn Tool>,
    call_graph: Arc<dyn Tool>,
    module_graph: Arc<dyn Tool>,
    overlay: Arc<WorkspaceRepository>,
}

fn tools_for(project_root: &Path, turn_root: &Path) -> Tools {
    let service = CodeGraphService::new(project_root.to_path_buf());
    let overlay = Arc::new(WorkspaceRepository::new(Arc::new(
        WorkingTreeRepository::new(turn_root.to_path_buf()),
    )));
    let tools = turn_tools(&service, turn_root, overlay.clone());
    let named = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.def().name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} is offered"))
    };
    Tools {
        find_symbol: named("find_symbol"),
        find_references: named("find_references"),
        call_graph: named("call_graph"),
        module_graph: named("module_graph"),
        overlay,
    }
}

async fn text(tool: &Arc<dyn Tool>, args: Value) -> String {
    match tool.call(args.clone()).await {
        ToolResult::Text(text) => text,
        ToolResult::Error(error) => panic!("{args} failed: {error}"),
    }
}

async fn error(tool: &Arc<dyn Tool>, args: Value) -> String {
    match tool.call(args.clone()).await {
        ToolResult::Error(error) => error,
        ToolResult::Text(text) => panic!("{args} must fail: {text}"),
    }
}

#[tokio::test]
async fn a_refresh_follows_additions_changes_and_deletions() {
    let root = project();
    let service = CodeGraphService::new(root.path().to_path_buf());

    let first = service.refresh().await.unwrap();
    assert_eq!(
        first,
        IndexStatus {
            files: 2,
            skipped: 0,
            truncated: false
        }
    );

    // A different length is a different stamp, whatever the clock says.
    write(
        root.path(),
        "src/lexer.rs",
        "pub fn renamed_entirely() {}\n",
    );
    write(root.path(), "src/extra.rs", "pub fn extra() {}\n");
    std::fs::remove_file(root.path().join("src/parser.rs")).unwrap();
    let second = service.refresh().await.unwrap();

    assert_eq!(second.files, 2);
    let index = service.read().await;
    let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
    let view = index.view(&overlay, &hidden);
    assert!(view.find_symbol("tokenize", None).is_empty());
    assert_eq!(view.find_symbol("renamed_entirely", None).len(), 1);
    assert_eq!(view.find_symbol("extra", None).len(), 1);
    assert!(view.find_symbol("Parser", None).is_empty());
}

#[tokio::test]
async fn a_refresh_names_each_library_crate_from_its_manifest() {
    let root = tempfile::tempdir().unwrap();
    let at = root.path();
    write(at, "Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    write(
        at,
        "crates/core/Cargo.toml",
        "[package]\nname = \"koteli-core\"\n",
    );
    write(
        at,
        "crates/core/src/lib.rs",
        "pub mod repo;\npub use repo::fetch;\n",
    );
    write(at, "crates/core/src/repo.rs", "pub fn fetch() {}\n");
    write(
        at,
        "crates/other/Cargo.toml",
        "[package]\nname = \"other\"\n[lib]\nname = \"renamed_other\"\n",
    );
    write(at, "crates/other/src/lib.rs", "pub fn fetch() {}\n");
    // Two crates of one name: neither is named.
    write(at, "dup/a/Cargo.toml", "[package]\nname = \"twin\"\n");
    write(at, "dup/a/src/lib.rs", "pub fn twin() {}\n");
    write(at, "dup/b/Cargo.toml", "[package]\nname = \"twin\"\n");
    write(at, "dup/b/src/lib.rs", "pub fn twin() {}\n");
    // No manifest beside it, and a manifest that does not parse.
    write(at, "loose/src/lib.rs", "pub fn loose() {}\n");
    write(at, "broken/Cargo.toml", "[package\n");
    write(at, "broken/src/lib.rs", "pub fn broken() {}\n");
    write(
        at,
        "crates/app/src/main.rs",
        "use koteli_core::fetch;\nfn go() { fetch(); }\n",
    );
    let service = CodeGraphService::new(at.to_path_buf());
    service.refresh().await.unwrap();

    {
        let index = service.read().await;
        assert_eq!(
            index.crates(),
            &BTreeMap::from([
                (
                    "koteli_core".to_owned(),
                    "crates/core/src/lib.rs".to_owned()
                ),
                (
                    "renamed_other".to_owned(),
                    "crates/other/src/lib.rs".to_owned()
                ),
            ])
        );
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let go = view.find_symbol("go", None)[0];
        let callees = view.call_graph(go, koteli_semantic::Direction::Callees, 1, 10);
        let reached: Vec<_> = callees
            .nodes
            .iter()
            .map(|node| {
                (
                    node.symbol.file,
                    node.provenance.describe(),
                    node.candidates,
                )
            })
            .collect();
        assert_eq!(reached, [("crates/core/src/repo.rs", "import", 1)]);
    }

    // A renamed package is picked up by the next refresh, though no `.rs`
    // file changed.
    write(
        at,
        "crates/core/Cargo.toml",
        "[package]\nname = \"core-two\"\n",
    );
    service.refresh().await.unwrap();
    assert!(service.read().await.crates().contains_key("core_two"));
    assert!(!service.read().await.crates().contains_key("koteli_core"));
}

#[tokio::test]
async fn dependencies_a_crate_renames_reach_their_crate_from_its_files() {
    let root = tempfile::tempdir().unwrap();
    let at = root.path();
    write(
        at,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n[workspace.dependencies]\nshared = { package = \"koteli-core\", path = \"crates/core\" }\n",
    );
    write(
        at,
        "crates/core/Cargo.toml",
        "[package]\nname = \"koteli-core\"\n",
    );
    write(at, "crates/core/src/lib.rs", "pub fn fetch() {}\n");
    write(at, "dup/a/Cargo.toml", "[package]\nname = \"twin\"\n");
    write(at, "dup/a/src/lib.rs", "pub fn twin() {}\n");
    write(at, "dup/b/Cargo.toml", "[package]\nname = \"twin\"\n");
    write(at, "dup/b/src/lib.rs", "pub fn twin() {}\n");
    // A binary: its renames count though no crate reaches it by name.
    write(
        at,
        "crates/app/Cargo.toml",
        r#"[package]
name = "app"
[dependencies]
kc = { package = "koteli-core", path = "../core" }
shared = { workspace = true }
gone = { package = "not-listed" }
t = { package = "twin" }
[target.'cfg(unix)'.dev-dependencies]
unix-core = { package = "koteli-core" }
"#,
    );
    write(at, "crates/app/src/main.rs", "fn go() { kc::fetch(); }\n");
    write(
        at,
        "crates/tool/Cargo.toml",
        "[package]\nname = \"tool\"\n[dependencies]\nk = { package = \"koteli-core\" }\n",
    );
    write(at, "crates/tool/src/lib.rs", "pub fn tool() {}\n");
    let service = CodeGraphService::new(at.to_path_buf());
    service.refresh().await.unwrap();

    let core = || "crates/core/src/lib.rs".to_owned();
    {
        let index = service.read().await;
        assert_eq!(
            index.aliases(),
            &BTreeMap::from([
                (
                    "crates/app/src/".to_owned(),
                    BTreeMap::from([
                        ("kc".to_owned(), core()),
                        ("shared".to_owned(), core()),
                        ("unix_core".to_owned(), core()),
                    ])
                ),
                (
                    "crates/tool/src/".to_owned(),
                    BTreeMap::from([("k".to_owned(), core())])
                ),
            ]),
            "an unlisted package and a package name two crates share are left out"
        );
        let (overlay, hidden) = (BTreeMap::new(), HashSet::new());
        let view = index.view(&overlay, &hidden);
        let go = view.find_symbol("go", None)[0];
        let callees = view.call_graph(go, koteli_semantic::Direction::Callees, 1, 10);
        let reached: Vec<_> = callees
            .nodes
            .iter()
            .map(|node| (node.symbol.file, node.provenance.describe()))
            .collect();
        assert_eq!(reached, [("crates/core/src/lib.rs", "qualified")]);
    }

    // A rename taken out is dropped by the next refresh, though no `.rs`
    // file changed.
    write(at, "crates/app/Cargo.toml", "[package]\nname = \"app\"\n");
    service.refresh().await.unwrap();
    assert!(
        !service
            .read()
            .await
            .aliases()
            .contains_key("crates/app/src/")
    );
}

#[tokio::test]
async fn files_that_cannot_be_indexed_are_counted_until_they_change() {
    let root = project();
    let oversized = usize::try_from(MAX_FILE_BYTES).unwrap() + 1;
    write(root.path(), "src/big.rs", "a".repeat(oversized));
    write(root.path(), "src/binary.rs", [0xff, 0xfe, 0x00]);
    let service = CodeGraphService::new(root.path().to_path_buf());

    let status = service.refresh().await.unwrap();
    assert_eq!(
        status,
        IndexStatus {
            files: 2,
            skipped: 2,
            truncated: false
        }
    );
    assert_eq!(service.refresh().await.unwrap().skipped, 2);

    write(root.path(), "src/binary.rs", "pub fn fixed() {}\n");
    assert_eq!(
        service.refresh().await.unwrap(),
        IndexStatus {
            files: 3,
            skipped: 1,
            truncated: false
        },
        "a changed file is tried again"
    );
}

#[tokio::test]
async fn find_symbol_lists_definitions_with_paths_kinds_and_visibility() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    let found = text(&tools.find_symbol, json!({ "name": "new" })).await;
    assert!(found.starts_with("2 definitions of `new`:"), "{found}");
    assert!(
        found.contains("src/lexer.rs:3  method  Lexer::new  pub"),
        "{found}"
    );
    assert!(
        found.contains("src/parser.rs:3  method  Parser::new  pub"),
        "{found}"
    );
    assert!(
        found.ends_with("(Syntactic index of 2 Rust files.)"),
        "{found}"
    );

    let owned = text(&tools.find_symbol, json!({ "name": "Parser::new" })).await;
    assert!(
        owned.starts_with("1 definition of `Parser::new`:"),
        "{owned}"
    );

    let structs = text(
        &tools.find_symbol,
        json!({ "name": "Lexer", "kind": "struct" }),
    )
    .await;
    assert!(
        structs.contains("src/lexer.rs:1  struct  Lexer  pub"),
        "{structs}"
    );

    let missing = text(&tools.find_symbol, json!({ "name": "absent" })).await;
    assert!(
        missing.starts_with("No definition named `absent`"),
        "{missing}"
    );

    let limited = text(
        &tools.find_symbol,
        json!({ "name": "new", "max_results": 1 }),
    )
    .await;
    assert!(
        limited.contains("… and 1 more; raise max_results"),
        "{limited}"
    );
}

#[tokio::test]
async fn find_references_lists_call_sites_with_their_callers() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    let found = text(&tools.find_references, json!({ "name": "helper" })).await;

    assert!(found.starts_with("3 call sites name `helper`"), "{found}");
    assert!(
        found.contains("src/lexer.rs:10  call  in tokenize"),
        "{found}"
    );
    assert!(
        found.contains("src/lexer.rs:11  call  in tokenize"),
        "{found}"
    );
    assert!(
        found.contains("src/parser.rs:4  call  in Parser::build"),
        "{found}"
    );
    let none = text(&tools.find_references, json!({ "name": "absent" })).await;
    assert!(
        none.starts_with("Nothing in the code index calls `absent`"),
        "{none}"
    );
}

#[tokio::test]
async fn call_graph_shows_each_edge_with_how_it_was_matched() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    let callees = text(
        &tools.call_graph,
        json!({ "symbol": "tokenize", "direction": "callees" }),
    )
    .await;
    assert!(
        callees.starts_with("Callees of tokenize (src/lexer.rs:7), 1 level deep"),
        "{callees}"
    );
    for edge in [
        "- Lexer::new  src/lexer.rs:3  [qualified; line 8]",
        "- helper  src/lexer.rs:6  [by name; line 10]",
        "- helper  src/parser.rs:8  [qualified; line 11]",
        "- shout  src/lexer.rs:15  [macro; line 12]",
        "+ method calls matched by name only (.step()) could reach 2 methods in the index, or \
         methods outside it; the receivers' types decide",
    ] {
        assert!(callees.contains(edge), "missing {edge:?} in {callees}");
    }
    assert!(
        !callees.contains("- Lexer::step") && !callees.contains("- Parser::step"),
        "`lexer.step()` is summarized, not listed: {callees}"
    );

    let callers = text(
        &tools.call_graph,
        json!({ "symbol": "Parser::build", "direction": "callers", "depth": 2 }),
    )
    .await;
    assert!(callers.contains("2 levels deep"), "{callers}");
    assert!(
        callers.contains("- Parser::new  src/parser.rs:3  [qualified; line 3]"),
        "{callers}"
    );

    let absent = text(
        &tools.call_graph,
        json!({ "symbol": "absent", "direction": "callers" }),
    )
    .await;
    assert!(
        absent.starts_with("No function or method named `absent`"),
        "{absent}"
    );
}

#[tokio::test]
async fn call_graph_counts_candidates_and_sums_up_name_only_callers() {
    let root = project();
    write(root.path(), "src/main.rs", "fn main() { helper(); }\n");
    let tools = tools_for(root.path(), root.path());

    let callees = text(
        &tools.call_graph,
        json!({ "symbol": "main", "direction": "callees" }),
    )
    .await;
    for edge in [
        "- helper  src/lexer.rs:6  [by name; line 1, 2 candidates]",
        "- helper  src/parser.rs:8  [by name; line 1, 2 candidates]",
    ] {
        assert!(callees.contains(edge), "missing {edge:?} in {callees}");
    }

    let callers = text(
        &tools.call_graph,
        json!({ "symbol": "Parser::step", "direction": "callers" }),
    )
    .await;
    assert!(
        callers.contains("- Parser::run  src/parser.rs:5  [self method; line 5]"),
        "{callers}"
    );
    assert!(
        callers.contains(
            "+ 1 caller calls .step() on a value whose type syntax cannot see: matched by \
             method name only, and 2 methods in the index have that name (find_references \
             lists these calls)"
        ),
        "{callers}"
    );
    assert!(!callers.contains("- tokenize"), "{callers}");
}

#[tokio::test]
async fn test_code_is_marked_wherever_it_is_listed() {
    let root = project();
    write(
        root.path(),
        "src/checks.rs",
        "#[test]\nfn lexes() { tokenize(); }\n",
    );
    let tools = tools_for(root.path(), root.path());

    let defined = text(&tools.find_symbol, json!({ "name": "lexes" })).await;
    assert!(
        defined.contains("src/checks.rs:2  function  lexes (test)  private"),
        "{defined}"
    );
    let shipped = text(&tools.find_symbol, json!({ "name": "tokenize" })).await;
    assert!(
        shipped.contains("src/lexer.rs:7  function  tokenize  pub"),
        "{shipped}"
    );

    let references = text(&tools.find_references, json!({ "name": "tokenize" })).await;
    assert!(
        references.contains("src/checks.rs:2  call  in lexes (test)"),
        "{references}"
    );

    let callers = text(
        &tools.call_graph,
        json!({ "symbol": "tokenize", "direction": "callers" }),
    )
    .await;
    assert!(
        callers.contains("- lexes (test)  src/checks.rs:2  [by name; line 2]"),
        "{callers}"
    );
}

#[tokio::test]
async fn an_ambiguous_call_graph_name_lists_its_candidates() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    let refused = error(
        &tools.call_graph,
        json!({ "symbol": "new", "direction": "callers" }),
    )
    .await;

    assert!(
        refused.starts_with("`new` names 2 functions; pass one as Owner::name or module::name:"),
        "{refused}"
    );
    assert!(refused.contains("Lexer::new (src/lexer.rs:3)"), "{refused}");
    assert!(
        refused.contains("Parser::new (src/parser.rs:3)"),
        "{refused}"
    );

    // Free functions have no owner: their module or file tells them apart.
    let shared = error(
        &tools.call_graph,
        json!({ "symbol": "helper", "direction": "callers" }),
    )
    .await;
    assert!(shared.starts_with("`helper` names 2 functions"), "{shared}");
    let chosen = text(
        &tools.call_graph,
        json!({ "symbol": "parser::helper", "direction": "callers" }),
    )
    .await;
    assert!(
        chosen.starts_with("Callers of helper (src/parser.rs:8)"),
        "{chosen}"
    );
}

#[tokio::test]
async fn call_graph_shows_what_lies_inside_the_root_beyond_code_outside_it() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "app/src/main.rs",
        "fn main() { bridge(); hidden(); }\npub fn back() {}\n",
    );
    write(
        root.path(),
        "lib/src/lib.rs",
        "pub fn bridge() { back(); }\npub fn hidden() {}\n",
    );
    let tools = tools_for(root.path(), &root.path().join("app"));

    let callees = text(
        &tools.call_graph,
        json!({ "symbol": "main", "direction": "callees", "depth": 2 }),
    )
    .await;
    // `back` is called from outside the root, so its call line is not shown.
    assert!(
        callees.contains("\n- (outside this turn's root)\n  - back  src/main.rs:2  [by name]\n"),
        "{callees}"
    );
    assert!(
        callees.contains("\n1 edge outside this turn's root is not shown.\n"),
        "`hidden` leads nowhere inside the root: {callees}"
    );

    let callers = text(
        &tools.call_graph,
        json!({ "symbol": "back", "direction": "callers", "depth": 2 }),
    )
    .await;
    assert!(
        callers.contains(
            "\n- (outside this turn's root)\n  - main  src/main.rs:1  [by name; line 1]\n"
        ),
        "{callers}"
    );

    let shallow = text(
        &tools.call_graph,
        json!({ "symbol": "back", "direction": "callers" }),
    )
    .await;
    assert!(
        shallow.contains("\n1 edge outside this turn's root is not shown.\n"),
        "{shallow}"
    );
    assert!(
        !shallow.contains("Nothing in the code index calls it"),
        "an edge outside the root is still an edge: {shallow}"
    );

    for answer in [&callees, &callers, &shallow] {
        for outside in ["bridge", "hidden", "lib/"] {
            assert!(!answer.contains(outside), "{outside} leaked: {answer}");
        }
    }
}

#[tokio::test]
async fn malformed_arguments_are_refused() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    for args in [
        json!({}),
        json!({ "name": "  " }),
        json!({ "name": "x".repeat(MAX_NAME_CHARS_FOR_TESTS + 1) }),
        json!({ "name": "x", "kind": "impl" }),
        json!({ "name": "x", "max_results": 0 }),
        json!({ "name": "x", "max_results": 1_000 }),
    ] {
        error(&tools.find_symbol, args).await;
    }
    error(&tools.find_references, json!({ "name": 3 })).await;
    for args in [
        json!({ "symbol": "tokenize" }),
        json!({ "symbol": "tokenize", "direction": "sideways" }),
        json!({ "symbol": "tokenize", "direction": "callers", "depth": 4 }),
        json!({ "symbol": "tokenize", "direction": "callers", "max_nodes": 0 }),
    ] {
        error(&tools.call_graph, args).await;
    }
    for args in [
        json!({ "module": "src/lexer.rs" }),
        json!({ "module": "src/lexer.rs", "direction": "callers" }),
        json!({ "direction": "dependents" }),
    ] {
        error(&tools.module_graph, args).await;
    }
}

/// A workspace of a library crate and a binary crate that uses it.
fn two_crates() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let at = root.path();
    write(at, "Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    write(
        at,
        "crates/core/Cargo.toml",
        "[package]\nname = \"koteli-core\"\n",
    );
    write(at, "crates/core/src/lib.rs", "pub mod repo;\n");
    write(at, "crates/core/src/repo.rs", "pub fn fetch() {}\n");
    write(at, "crates/app/Cargo.toml", "[package]\nname = \"app\"\n");
    write(
        at,
        "crates/app/src/main.rs",
        "use koteli_core::repo::fetch;\nuse serde::Serialize;\nfn main() { koteli_core::repo::fetch(); }\n",
    );
    root
}

#[tokio::test]
async fn module_graph_answers_for_files_and_crates_in_both_directions() {
    let root = two_crates();
    let tools = tools_for(root.path(), root.path());
    let ask = |module: &str, direction: &str| json!({ "module": module, "direction": direction });

    let uses = text(
        &tools.module_graph,
        ask("crates/app/src/main.rs", "dependencies"),
    )
    .await;
    assert!(
        uses.starts_with(
            "`crates/app/src/main.rs` depends on 1 file and 1 outside crate (line numbers are \
             where it names them):\n- crates/core/src/repo.rs  [lines 1, 3]\n- serde (outside \
             the index)  [line 2]\n(Syntactic index of 3 Rust files.)"
        ),
        "{uses}"
    );
    let used_by = text(
        &tools.module_graph,
        ask("./crates/core/src/repo.rs", "dependents"),
    )
    .await;
    assert!(
        used_by.starts_with(
            "1 file depends on `crates/core/src/repo.rs` (line numbers are in the depending \
             files):\n- crates/app/src/main.rs  [lines 1, 3]\n"
        ),
        "{used_by}"
    );

    // A crate by its directory (a binary has no library name) and by its
    // package name.
    let app = text(&tools.module_graph, ask("crates/app/", "dependencies")).await;
    assert!(
        app.starts_with(
            "crate crates/app depends on 1 crate and 1 outside crate:\n- crate koteli_core \
             (crates/core/src/lib.rs)  [2 uses in 1 file]\n- serde (outside the index)  [1 use \
             in 1 file]\n"
        ),
        "{app}"
    );
    let core = text(&tools.module_graph, ask("koteli-core", "dependents")).await;
    assert!(
        core.starts_with(
            "1 crate depends on crate koteli_core:\n- crate crates/app \
             (crates/app/src/main.rs)  [2 uses in 1 file]\n"
        ),
        "{core}"
    );

    let nothing = text(
        &tools.module_graph,
        ask("crates/app/src/main.rs", "dependents"),
    )
    .await;
    assert!(
        nothing.starts_with("Nothing in the code index depends on `crates/app/src/main.rs`."),
        "{nothing}"
    );
    for unknown in ["crates/core/src/gone.rs", "missing", "crates/none"] {
        let answer = text(&tools.module_graph, ask(unknown, "dependencies")).await;
        assert!(
            answer.starts_with(&format!("`{unknown}` is no Rust file or crate")),
            "{answer}"
        );
    }
}

#[tokio::test]
async fn module_graph_hides_what_lies_outside_the_turn_root_and_sees_its_changes() {
    let root = two_crates();
    let tools = tools_for(root.path(), &root.path().join("crates/app"));

    let uses = text(
        &tools.module_graph,
        json!({ "module": "src/main.rs", "direction": "dependencies" }),
    )
    .await;
    assert!(
        uses.starts_with(
            "`src/main.rs` depends on 1 outside crate (line numbers are where it names \
             them):\n- serde (outside the index)  [line 2]\n1 module outside this turn's root \
             is not shown.\n"
        ),
        "{uses}"
    );
    assert!(!uses.contains("core"), "{uses}");
    let core = text(
        &tools.module_graph,
        json!({ "module": "koteli_core", "direction": "dependents" }),
    )
    .await;
    assert!(
        core.starts_with("`koteli_core` is no Rust file or crate"),
        "{core}"
    );

    tools
        .overlay
        .write_file(Path::new("src/main.rs"), b"fn main() {}\n")
        .await
        .unwrap();
    let staged = text(
        &tools.module_graph,
        json!({ "module": "src", "direction": "dependencies" }),
    )
    .await;
    assert!(
        staged.starts_with("`src` is no Rust file or crate"),
        "a bare directory name is a crate name: {staged}"
    );
    let staged = text(
        &tools.module_graph,
        json!({ "module": "src/main.rs", "direction": "dependencies" }),
    )
    .await;
    assert!(
        staged.starts_with(
            "`src/main.rs` depends on no other module of the code index and no outside crate."
        ),
        "{staged}"
    );
}

/// The tools' name limit, restated so the test notices if it moves.
const MAX_NAME_CHARS_FOR_TESTS: usize = 200;

#[tokio::test]
async fn a_turn_sees_its_own_changes_and_only_its_own_root() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "app/src/main.rs",
        "fn main() { helper(); }\nfn helper() {}\n",
    );
    write(root.path(), "other/src/lib.rs", "pub fn helper() {}\n");
    let turn_root = root.path().join("app");
    let tools = tools_for(root.path(), &turn_root);

    let found = text(&tools.find_symbol, json!({ "name": "helper" })).await;
    assert!(
        found.starts_with("1 definition of `helper`:"),
        "other/ is outside the turn root: {found}"
    );
    assert!(
        found.contains("src/main.rs:2  function  helper  private"),
        "{found}"
    );

    tools
        .overlay
        .write_file(Path::new("src/fresh.rs"), b"pub fn staged_only() {}\n")
        .await
        .unwrap();
    tools
        .overlay
        .delete_file(Path::new("src/main.rs"))
        .await
        .unwrap();

    let staged = text(&tools.find_symbol, json!({ "name": "staged_only" })).await;
    assert!(
        staged.contains("src/fresh.rs:1  function  staged_only  pub"),
        "{staged}"
    );
    let deleted = text(&tools.find_symbol, json!({ "name": "main" })).await;
    assert!(
        deleted.starts_with("No definition named `main`"),
        "{deleted}"
    );
}

#[test]
fn a_turn_outside_the_project_gets_no_code_graph_tools() {
    let base = tempfile::tempdir().unwrap();
    let project = base.path().join("project");
    let elsewhere = base.path().join("elsewhere");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let service = CodeGraphService::new(project.clone());
    let overlay = Arc::new(WorkspaceRepository::new(Arc::new(
        WorkingTreeRepository::new(elsewhere.clone()),
    )));

    assert!(turn_tools(&service, &elsewhere, overlay.clone()).is_empty());
    assert_eq!(turn_tools(&service, &project, overlay).len(), 4);
}

#[test]
fn definitions_match_the_tools_a_turn_is_given() {
    let root = project();
    let tools = tools_for(root.path(), root.path());

    let names: Vec<_> = definitions().into_iter().map(|def| def.name).collect();

    assert_eq!(
        names,
        [
            "find_symbol",
            "find_references",
            "call_graph",
            "module_graph"
        ]
    );
    for tool in [
        &tools.find_symbol,
        &tools.find_references,
        &tools.call_graph,
        &tools.module_graph,
    ] {
        assert!(
            !tool.def().is_destructive,
            "reading the index changes nothing"
        );
    }
}

#[tokio::test]
async fn warm_builds_the_index_before_any_query() {
    let root = project();
    let service = CodeGraphService::new(root.path().to_path_buf());

    service.warm().await.unwrap();

    assert_eq!(service.read().await.len(), 2);
}

#[tokio::test]
async fn a_closed_graph_stops_a_waiting_refresh_and_writes_nothing() {
    let root = project();
    let service = CodeGraphService::new(root.path().to_path_buf());

    // WHY hold the lock: the refresh is in flight, waiting its turn, when the
    // daemon shuts down.
    let held = service.inner.refresh.lock().await;
    let waiting = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    service.close();
    drop(held);

    assert!(matches!(
        waiting.await.unwrap(),
        Err(CodeGraphError::Closed)
    ));
    assert!(matches!(
        service.refresh().await,
        Err(CodeGraphError::Closed)
    ));
    service.warm().await.unwrap();
    assert!(service.read().await.is_empty());
}

fn names_in(index: &CodeIndex, path: &str) -> Vec<String> {
    index
        .entries()
        .find(|(indexed, _, _)| *indexed == path)
        .map(|(_, _, symbols)| {
            symbols
                .definitions
                .iter()
                .map(|symbol| symbol.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_restarted_graph_keeps_stored_symbols_and_parses_only_changed_files() {
    let root = project();
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("runtime/p/code-graph.json");
    let first = CodeGraphService::with_cache(root.path().to_path_buf(), cache.clone());
    first.warm().await.unwrap();
    // WHY rewritten: a name no parse of the source yields shows the restarted
    // graph took the stored symbols instead of parsing again.
    let stored = std::fs::read_to_string(&cache).unwrap();
    assert!(stored.contains(r#""name":"Parser""#), "{stored}");
    std::fs::write(
        &cache,
        stored.replace(r#""name":"Parser""#, r#""name":"Stored""#),
    )
    .unwrap();
    write(root.path(), "src/lexer.rs", "pub fn relexed() {}\n");

    let second = CodeGraphService::with_cache(root.path().to_path_buf(), cache.clone());
    second.warm().await.unwrap();

    let index = second.read().await;
    assert!(names_in(&index, "src/parser.rs").contains(&"Stored".to_owned()));
    assert_eq!(names_in(&index, "src/lexer.rs"), ["relexed"]);
    drop(index);
    let saved = std::fs::read_to_string(&cache).unwrap();
    assert!(
        saved.contains("relexed"),
        "the changed file is stored again"
    );
}

#[tokio::test]
async fn an_unchanged_index_is_not_stored_again() {
    let root = project();
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("code-graph.json");
    CodeGraphService::with_cache(root.path().to_path_buf(), cache.clone())
        .warm()
        .await
        .unwrap();
    let restarted = CodeGraphService::with_cache(root.path().to_path_buf(), cache.clone());
    restarted.warm().await.unwrap();
    std::fs::remove_file(&cache).unwrap();

    restarted.save().await;

    assert!(!cache.exists());
    assert_eq!(restarted.read().await.len(), 2);
}

#[tokio::test]
async fn a_stored_index_of_another_version_or_damaged_is_rebuilt() {
    for stored in [
        r#"{"version":99,"extraction_version":1,"files":{"src/parser.rs":{"anything":1}}}"#,
        r#"{"version":1,"extraction_version":0,"files":{}}"#,
        "not json",
        r#"{"version":1,"extraction_version":1,"files":{"src/parser.rs":{"stamp":1}}}"#,
    ] {
        let root = project();
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join("code-graph.json");
        std::fs::write(&cache, stored).unwrap();
        let service = CodeGraphService::with_cache(root.path().to_path_buf(), cache.clone());

        service.warm().await.unwrap();

        assert_eq!(service.read().await.len(), 2, "{stored}");
        let rebuilt: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(rebuilt["version"], json!(cache::CACHE_VERSION), "{stored}");
        assert_eq!(
            rebuilt["extraction_version"],
            json!(koteli_semantic::EXTRACTION_VERSION)
        );
    }
}

#[test]
fn the_stored_layout_pins_its_field_names() {
    let mut index = CodeIndex::new();
    index.insert(
        "src/a.rs".into(),
        FileStamp {
            len: 12,
            modified: 1_700_000_000_000_000_000,
        },
        FileSymbols::default(),
    );

    let stored: Value = serde_json::from_slice(&cache::encode(&index).unwrap()).unwrap();

    assert_eq!(
        stored,
        json!({
            "version": 1,
            "extraction_version": koteli_semantic::EXTRACTION_VERSION,
            "files": {"src/a.rs": {
                "stamp": {"len": 12, "modified": 1_700_000_000_000_000_000_u64},
                "symbols": {"definitions": [], "calls": [], "imports": [], "has_errors": false},
            }},
        })
    );
}
