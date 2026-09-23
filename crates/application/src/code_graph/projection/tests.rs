use std::path::Path;
use std::time::Duration;

use super::*;

const LIB: &str = "pub mod parser;
pub mod util;
pub fn run() { parser::parse(\"x\"); }
";

const PARSER: &str = "pub fn parse(input: &str) -> usize {
    let n = helper(input);
    util::count(input, n)
}
fn helper(input: &str) -> usize { 1 }
pub struct Parsed;
";

const UTIL: &str = "pub fn count(
    input: &str,
    extra: usize,
) -> usize {
    extra
}
";

const INTEGRATION: &str = "#[test]
fn parses() { parser::parse(\"a\"); }
";

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn project() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/lib.rs", LIB);
    write(root.path(), "src/parser.rs", PARSER);
    write(root.path(), "src/util.rs", UTIL);
    write(root.path(), "tests/it.rs", INTEGRATION);
    root
}

async fn map_of(root: &Path, targets: &[&str]) -> Option<String> {
    let targets: Vec<String> = targets.iter().map(|&path| path.to_owned()).collect();
    // WHY a long wait: these tests are about content, and a loaded machine
    // must not turn a cold index into an "unavailable" map.
    CodeGraphService::new(root.to_path_buf())
        .code_map_within(&targets, Duration::from_secs(30))
        .await
}

fn assert_has_line(map: &str, line: &str) {
    assert!(
        map.lines().any(|got| got == line),
        "missing `{line}` in:\n{map}"
    );
}

#[tokio::test]
async fn a_target_lists_its_callers_and_callees_with_how_each_was_matched() {
    let root = project();

    let map = map_of(root.path(), &["src/parser.rs"]).await.unwrap();

    assert!(map.starts_with(PREAMBLE), "{map}");
    assert_has_line(&map, "## src/parser.rs");
    assert_has_line(&map, "parse (line 1)");
    assert_has_line(&map, "  called by:");
    assert_has_line(&map, "    - run  src/lib.rs:3  [qualified]: `pub fn run()`");
    assert_has_line(&map, "    + 1 test function, not listed");
    assert_has_line(&map, "  calls:");
    assert_has_line(&map, "    - helper  line 5  [by name]");
    assert_has_line(
        &map,
        "    - count  src/util.rs:1  [qualified]: `pub fn count(input: &str, extra: usize) -> usize`",
    );
    // WHY: a struct has no calls, and a definition without edges adds nothing.
    assert!(!map.contains("Parsed"), "{map}");
    assert!(!map.contains("not covered"), "{map}");
}

#[tokio::test]
async fn targets_outside_the_index_are_named_and_non_rust_targets_are_skipped() {
    let root = project();

    assert_eq!(
        map_of(root.path(), &["README.md", "Cargo.toml"]).await,
        None
    );

    let map = map_of(root.path(), &["src/new.rs", "README.md"])
        .await
        .unwrap();
    assert_has_line(&map, "## src/new.rs");
    assert_has_line(&map, "not in the code index: new, unparsable, or excluded");
    assert!(!map.contains("README"), "{map}");

    let map = map_of(root.path(), &["src/util.rs"]).await.unwrap();
    assert_has_line(&map, "count (line 1)");
    assert_has_line(
        &map,
        "    - parse  src/parser.rs:1  [qualified]: `pub fn parse(input: &str) -> usize`",
    );
}

#[tokio::test]
async fn an_unavailable_index_is_stated_instead_of_failing() {
    let missing = tempfile::tempdir().unwrap().path().join("gone");

    let map = map_of(&missing, &["src/lib.rs"]).await.unwrap();

    assert!(map.starts_with("code map unavailable: "), "{map}");
}

#[tokio::test]
async fn one_service_sees_files_change_between_maps() {
    let root = project();
    let service = CodeGraphService::new(root.path().to_path_buf());
    let targets = vec!["src/parser.rs".to_owned()];

    service.refresh().await.unwrap();
    let before = service.code_map(&targets).await.unwrap();
    assert!(before.contains("- run  src/lib.rs:3"), "{before}");

    // WHY a different length: the refresh compares size and mtime, and a
    // same-size rewrite within the mtime granularity would look unchanged.
    write(
        root.path(),
        "src/lib.rs",
        "pub mod parser;\npub mod util;\npub fn run() {}\n",
    );
    let after = service.code_map(&targets).await.unwrap();
    assert!(!after.contains("src/lib.rs"), "{after}");
}

#[tokio::test]
async fn a_map_past_its_byte_limit_keeps_whole_entries_and_counts_the_rest() {
    let root = tempfile::tempdir().unwrap();
    let mut target = String::new();
    let mut callers = String::new();
    for index in 0..400 {
        target.push_str(&format!("pub fn target_{index}() {{}}\n"));
        callers.push_str(&format!(
            "pub fn caller_with_a_long_name_{index}(a: usize, b: usize) {{ big::target_{index}(); }}\n"
        ));
    }
    write(root.path(), "src/big.rs", &target);
    write(root.path(), "src/callers.rs", &callers);

    let map = map_of(root.path(), &["src/big.rs"]).await.unwrap();

    assert!(map.len() <= MAX_CODE_MAP_BYTES, "{} bytes", map.len());
    let note = map
        .lines()
        .find(|line| line.starts_with("not covered: "))
        .expect("the omission is stated");
    assert!(
        note.contains("more entries omitted at the code map's 16 KiB limit"),
        "{note}"
    );
    // WHY: every listed definition keeps its caller line.
    let listed = map.lines().filter(|line| line.contains(" (line ")).count();
    let callers_listed = map
        .lines()
        .filter(|line| line.contains("- caller_with_a_long_name_"))
        .count();
    assert!(listed > 0);
    assert_eq!(listed, callers_listed);
}

#[tokio::test]
async fn a_slow_refresh_is_not_waited_for_and_finishes_in_the_background() {
    let root = project();
    let service = CodeGraphService::new(root.path().to_path_buf());
    let targets = vec!["src/parser.rs".to_owned()];

    // WHY hold the refresh lock: it stands in for a slow first index,
    // deterministically, without timing the parser.
    let held = service.inner.refresh.lock().await;
    let cold = service
        .code_map_within(&targets, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(
        cold,
        "code map unavailable: the project's code index is still being built"
    );
    drop(held);

    // The refresh the cold map started completes on its own.
    tokio::time::timeout(Duration::from_secs(30), async {
        while service.read().await.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the background refresh finished");

    let held = service.inner.refresh.lock().await;
    let stale = service
        .code_map_within(&targets, Duration::ZERO)
        .await
        .unwrap();
    drop(held);
    assert!(stale.contains("- run  src/lib.rs:3"), "{stale}");
    assert!(
        stale.lines().any(|line| line
            == "not covered: the index was still refreshing; entries may not reflect recent edits"),
        "{stale}"
    );

    let fresh = service.code_map(&targets).await.unwrap();
    assert!(!fresh.contains("not covered"), "{fresh}");
}

#[test]
fn a_header_is_quoted_up_to_its_body_and_marked_when_cut() {
    let source: Vec<String> = [
        "pub(crate) async fn wide(",
        "    &self,",
        "    targets: &[String],",
        "    wait: Duration,",
        ") -> Option<String> {",
        "    None",
        "}",
    ]
    .map(str::to_owned)
    .to_vec();

    assert_eq!(
        signature(Some(&source), 1, 7).as_deref(),
        Some(
            "pub(crate) async fn wide(&self, targets: &[String], wait: Duration) -> Option<String>"
        )
    );
    assert_eq!(
        signature(Some(&source), 1, 3).as_deref(),
        Some("pub(crate) async fn wide(&self, targets: &[String], …")
    );
    assert_eq!(signature(None, 1, 7), None);
    assert_eq!(signature(Some(&source), 99, 99), None);
}
