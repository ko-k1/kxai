//! The `run_coding_task` contract: its definition and argument validation.
//!
//! WHY: the definition sits with the other chat-tool definitions so a client
//! that only estimates its context (the TUI) counts the same tool the daemon
//! offers. Running the tool needs the daemon's task runtime, so execution
//! lives in `daemon::chat::coding_task`.

use std::path::{Component, Path};

use koteli_core::repository::validate_workspace_path;
use koteli_core::tool::ToolDef;
use koteli_shared::task::{ToolPermissions, target_includes_path};
use serde_json::Value;

/// Name the model calls the delegation tool by.
pub const CODING_TASK_TOOL: &str = "run_coding_task";

/// Most targets one delegation may name.
///
/// WHY: several targets split into one worker per target, each a full model
/// run followed by its own validation; the cap bounds what one call spends.
pub const MAX_CODING_TASK_TARGETS: usize = 8;

/// Mirrors the description limit `build_task` enforces, so the model hears
/// about an oversized description in this tool's words.
const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
const MAX_KIND_BYTES: usize = 64;
const DEFAULT_KIND: &str = "implement";
/// Most acceptance criteria, or constraints, one delegation may list.
pub const MAX_BRIEF_ITEMS: usize = 8;
/// Longest one acceptance criterion or constraint may be.
pub const MAX_BRIEF_ITEM_BYTES: usize = 512;

/// Whether a turn granted `permissions` may delegate coding tasks.
///
/// WHY: a delegated change is validated by building and testing the project,
/// which runs code the task's agent wrote. That is execution, so it takes the
/// grant the shell takes, on top of `write`; a turn that may not shell out
/// must not reach the same effect through the task pipeline.
pub fn delegation_granted(permissions: ToolPermissions) -> bool {
    permissions.write && permissions.bash
}

/// Definition of `run_coding_task`, identical wherever it is offered.
pub fn definition() -> ToolDef {
    ToolDef {
        name: CODING_TASK_TOOL.into(),
        description: "Hand a self-contained code change to a separate coding agent that runs \
            as a koteli task. It sees only your description and its target files, may create \
            or modify only those targets, and its change is validated — the project is built \
            and its tests run — then committed on its own once validation passes, \
            independently of this turn. The call waits for the task to finish and returns its \
            outcome and the agent's report. Make a small change, or one whose files depend on \
            each other, yourself with the file tools: hand off only a change whose parts can be \
            made independently of each other, and describe it completely. A call whose targets \
            are one file, or files that use each other, is refused. Do not target files you \
            already changed in this turn. \
            Several calls in one response run at the same time; tasks whose targets overlap \
            wait for each other. It is for changes: to only build, lint, or test the project, \
            call run_checks."
            .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "description": {
                    "type": "string",
                    "description": "Complete instructions for the coding agent: what to change, where, and why. It sees nothing of this conversation."
                },
                "targets": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": MAX_CODING_TASK_TARGETS,
                    "description": "Files the agent may create or modify, relative to the workspace root. End a path with '/' to grant a whole directory. Several targets run as one sub-task per target."
                },
                "kind": {
                    "type": "string",
                    "description": "Short label for the task, such as implement, fix, refactor, or test. Defaults to implement."
                },
                "acceptance_criteria": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": MAX_BRIEF_ITEMS,
                    "description": "Checkable statements that must hold when the change is done, such as 'parse returns Err on empty input'. The system checks these forms itself: 'test: parser::rejects_empty' (that Rust test exists and passes), 'file: src/parser.rs' and 'no file: src/old.rs' (that path exists, or not, after the change), 'pub: src/parser.rs::parse' (that file declares that public item); a reviewer or the reader checks the rest. Required when a target touches security, secrets, migrations, or schemas."
                },
                "constraints": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": MAX_BRIEF_ITEMS,
                    "description": "Limits the change must respect, such as 'keep the public API unchanged'."
                }
            },
            "required": ["description", "targets"]
        }),
        is_destructive: true,
    }
}

/// Validated arguments of one `run_coding_task` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodingTaskArgs {
    pub description: String,
    /// Targets relative to the turn root: `/`-separated, without `./`, a
    /// trailing `/` for a directory scope, `.` for the whole root. None is
    /// covered by another.
    pub targets: Vec<String>,
    pub kind: String,
    /// Trimmed, non-empty; empty when the model gave none.
    pub acceptance_criteria: Vec<String>,
    /// Trimmed, non-empty; empty when the model gave none.
    pub constraints: Vec<String>,
}

impl CodingTaskArgs {
    /// Validate model-supplied arguments.
    ///
    /// WHY: the arguments come from a model, and a target is about to become
    /// a write grant. Anything that could name a path outside the turn root
    /// is refused here, before it is joined to a directory.
    pub fn parse(args: &Value) -> Result<Self, String> {
        let description = args
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|description| !description.is_empty())
            .ok_or("`description` must be a non-empty string")?;
        if description.len() > MAX_DESCRIPTION_BYTES {
            return Err(format!(
                "`description` exceeds {MAX_DESCRIPTION_BYTES} bytes"
            ));
        }

        let raw_targets = args
            .get("targets")
            .and_then(Value::as_array)
            .ok_or("`targets` must be an array of paths")?;
        if raw_targets.is_empty() {
            return Err("`targets` must name at least one file or directory".into());
        }
        if raw_targets.len() > MAX_CODING_TASK_TARGETS {
            return Err(format!(
                "`targets` names {} paths; one call takes at most {MAX_CODING_TASK_TARGETS}",
                raw_targets.len()
            ));
        }
        let targets = raw_targets
            .iter()
            .map(|raw| {
                raw.as_str()
                    .ok_or_else(|| "every target must be a string".to_owned())
                    .and_then(normalize_target)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let kind = match args.get("kind") {
            None | Some(Value::Null) => DEFAULT_KIND.to_owned(),
            Some(Value::String(kind))
                if !kind.trim().is_empty() && kind.trim().len() <= MAX_KIND_BYTES =>
            {
                kind.trim().to_lowercase()
            }
            Some(_) => {
                return Err(format!(
                    "`kind` must be a non-empty string of at most {MAX_KIND_BYTES} bytes"
                ));
            }
        };

        Ok(Self {
            description: description.to_owned(),
            targets: without_covered(targets),
            kind,
            acceptance_criteria: brief_items(args, "acceptance_criteria")?,
            constraints: brief_items(args, "constraints")?,
        })
    }
}

/// Parse an optional list of short statements named `field`.
fn brief_items(args: &Value, field: &str) -> Result<Vec<String>, String> {
    let items = match args.get(field) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(format!("`{field}` must be an array of strings")),
    };
    if items.len() > MAX_BRIEF_ITEMS {
        return Err(format!(
            "`{field}` lists {} items; one call takes at most {MAX_BRIEF_ITEMS}",
            items.len()
        ));
    }
    items
        .iter()
        .map(|item| match item.as_str().map(str::trim) {
            Some(text) if !text.is_empty() && text.len() <= MAX_BRIEF_ITEM_BYTES => {
                Ok(text.to_owned())
            }
            _ => Err(format!(
                "every entry of `{field}` must be a non-empty string of at most \
                 {MAX_BRIEF_ITEM_BYTES} bytes"
            )),
        })
        .collect()
}

/// Normalize one target, refusing anything that could leave the turn root.
pub(crate) fn normalize_target(raw: &str) -> Result<String, String> {
    let unified = raw.trim().replace('\\', "/");
    if unified.is_empty() {
        return Err("targets must be non-empty paths".into());
    }
    let path = Path::new(&unified);
    if path.is_absolute() || unified.starts_with('/') {
        return Err(format!(
            "target {raw:?} must be relative to the workspace root"
        ));
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(
                part.to_str()
                    .ok_or_else(|| format!("target {raw:?} is not valid Unicode"))?,
            ),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "target {raw:?} must stay inside the workspace root"
                ));
            }
        }
    }
    if parts.is_empty() {
        return Ok(".".into());
    }
    // WHY (I-083 F27): agent tools may never write git metadata at any
    // depth, so a worker granted such a target could only fail.
    if parts.iter().any(|part| part.eq_ignore_ascii_case(".git")) {
        return Err(format!(
            "target {raw:?} is inside git metadata (`.git`), which tasks may not change"
        ));
    }
    let joined = parts.join("/");
    // WHY: the same rules every repository write obeys — portable names and
    // no internal store — so a target the task could never write fails here,
    // identically on every platform.
    validate_workspace_path(Path::new(&joined))
        .map_err(|error| format!("target {raw:?} is not a valid workspace path: {error}"))?;
    Ok(if unified.ends_with('/') {
        format!("{joined}/")
    } else {
        joined
    })
}

/// `criteria` with each `test:` criterion turned into prose, which the
/// system does not check: for a delegation that only makes new code.
///
/// WHY (I-083 S6, the user's choice of 2026-12-02): live, the chat model
/// named tests for a crate that did not exist (`test: qol::tests::…`), the
/// worker wrote others, and every attempt failed Criteria over the names.
pub(crate) fn tests_as_prose(criteria: Vec<String>) -> Vec<String> {
    criteria
        .into_iter()
        .map(|criterion| match koteli_core::criteria::parse(&criterion) {
            Some(koteli_core::criteria::Checkable::Test(name)) => {
                format!("a test such as {name} covers this (named before the code existed, so not checked by name)")
            }
            _ => criterion,
        })
        .collect()
}

/// Drop duplicates and targets a directory target already grants.
///
/// WHY: each writable target becomes its own sub-task, so `src/` beside
/// `src/lib.rs` would run two agents over one file, and the second commit
/// would conflict with the first.
pub(crate) fn without_covered(targets: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(targets.len());
    for target in &targets {
        let covered = targets.iter().any(|other| {
            other != target
                && (other == "." || other.ends_with('/'))
                && target_includes_path(other, Path::new(target))
        });
        if !covered && !kept.contains(target) {
            kept.push(target.clone());
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn targets(args: Value) -> Result<Vec<String>, String> {
        CodingTaskArgs::parse(&args).map(|parsed| parsed.targets)
    }

    /// I-087 S1: the description agrees with the auto prompt that a small or
    /// coupled change is the turn's own; it told the model to hand a change
    /// off and to make small edits itself, with no line between the two.
    #[test]
    fn the_description_keeps_small_and_coupled_changes_with_the_turn() {
        let description = definition().description;
        assert!(
            description
                .contains("Make a small change, or one whose files depend on each other, yourself"),
            "{description}"
        );
        assert!(
            description.contains("hand off only a change whose parts can be made independently"),
            "{description}"
        );
        // I-087 S3: the model hears of the guard before it is refused.
        assert!(
            description.contains("targets are one file, or files that use each other, is refused"),
            "{description}"
        );
    }

    #[test]
    fn a_target_inside_git_metadata_is_refused() {
        // WHY (I-083 F27): no worker can write there, so a delegation naming
        // it only spends its budget on refused writes.
        for raw in [".git", "proj/.git", "sub\\.Git\\hooks/pre-commit"] {
            let error = targets(json!({ "description": "d", "targets": [raw] })).unwrap_err();
            assert!(error.contains("git metadata"), "{raw}: {error}");
        }
        assert_eq!(
            targets(json!({ "description": "d", "targets": [".gitignore", "proj/.github/"] }))
                .unwrap(),
            [".gitignore", "proj/.github/"]
        );
    }

    #[test]
    fn well_formed_arguments_are_normalized() {
        let parsed = CodingTaskArgs::parse(&json!({
            "description": "  add a parser  ",
            "targets": ["src\\parse.rs", "./tests/", "."],
            "kind": " FIX "
        }))
        .unwrap();

        assert_eq!(parsed.description, "add a parser");
        assert_eq!(parsed.kind, "fix");
        // `.` grants the whole root, so the narrower targets fold into it.
        assert_eq!(parsed.targets, ["."]);

        let cases = [
            (json!(["src/lib.rs"]), vec!["src/lib.rs"]),
            (json!(["src\\lib.rs", "./src/lib.rs"]), vec!["src/lib.rs"]),
            (
                json!(["src/", "src/lib.rs", "docs/a.md"]),
                vec!["src/", "docs/a.md"],
            ),
            (json!(["src/nested/", "src/"]), vec!["src/"]),
            (json!(["./"]), vec!["."]),
            (
                json!(["src-other/x.rs", "src/"]),
                vec!["src-other/x.rs", "src/"],
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                targets(json!({ "description": "d", "targets": raw.clone() })).unwrap(),
                expected,
                "{raw}"
            );
        }
        let defaulted = CodingTaskArgs::parse(&json!({
            "description": "d",
            "targets": ["a.rs"],
            "kind": null
        }))
        .unwrap();
        assert_eq!(defaulted.kind, "implement");
        assert!(defaulted.acceptance_criteria.is_empty());
        assert!(defaulted.constraints.is_empty());
    }

    /// WHY: the delegating model learns the checkable form only from this
    /// description, so its example must be one the system recognizes.
    #[test]
    fn the_criteria_description_teaches_a_form_the_system_checks() {
        let schema = definition().input_schema;
        let text = schema["properties"]["acceptance_criteria"]["description"]
            .as_str()
            .unwrap();
        use koteli_core::criteria::{Checkable, parse};
        let examples = [
            (
                "test: parser::rejects_empty",
                Checkable::Test("parser::rejects_empty".into()),
            ),
            (
                "file: src/parser.rs",
                Checkable::File("src/parser.rs".into()),
            ),
            (
                "no file: src/old.rs",
                Checkable::NoFile("src/old.rs".into()),
            ),
            (
                "pub: src/parser.rs::parse",
                Checkable::Pub {
                    file: "src/parser.rs".into(),
                    item: "parse".into(),
                },
            ),
        ];
        for (example, form) in examples {
            assert!(text.contains(&format!("'{example}'")), "{example}: {text}");
            assert_eq!(parse(example), Some(form));
        }
    }

    #[test]
    fn acceptance_criteria_and_constraints_are_trimmed_lists() {
        let parsed = CodingTaskArgs::parse(&json!({
            "description": "d",
            "targets": ["a.rs"],
            "acceptance_criteria": ["  parse returns Err on empty input ", "tests pass"],
            "constraints": ["keep the public API"]
        }))
        .unwrap();

        assert_eq!(
            parsed.acceptance_criteria,
            ["parse returns Err on empty input", "tests pass"]
        );
        assert_eq!(parsed.constraints, ["keep the public API"]);
    }

    #[test]
    fn malformed_criteria_and_constraints_are_refused() {
        let too_many: Vec<_> = (0..=MAX_BRIEF_ITEMS).map(|i| format!("c{i}")).collect();
        let too_long = "c".repeat(MAX_BRIEF_ITEM_BYTES + 1);
        for field in ["acceptance_criteria", "constraints"] {
            let cases = [
                json!("tests pass"),
                json!([3]),
                json!(["  "]),
                json!(too_many),
                json!([too_long]),
            ];
            for value in cases {
                let args = json!({ "description": "d", "targets": ["a.rs"], field: value });
                let error = CodingTaskArgs::parse(&args).unwrap_err();
                assert!(error.contains(field), "{args}: {error}");
            }
        }
    }

    #[test]
    fn malformed_arguments_are_refused() {
        let cases = [
            json!({ "targets": ["a.rs"] }),
            json!({ "description": "   ", "targets": ["a.rs"] }),
            json!({ "description": "d".repeat(MAX_DESCRIPTION_BYTES + 1), "targets": ["a.rs"] }),
            json!({ "description": "d" }),
            json!({ "description": "d", "targets": "a.rs" }),
            json!({ "description": "d", "targets": [] }),
            json!({ "description": "d", "targets": [7] }),
            json!({ "description": "d", "targets": ["a.rs", "  "] }),
            json!({ "description": "d", "targets": ["../outside.rs"] }),
            json!({ "description": "d", "targets": ["src/../../outside.rs"] }),
            json!({ "description": "d", "targets": ["/etc/passwd"] }),
            json!({ "description": "d", "targets": ["\\\\server\\share\\x.rs"] }),
            json!({ "description": "d", "targets": [".koteli/store/blob"] }),
            json!({ "description": "d", "targets": [".KOTELI/Store/"] }),
            // Drive paths are absolute or prefixed on Windows and carry a
            // non-portable `:` everywhere else.
            json!({ "description": "d", "targets": ["C:\\Windows\\x.rs"] }),
            json!({ "description": "d", "targets": ["C:x.rs"] }),
            json!({ "description": "d", "targets": ["D:/data/y.rs"] }),
            json!({ "description": "d", "targets": ["src/name?.rs"] }),
            json!({ "description": "d", "targets": ["a.rs"], "kind": "" }),
            json!({ "description": "d", "targets": ["a.rs"], "kind": 3 }),
            json!({ "description": "d", "targets": ["a.rs"], "kind": "k".repeat(MAX_KIND_BYTES + 1) }),
        ];
        for args in cases {
            assert!(
                CodingTaskArgs::parse(&args).is_err(),
                "{args} must be refused"
            );
        }

        let too_many: Vec<_> = (0..=MAX_CODING_TASK_TARGETS)
            .map(|index| format!("src/file{index}.rs"))
            .collect();
        let error = targets(json!({ "description": "d", "targets": too_many })).unwrap_err();
        assert!(error.contains("at most"), "{error}");
    }

    #[test]
    fn delegation_needs_both_write_and_execute() {
        let grant = |write, bash| ToolPermissions {
            read: true,
            write,
            bash,
            web: true,
        };

        assert!(delegation_granted(grant(true, true)));
        assert!(!delegation_granted(grant(true, false)));
        assert!(!delegation_granted(grant(false, true)));
        assert!(!delegation_granted(grant(false, false)));
    }

    #[test]
    fn the_definition_is_destructive_and_requires_its_arguments() {
        let def = definition();

        assert_eq!(def.name, CODING_TASK_TOOL);
        assert!(def.is_destructive, "delegating a change needs confirmation");
        assert_eq!(
            def.input_schema["required"],
            json!(["description", "targets"])
        );
        assert_eq!(
            def.input_schema["properties"]["targets"]["maxItems"],
            json!(MAX_CODING_TASK_TARGETS)
        );
    }
}
