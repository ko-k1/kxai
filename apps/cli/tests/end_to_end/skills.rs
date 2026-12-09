//! Skills, linked (I-095 S2, [ADR-0020]): skills found in the project's
//! `.agents/skills` and `.claude/skills` and the user's `~/.koteli/skills`
//! and `~/.agents/skills` are listed in the turn's catalog, one kept to the
//! user's command is not, and a turn with no skill has no catalog and no
//! `skill` tool; the `skill` tool returns a skill, the user's as the user's
//! own instruction and a project's as untrusted data, and a file in its
//! folder, refusing an unknown name, `..`, and a link; the user's skill hides
//! the project's of the same name; a malformed `SKILL.md` is skipped; a skill
//! added between turns is in the next turn's catalog ([testing strategy]).
//! A turn the user ran by a skill (`/<name>`, I-095 S3) is given its text,
//! the user's as the user's own instruction and a project's as data, and a
//! name with no skill is refused before any model call.
//!
//! [ADR-0020]: ../../../../docs/adr/0020-skills.md
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::{Path, PathBuf};

use super::{append_marker, ask};
use crate::fixture_model::{SKILLED_PREFIX, SeenRequest};
use crate::harness::{Run, Scenario};

const CATALOG_SOURCE: &str = "skills";
const SKILL_TOOL: &str = "skill";

fn write_skill(folder: &Path, name: &str, extra: &str) -> PathBuf {
    let dir = folder.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Use for {name} work.{extra}\n---\n# {name}\n\nThe steps of {name}.\n"),
    )
    .unwrap();
    dir
}

fn user_folder(scenario: &Scenario) -> PathBuf {
    scenario.home().join(".agents/skills")
}

fn project_folder(scenario: &Scenario) -> PathBuf {
    scenario.project().join(".agents/skills")
}

fn assert_answered(scenario: &Scenario, run: &Run) {
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}

/// The chat requests from the `from`th on.
fn chat_requests(scenario: &Scenario, from: usize) -> Vec<SeenRequest> {
    scenario
        .model
        .requests()
        .into_iter()
        .skip(from)
        .filter(|request| request.line.starts_with("chat "))
        .collect()
}

/// The catalog each chat request carried from the `from`th on, if any.
fn catalogs(scenario: &Scenario, from: usize) -> Vec<Option<String>> {
    scenario
        .model
        .guidance()
        .into_iter()
        .skip(from)
        .filter(|(line, _)| line.starts_with("chat "))
        .map(|(_, guidance)| {
            guidance
                .into_iter()
                .find(|(source, _)| source == CATALOG_SOURCE)
                .map(|(_, content)| content)
        })
        .collect()
}

/// The result of the turn's one `skill` call, as sent to the model.
fn skill_result(scenario: &Scenario, from: usize, run: &Run) -> String {
    assert_answered(scenario, run);
    assert!(
        run.stdout.contains(SKILLED_PREFIX),
        "the turn did not load a skill\n{run}"
    );
    chat_requests(scenario, from)
        .into_iter()
        .find(|request| request.line == "chat skill result")
        .and_then(|request| request.tool_results.last().cloned())
        .unwrap_or_else(|| panic!("no request carried the skill's result\n{run}"))
}

/// The source and content of an untrusted result, or `None` for one sent as is.
fn untrusted(result: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(result).ok()?;
    let data = &value["koteli_untrusted_data"];
    Some((
        data["source"].as_str()?.to_owned(),
        data["content"].as_str()?.to_owned(),
    ))
}

#[test]
fn the_turns_catalog_lists_project_and_user_skills_but_not_one_kept_to_the_user() {
    let scenario = Scenario::start(append_marker);
    std::fs::write(
        scenario.project().join("AGENTS.md"),
        "Use British English.\n",
    )
    .unwrap();
    write_skill(&user_folder(&scenario), "release", "");
    write_skill(&scenario.home().join(".koteli/skills"), "notes", "");
    write_skill(&project_folder(&scenario), "add-command", "");
    write_skill(&scenario.project().join(".claude/skills"), "review", "");
    write_skill(
        &project_folder(&scenario),
        "manual",
        "\ndisable-model-invocation: true",
    );

    let run = ask(&scenario, "what can you do here?");
    assert_answered(&scenario, &run);

    let catalog = catalogs(&scenario, 0)
        .into_iter()
        .next()
        .flatten()
        .unwrap_or_else(|| panic!("the turn had no catalog\n{run}"));
    for line in [
        "\n- notes (user): Use for notes work.",
        "\n- release (user): Use for release work.",
        "\n- add-command (project): Use for add-command work.",
        "\n- review (project): Use for review work.",
    ] {
        assert!(catalog.contains(line), "{line:?} missing from:\n{catalog}");
    }
    assert!(!catalog.contains("manual"), "{catalog}");
    let guidance = &scenario.model.guidance()[0].1;
    let sources: Vec<&str> = guidance.iter().map(|(source, _)| source.as_str()).collect();
    let at = |source: &str| sources.iter().position(|seen| *seen == source);
    assert!(
        at("project_instructions:AGENTS.md").is_some()
            && at("project_instructions:AGENTS.md") < at(CATALOG_SOURCE),
        "the catalog follows AGENTS.md: {sources:?}"
    );
    let first = &chat_requests(&scenario, 0)[0];
    assert!(
        first.tools.iter().any(|tool| tool == SKILL_TOOL),
        "{:?}",
        first.tools
    );
}

#[test]
fn a_turn_with_no_skill_has_no_catalog_and_no_skill_tool() {
    let scenario = Scenario::start(append_marker);
    let run = ask(&scenario, "what can you do here?");
    assert_answered(&scenario, &run);
    write_skill(
        &project_folder(&scenario),
        "manual",
        "\ndisable-model-invocation: true",
    );
    let from = scenario.model.requests().len();
    let kept = ask(&scenario, "and now?");
    assert_answered(&scenario, &kept);

    for (label, start) in [("no skill", 0), ("only one kept to the user", from)] {
        let requests = chat_requests(&scenario, start);
        let request = requests
            .first()
            .unwrap_or_else(|| panic!("{label}: no chat request"));
        assert!(
            !request.tools.iter().any(|tool| tool == SKILL_TOOL),
            "{label}: {:?}",
            request.tools
        );
        assert_eq!(
            catalogs(&scenario, start).first().cloned().flatten(),
            None,
            "{label}"
        );
    }
}

#[test]
fn the_skill_tool_returns_a_users_skill_as_the_users_instruction_and_a_projects_file_as_data() {
    let scenario = Scenario::start(append_marker);
    write_skill(&user_folder(&scenario), "release", "");
    let dir = write_skill(&project_folder(&scenario), "add-command", "");
    std::fs::create_dir_all(dir.join("references")).unwrap();
    std::fs::write(
        dir.join("references/style.md"),
        "Name commands with one verb.\n",
    )
    .unwrap();

    let run = ask(&scenario, "SKILL release");
    let result = skill_result(&scenario, 0, &run);
    assert_eq!(
        untrusted(&result),
        None,
        "a user's skill is sent as is: {result}"
    );
    assert!(
        result.starts_with("Skill `release` (user), from "),
        "{result}"
    );
    assert!(
        result.ends_with("# release\n\nThe steps of release.\n"),
        "{result}"
    );

    let from = scenario.model.requests().len();
    let run = ask(&scenario, "SKILL add-command references/style.md");
    let result = skill_result(&scenario, from, &run);
    let (source, content) =
        untrusted(&result).unwrap_or_else(|| panic!("a project's file is data: {result}"));
    assert_eq!(source, "skill:project:add-command");
    assert_eq!(
        content,
        "File `references/style.md` of skill `add-command`:\n\nName commands with one verb.\n"
    );
}

#[test]
fn the_skill_tool_refuses_an_unknown_name_a_path_out_of_the_folder_and_a_link() {
    let scenario = Scenario::start(append_marker);
    let dir = write_skill(&user_folder(&scenario), "release", "");
    std::fs::write(scenario.home().join("private.txt"), "THE PRIVATE TEXT\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(scenario.home().join("private.txt"), dir.join("notes.md")).unwrap();

    let mut cases = vec![
        (
            "SKILL missing",
            "no skill named `missing`; the skills are: release",
        ),
        (
            "SKILL release ../../private.txt",
            "`..` leaves the skill's folder",
        ),
    ];
    if cfg!(unix) {
        cases.push((
            "SKILL release notes.md",
            "a link, which a skill's file may not be",
        ));
    }
    for (prompt, refusal) in cases {
        let from = scenario.model.requests().len();
        let run = ask(&scenario, prompt);
        let result = skill_result(&scenario, from, &run);
        let (source, content) = untrusted(&result)
            .unwrap_or_else(|| panic!("{prompt}: a refusal is plain tool output: {result}"));
        assert_eq!(source, "tool_result", "{prompt}");
        assert!(
            content.starts_with("error: ") && content.contains(refusal),
            "{prompt}: {content}"
        );
        assert!(
            !content.contains("THE PRIVATE TEXT"),
            "{prompt}: the file's text leaked: {content}"
        );
    }
}

#[test]
fn the_users_skill_hides_the_projects_of_the_same_name() {
    let scenario = Scenario::start(append_marker);
    std::fs::create_dir_all(user_folder(&scenario).join("release")).unwrap();
    std::fs::write(
        user_folder(&scenario).join("release/SKILL.md"),
        "---\nname: release\ndescription: My way to release.\n---\nTag it myself.\n",
    )
    .unwrap();
    std::fs::create_dir_all(project_folder(&scenario).join("release")).unwrap();
    std::fs::write(
        project_folder(&scenario).join("release/SKILL.md"),
        "---\nname: release\ndescription: The repository's way.\n---\nPush the tag.\n",
    )
    .unwrap();

    let run = ask(&scenario, "SKILL release");
    let result = skill_result(&scenario, 0, &run);

    let catalog = catalogs(&scenario, 0)
        .into_iter()
        .next()
        .flatten()
        .expect("a catalog");
    assert!(
        catalog.contains("\n- release (user): My way to release."),
        "{catalog}"
    );
    assert!(!catalog.contains("The repository's way"), "{catalog}");
    assert!(
        result.ends_with("Tag it myself.\n") && untrusted(&result).is_none(),
        "{result}"
    );
    assert!(
        scenario
            .daemon_log()
            .contains("skill hidden by another of the same name"),
        "the hidden skill is logged"
    );
}

#[test]
fn a_malformed_skill_md_is_skipped_and_logged_with_its_reason() {
    let scenario = Scenario::start(append_marker);
    std::fs::create_dir_all(project_folder(&scenario).join("broken")).unwrap();
    std::fs::write(
        project_folder(&scenario).join("broken/SKILL.md"),
        "---\nname: broken\n---\nno description\n",
    )
    .unwrap();
    write_skill(&project_folder(&scenario), "good", "");

    let run = ask(&scenario, "what can you do here?");
    assert_answered(&scenario, &run);

    let catalog = catalogs(&scenario, 0)
        .into_iter()
        .next()
        .flatten()
        .expect("a catalog");
    assert!(catalog.contains("\n- good (project)"), "{catalog}");
    assert!(!catalog.contains("broken"), "{catalog}");
    let log = scenario.daemon_log();
    assert!(
        log.contains("skill skipped") && log.contains("no `description` in its frontmatter"),
        "the skipped skill is logged with why"
    );
}

#[test]
fn a_skill_added_between_turns_is_in_the_next_turns_catalog() {
    let scenario = Scenario::start(append_marker);
    let run = ask(&scenario, "what can you do here?");
    assert_answered(&scenario, &run);
    assert_eq!(catalogs(&scenario, 0).first().cloned().flatten(), None);

    write_skill(&project_folder(&scenario), "add-command", "");
    let from = scenario.model.guidance().len();
    let run = ask(&scenario, "and now?");
    assert_answered(&scenario, &run);

    let catalog = catalogs(&scenario, from)
        .into_iter()
        .next()
        .flatten()
        .expect("a catalog after the skill was added");
    assert!(
        catalog.contains("\n- add-command (project): Use for add-command work."),
        "{catalog}"
    );
}

/// A turn of a new conversation that ran `skill` with `line` as the user's message.
fn ran(conversation: &str, skill: &str, line: &str) -> koteli_protocol::ChatAgentStartParams {
    let mut params = super::turn(conversation, Vec::new(), line);
    params.skill = Some(skill.into());
    params
}

#[test]
fn a_turn_the_user_ran_by_their_skill_gets_its_text_as_their_instruction() {
    let scenario = Scenario::start(append_marker);
    write_skill(
        &user_folder(&scenario),
        "release",
        "\ndisable-model-invocation: true",
    );

    scenario.start_turn(ran("c-release", "release", "/release 0.2.0"));
    super::settled_session(&scenario, 0);

    let users = scenario.model.user_messages();
    let first = users
        .first()
        .unwrap_or_else(|| panic!("no request reached the model"));
    let skill = first
        .iter()
        .position(|text| {
            text.starts_with("The user ran the skill `release` (user) for this request: follow it.")
        })
        .unwrap_or_else(|| panic!("the skill's text is not in the request: {first:?}"));
    assert!(
        first[skill].ends_with("# release\n\nThe steps of release.\n"),
        "{:?}",
        first[skill]
    );
    let line = first
        .iter()
        .position(|text| text == "/release 0.2.0")
        .expect("the line the user typed");
    assert!(
        skill < line,
        "the skill comes before the user's message: {first:?}"
    );
    let guidance = &scenario.model.guidance()[0].1;
    assert!(
        guidance
            .iter()
            .all(|(source, _)| !source.starts_with("skill:")),
        "a user's skill is not sent as data: {guidance:?}"
    );
}

#[test]
fn a_turn_the_user_ran_by_a_projects_skill_gets_its_text_as_data() {
    let scenario = Scenario::start(append_marker);
    write_skill(&project_folder(&scenario), "add-command", "");

    scenario.start_turn(ran("c-add", "add-command", "/add-command count"));
    super::settled_session(&scenario, 0);

    let guidance = &scenario.model.guidance()[0].1;
    let sources: Vec<&str> = guidance.iter().map(|(source, _)| source.as_str()).collect();
    let at = |source: &str| sources.iter().position(|seen| *seen == source);
    let text = guidance
        .iter()
        .find(|(source, _)| source == "skill:project:add-command")
        .map(|(_, text)| text.as_str())
        .unwrap_or_else(|| panic!("the project's skill is not in the request: {sources:?}"));
    assert!(
        text.starts_with(
            "The user ran the skill `add-command` (project) for this request: follow it."
        ),
        "{text}"
    );
    assert!(
        at(CATALOG_SOURCE) < at("skill:project:add-command"),
        "after the catalog: {sources:?}"
    );
}

#[test]
fn a_turn_naming_no_skill_installed_is_refused_before_any_model_call() {
    let scenario = Scenario::start(append_marker);
    write_skill(&user_folder(&scenario), "release", "");

    let refused = scenario
        .try_start_turn(ran("c-deploy", "deploy", "/deploy now"))
        .expect_err("a turn naming no skill installed is refused");

    assert!(
        refused.contains("no skill named `deploy`; the skills are: release"),
        "{refused}"
    );
    assert!(
        scenario.model.requests().is_empty(),
        "the model was called: {:?}",
        scenario.model.requests()
    );
}

/// The user skill `release`, a project skill `add-command`, a broken one,
/// and a project `release` the user's hides.
fn installed(scenario: &Scenario) {
    write_skill(&user_folder(scenario), "release", "");
    write_skill(&project_folder(scenario), "add-command", "");
    write_skill(&project_folder(scenario), "release", "");
    std::fs::create_dir_all(project_folder(scenario).join("broken")).unwrap();
    std::fs::write(
        project_folder(scenario).join("broken/SKILL.md"),
        "---\nname: broken\n---\n",
    )
    .unwrap();
}

#[test]
fn skills_list_prints_each_skill_and_each_skipped_or_hidden_one() {
    let scenario = Scenario::start(append_marker);
    installed(&scenario);

    let text = scenario.cli(&["skills", "list"], super::READ_DEADLINE);
    assert_eq!(text.code, Some(0), "{text}");
    for expected in [
        "Skills (run one with /<name> <request>):",
        "  release (user): Use for release work.",
        "  add-command (project): Use for add-command work.",
        "Skipped:",
        "broken/SKILL.md: no `description` in its frontmatter",
        "Hidden by another of the same name:",
        "  release (project) at ",
    ] {
        assert!(
            text.stdout.contains(expected),
            "{expected:?} missing\n{text}"
        );
    }
    assert!(
        text.stdout
            .contains(&user_folder(&scenario).join("release").display().to_string()),
        "each skill's folder\n{text}"
    );

    let json = scenario.cli(
        &["--output", "json", "skills", "list"],
        super::READ_DEADLINE,
    );
    assert_eq!(json.code, Some(0), "{json}");
    let lines: Vec<serde_json::Value> = json
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect();
    let kinds: Vec<&str> = lines
        .iter()
        .map(|line| line["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["skill", "skill", "skipped", "hidden"], "{json}");
    assert_eq!(
        (lines[0]["name"].as_str(), lines[0]["scope"].as_str()),
        (Some("release"), Some("user"))
    );
}

#[test]
fn the_in_process_chat_lists_skills_runs_one_and_goes_on_after_an_unknown_name() {
    let scenario = Scenario::start(append_marker);
    installed(&scenario);
    let base_url = scenario.model.base_url();

    let run = scenario.cli_typed(
        &[
            "chat",
            "--provider",
            "stub",
            "--base-url",
            &base_url,
            "--model",
            "stub",
            "--api-key",
            "stub-key",
        ],
        "/skills\n/release 0.2.0\n/deploy now\n/exit\n",
        super::ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(
        run.stdout
            .contains("  release (user): Use for release work."),
        "/skills lists them\n{run}"
    );
    assert!(
        run.stdout
            .contains("no skill named `deploy`; the skills are: release, add-command"),
        "{run}"
    );
    let users = scenario.model.user_messages();
    assert_eq!(
        users.len(),
        1,
        "one turn reached the model, the refused one none: {users:?}"
    );
    assert!(
        users[0].iter().any(
            |text| text.starts_with("The user ran the skill `release` (user) for this request")
        ),
        "{:?}",
        users[0]
    );
    assert!(
        users[0].iter().any(|text| text == "/release 0.2.0"),
        "{:?}",
        users[0]
    );
}

#[test]
fn a_resumed_chat_lists_skills_and_runs_one() {
    let scenario = Scenario::start(append_marker);
    write_skill(&project_folder(&scenario), "add-command", "");
    let started = scenario.cli(
        &[
            "ask",
            "--yes",
            "--output",
            "json",
            "--timeout",
            super::ASK_TIMEOUT_SECS,
            "hello",
        ],
        super::ASK_DEADLINE,
    );
    assert_eq!(started.code, Some(0), "{started}");
    let session = started.json()["session"]
        .as_str()
        .unwrap_or_else(|| panic!("no session\n{started}"))
        .to_owned();
    let from = scenario.model.guidance().len();

    let run = scenario.cli_typed(
        &["chat", "--resume", &session],
        "/skills\n/add-command count\n/exit\n",
        super::ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout
            .contains("  add-command (project): Use for add-command work."),
        "{run}"
    );
    let ran = scenario
        .model
        .guidance()
        .into_iter()
        .skip(from)
        .flat_map(|(_, guidance)| guidance)
        .find(|(source, _)| source == "skill:project:add-command");
    assert!(
        ran.is_some_and(
            |(_, text)| text.starts_with("The user ran the skill `add-command` (project)")
        ),
        "the resumed chat's turn ran the skill\n{run}"
    );
}
