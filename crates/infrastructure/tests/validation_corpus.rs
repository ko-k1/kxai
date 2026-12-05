//! The validation corpus: real cargo on a small fixture crate, one scenario
//! per way a change can pass or fail.
//!
//! It pins today's verdicts (cold, fresh build directory per run) and prints
//! how long each check took, so a faster validation path can be held to the
//! same verdicts. The fixture has no dependencies, so it builds offline in a
//! few seconds; see the timings with:
//!
//! `cargo test -p koteli-infrastructure --test validation_corpus -- --nocapture`

use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use koteli_core::message::WaitClock;
use koteli_core::repository::content_hash;
use koteli_infrastructure::validation::{
    CommandValidationPipeline, ValidationConfig, ValidationPipeline, ValidationStatus,
    WorkspaceView,
};
use koteli_shared::event::{ChangeType, FileChange};
use koteli_shared::id::TaskId;
use koteli_shared::task::{Task, TaskBudget, TaskState, ToolPermissions};

const CARGO_TOML: &str =
    "[package]\nname = \"corpus-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
const BUILD_RS: &str = "fn main() {\n    println!(\"cargo:rerun-if-changed=build.rs\");\n    \
     println!(\"cargo:rustc-env=CORPUS_VALUE=1\");\n}\n";
const LIB_RS: &str = "mod helper;\n\npub fn value() -> u8 {\n    helper::one()\n}\n\n\
     pub fn built() -> &'static str {\n    env!(\"CORPUS_VALUE\")\n}\n\n\
     #[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        \
     assert_eq!(super::value(), 1);\n    }\n\n    #[test]\n    fn built_by_the_script() {\n        \
     assert_eq!(super::built(), \"1\");\n    }\n}\n";
const HELPER_RS: &str = "pub fn one() -> u8 {\n    1\n}\n";
const EXTRA_RS: &str =
    "#[test]\nfn extra_sees_one() {\n    assert_eq!(corpus_fixture::value(), 1);\n}\n";

/// The fixture crate: a build script, a module, unit tests, and an
/// integration test that cargo discovers by its location alone.
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, content) in [
        ("Cargo.toml", CARGO_TOML),
        ("build.rs", BUILD_RS),
        ("src/lib.rs", LIB_RS),
        ("src/helper.rs", HELPER_RS),
        ("tests/extra.rs", EXTRA_RS),
    ] {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    root
}

fn modify(path: &str, old: &str, new: &str) -> FileChange {
    FileChange {
        path: path.into(),
        old_hash: Some(content_hash(old.as_bytes())),
        new_content: new.as_bytes().to_vec(),
        change_type: ChangeType::Modify,
    }
}

fn create(path: &str, new: &str) -> FileChange {
    FileChange {
        path: path.into(),
        old_hash: None,
        new_content: new.as_bytes().to_vec(),
        change_type: ChangeType::Create,
    }
}

fn delete(path: &str, old: &str) -> FileChange {
    FileChange {
        path: path.into(),
        old_hash: Some(content_hash(old.as_bytes())),
        new_content: Vec::new(),
        change_type: ChangeType::Delete,
    }
}

fn task() -> Task {
    Task {
        id: TaskId::new(),
        description: "validation corpus".into(),
        kind: "test".into(),
        state: TaskState::Running,
        priority: 0,
        dependencies: vec![],
        owner: None,
        context_refs: vec![],
        budget: TaskBudget::default(),
        created_at: Utc::now(),
        deadline: None,
        agent_profile: None,
        model: None,
        model_profile: None,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: None,
        parent: None,
        resumes: None,
    }
}

fn config() -> ValidationConfig {
    ValidationConfig {
        run_ast: true,
        run_typecheck: true,
        // WHY off: clippy is optional on a developer machine, and the corpus
        // pins compile and test verdicts.
        run_lint: false,
        run_source_policy: true,
        run_tests: true,
        // WHY off: the scope check reads the task's targets, not cargo.
        run_semantic: false,
        timeout: Duration::from_secs(120),
        cold_timeout: Duration::from_secs(900),
    }
}

struct Scenario {
    name: &'static str,
    changes: Vec<FileChange>,
    type_check: ValidationStatus,
    tests: ValidationStatus,
}

fn scenarios() -> Vec<Scenario> {
    let lib_expecting_two = LIB_RS.replace("super::value(), 1", "super::value(), 2");
    let lib_with_support = LIB_RS
        .replace("mod helper;", "mod support;")
        .replace("helper::one()", "support::one()");
    let lib_built_two = LIB_RS.replace("super::built(), \"1\"", "super::built(), \"2\"");
    vec![
        Scenario {
            name: "a valid change",
            changes: vec![modify(
                "src/helper.rs",
                HELPER_RS,
                "pub fn one() -> u8 {\n    2 - 1\n}\n",
            )],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Passed,
        },
        Scenario {
            name: "a compile error",
            changes: vec![modify(
                "src/helper.rs",
                HELPER_RS,
                "pub fn one() -> u8 {\n    \"one\"\n}\n",
            )],
            type_check: ValidationStatus::Failed,
            tests: ValidationStatus::Failed,
        },
        Scenario {
            name: "a failing unit test",
            changes: vec![modify(
                "src/helper.rs",
                HELPER_RS,
                "pub fn one() -> u8 {\n    2\n}\n",
            )],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Failed,
        },
        // A test file left behind would fail: the change deletes it.
        Scenario {
            name: "a deleted test file",
            changes: vec![
                modify(
                    "src/helper.rs",
                    HELPER_RS,
                    "pub fn one() -> u8 {\n    2\n}\n",
                ),
                modify("src/lib.rs", LIB_RS, &lib_expecting_two),
                delete("tests/extra.rs", EXTRA_RS),
            ],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Passed,
        },
        Scenario {
            name: "a renamed module",
            changes: vec![
                delete("src/helper.rs", HELPER_RS),
                create("src/support.rs", HELPER_RS),
                modify("src/lib.rs", LIB_RS, &lib_with_support),
            ],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Passed,
        },
        // A module file left behind would make this compile.
        Scenario {
            name: "a module deleted while still declared",
            changes: vec![
                delete("src/helper.rs", HELPER_RS),
                create("src/support.rs", HELPER_RS),
            ],
            type_check: ValidationStatus::Failed,
            tests: ValidationStatus::Failed,
        },
        // A build script that did not run again would leave the old value.
        Scenario {
            name: "a build script change",
            changes: vec![
                modify(
                    "build.rs",
                    BUILD_RS,
                    &BUILD_RS.replace("CORPUS_VALUE=1", "CORPUS_VALUE=2"),
                ),
                modify("src/lib.rs", LIB_RS, &lib_built_two),
            ],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Passed,
        },
    ]
}

fn status_of(
    report: &koteli_infrastructure::validation::ValidationReport,
    name: &str,
) -> ValidationStatus {
    report
        .results
        .iter()
        .find(|result| result.check_name == name)
        .unwrap_or_else(|| panic!("no {name} check in {report:?}"))
        .status
}

#[tokio::test]
async fn every_scenario_keeps_its_verdict_and_reports_its_timing() {
    let root = fixture();
    let pipeline = CommandValidationPipeline::new(root.path().to_path_buf(), config());
    run_corpus(&root, &pipeline).await;
}

/// The same scenarios, in order, through one warm slot: every build after
/// the first reuses the last one's checkout and outputs, which is where a
/// stale file or output would change a verdict.
#[tokio::test]
async fn every_scenario_keeps_its_verdict_in_one_warm_slot() {
    let root = fixture();
    let slot = tempfile::tempdir().unwrap();
    let pipeline = CommandValidationPipeline::new(root.path().to_path_buf(), config())
        .with_warm_slot(slot.path());
    run_corpus(&root, &pipeline).await;
}

async fn run_corpus(root: &tempfile::TempDir, pipeline: &CommandValidationPipeline) {
    let started = Instant::now();
    for scenario in scenarios() {
        let workspace = WorkspaceView::try_new(scenario.changes).unwrap();
        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();
        for result in &report.results {
            let timing = result.run.as_ref().map_or_else(
                || "-".to_owned(),
                |run| {
                    format!(
                        "{} ms{}",
                        run.duration_ms,
                        if run.timed_out { " (timed out)" } else { "" }
                    )
                },
            );
            println!(
                "{:<38} {:<12} {:<8} {timing}",
                scenario.name,
                result.check_name,
                format!("{:?}", result.status)
            );
        }
        assert!(
            report.results.iter().all(|result| !result.timed_out()),
            "{}: a check ran out of time: {report:?}",
            scenario.name
        );
        assert_eq!(
            status_of(&report, "TypeCheck"),
            scenario.type_check,
            "{}: {report:?}",
            scenario.name
        );
        assert_eq!(
            status_of(&report, "Tests"),
            scenario.tests,
            "{}: {report:?}",
            scenario.name
        );
        assert_unchanged(root.path());
    }
    println!("corpus total: {} ms", started.elapsed().as_millis());
}

const APP_TOML: &str = "[package]\nname = \"corpus-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
     [dependencies]\ncorpus-used = { path = \"crates/used\" }\n\n\
     [workspace]\nmembers = [\"crates/*\"]\n";
const APP_MAIN_RS: &str = "fn main() {\n    println!(\"{}\", corpus_used::two());\n}\n";
const USED_TOML: &str =
    "[package]\nname = \"corpus-used\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
const USED_RS: &str = "pub fn two() -> u8 {\n    2\n}\n\n#[cfg(test)]\nmod tests {\n    \
     #[test]\n    fn two_is_two() {\n        assert_eq!(super::two(), 2);\n    }\n}\n";
const MEMBER_TOML: &str =
    "[package]\nname = \"corpus-member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
const MEMBER_RS: &str = "pub fn three() -> u8 {\n    3\n}\n";

/// A workspace whose root is itself a package (I-085 E2): `crates/used` is
/// the root's dependency, `crates/member` nobody's. Cargo run at such a
/// root selects only the root package unless told `--workspace`.
fn member_workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, content) in [
        ("Cargo.toml", APP_TOML),
        ("src/main.rs", APP_MAIN_RS),
        ("crates/used/Cargo.toml", USED_TOML),
        ("crates/used/src/lib.rs", USED_RS),
        ("crates/member/Cargo.toml", MEMBER_TOML),
        ("crates/member/src/lib.rs", MEMBER_RS),
    ] {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    root
}

fn member_scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "a valid change to a member",
            changes: vec![modify(
                "crates/member/src/lib.rs",
                MEMBER_RS,
                "pub fn three() -> u8 {\n    1 + 2\n}\n",
            )],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Passed,
        },
        // WHY: the root does not depend on `member`, so a check of the
        // root package alone never compiles it.
        Scenario {
            name: "a member no package uses stops compiling",
            changes: vec![modify(
                "crates/member/src/lib.rs",
                MEMBER_RS,
                "pub fn three() -> u8 {\n    \"three\"\n}\n",
            )],
            type_check: ValidationStatus::Failed,
            tests: ValidationStatus::Failed,
        },
        // WHY: the root builds `used` as a dependency, but runs only its
        // own tests, so a member's broken test never ran.
        Scenario {
            name: "a member's unit test fails",
            changes: vec![modify(
                "crates/used/src/lib.rs",
                USED_RS,
                &USED_RS.replace("    2\n}", "    3\n}"),
            )],
            type_check: ValidationStatus::Passed,
            tests: ValidationStatus::Failed,
        },
    ]
}

/// Every member of a workspace whose root is a package is compiled and
/// tested, not only the root (I-085 S1).
#[tokio::test]
async fn every_member_of_a_root_package_workspace_is_checked() {
    let root = member_workspace();
    let pipeline = CommandValidationPipeline::new(root.path().to_path_buf(), config());
    for scenario in member_scenarios() {
        let workspace = WorkspaceView::try_new(scenario.changes).unwrap();
        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();
        assert!(
            report.results.iter().all(|result| !result.timed_out()),
            "{}: a check ran out of time: {report:?}",
            scenario.name
        );
        assert_eq!(
            (status_of(&report, "TypeCheck"), status_of(&report, "Tests")),
            (scenario.type_check, scenario.tests),
            "{}: {report:?}",
            scenario.name
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.path().join("crates/member/src/lib.rs")).unwrap(),
        MEMBER_RS
    );
    assert!(!root.path().join("target").exists());
}

/// Validation never writes to the project it validates.
fn assert_unchanged(root: &Path) {
    for (path, content) in [
        ("build.rs", BUILD_RS),
        ("src/lib.rs", LIB_RS),
        ("src/helper.rs", HELPER_RS),
        ("tests/extra.rs", EXTRA_RS),
    ] {
        assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), content);
    }
    assert!(!root.join("src/support.rs").exists());
    assert!(!root.join("target").exists());
}
