//! The `run_checks` contract: its definition, arguments, and result text
//! (I-085 S3).
//!
//! WHY here: as for `run_coding_task`, a client that only estimates its
//! context (the TUI) counts the same tool the daemon offers. Running it
//! needs the daemon's validation pipeline, so execution lives in
//! `daemon::chat::run_checks`.

use std::path::{Component, Path};

use koteli_core::tool::ToolDef;
use koteli_core::validation::{ProjectChecks, ValidationStatus};
use serde_json::Value;

/// Name the model calls the project check by.
pub const RUN_CHECKS_TOOL: &str = "run_checks";

/// Longest a `directory` argument may be.
const MAX_DIRECTORY_BYTES: usize = 512;

/// Definition of `run_checks`, identical wherever it is offered.
pub fn definition() -> ToolDef {
    ToolDef {
        name: RUN_CHECKS_TOOL.into(),
        description: "Run the project's own checks — build (cargo check), lint (cargo clippy), \
            and tests (cargo test), each over the whole Cargo workspace — on its files as they \
            are, and return each check's outcome, time, command, and the first lines of any \
            failure. Use it to verify, build, or test the project: it changes no file, starts \
            no task, and commits nothing, and a failed check is its answer, not an error. Files \
            this turn changed and has not committed yet are checked with the others. A first \
            build can take minutes."
            .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "directory": {
                    "type": "string",
                    "description": "Only when the workspace root has no Cargo.toml: the directory of the crate to check, relative to the workspace root. Omit it to check the project at the root."
                }
            }
        }),
        // WHY confirmed like `run_coding_task`: building and testing runs the
        // project's build scripts and tests, which is execution (I-085 D2).
        is_destructive: true,
    }
}

/// Validated arguments of one `run_checks` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunChecksArgs {
    /// The crate's directory relative to the turn root, `/`-separated,
    /// without `./` or a trailing `/`; `None` for the project at the root.
    pub directory: Option<String>,
}

impl RunChecksArgs {
    /// Validate model-supplied arguments.
    ///
    /// WHY: the directory comes from a model and is joined to the project
    /// root; anything that could leave it is refused here.
    pub fn parse(args: &Value) -> Result<Self, String> {
        let raw = match args.get("directory") {
            None | Some(Value::Null) => return Ok(Self { directory: None }),
            Some(Value::String(raw)) => raw,
            Some(_) => return Err("`directory` must be a string".into()),
        };
        if raw.len() > MAX_DIRECTORY_BYTES {
            return Err(format!("`directory` exceeds {MAX_DIRECTORY_BYTES} bytes"));
        }
        let unified = raw.trim().replace('\\', "/");
        if unified.starts_with('/') || Path::new(&unified).is_absolute() {
            return Err(format!(
                "`directory` {raw:?} must be relative to the workspace root"
            ));
        }
        let mut parts = Vec::new();
        for component in Path::new(&unified).components() {
            match component {
                Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
                Component::CurDir => {}
                _ => {
                    return Err(format!(
                        "`directory` {raw:?} must stay inside the workspace root"
                    ));
                }
            }
        }
        Ok(Self {
            directory: (!parts.is_empty()).then(|| parts.join("/")),
        })
    }
}

/// Lines of one check's output the result keeps.
const OUTPUT_LINES: usize = 40;

/// The tool's result: what the project's checks found, for the model.
///
/// `asked` is the directory the call named, repository-relative; `staged`
/// how many of the turn's uncommitted files were checked with the others.
pub fn report(checks: &ProjectChecks, asked: Option<&str>, staged: usize) -> String {
    let mut lines = vec![
        "Checks of the project (run by the system on its files as they are; nothing was \
         changed or committed):"
            .to_owned(),
    ];
    match checks.manifest.as_deref() {
        Some("Cargo.toml") => {
            lines.push("Project: the Cargo workspace at the root (`Cargo.toml`)".into());
            if let Some(asked) = asked {
                lines.push(format!(
                    "The root has a Cargo.toml, so its whole workspace was checked; \
                     `directory` (`{asked}`) is used only when the root has none."
                ));
            }
        }
        Some(manifest) => lines.push(format!(
            "Project: the crate at `{}` (`{manifest}`)",
            manifest
                .trim_end_matches("Cargo.toml")
                .trim_end_matches('/')
        )),
        None => {}
    }
    if staged > 0 {
        lines.push(format!(
            "Checked with {staged} file{} this turn changed and has not committed yet.",
            if staged == 1 { "" } else { "s" }
        ));
    }
    if checks.checks.is_empty() {
        lines.push("No check is enabled for this project's validation, so nothing ran.".into());
        return lines.join("\n");
    }
    for check in &checks.checks {
        let result = &check.result;
        let outcome = match result.status {
            ValidationStatus::Passed => "passed",
            ValidationStatus::Failed => "failed",
            ValidationStatus::Skipped => "did not run",
        };
        let mut line = format!("- `{}` {outcome}", result.check_name);
        if let Some(run) = &result.run {
            line.push_str(&format!(" in {}", seconds(run.duration_ms)));
        }
        if let Some(command) = &check.command {
            line.push_str(&format!(": `{command}`"));
        }
        lines.push(line);
        if let Some(message) = result
            .message
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            let output: Vec<&str> = message.lines().collect();
            lines.extend(
                output
                    .iter()
                    .take(OUTPUT_LINES)
                    .map(|line| format!("  {line}")),
            );
            if output.len() > OUTPUT_LINES {
                lines.push(format!("  … {} more lines", output.len() - OUTPUT_LINES));
            }
        }
    }
    let failed: Vec<&str> = checks
        .checks
        .iter()
        .filter(|check| check.result.status == ValidationStatus::Failed)
        .map(|check| check.result.check_name.as_str())
        .collect();
    let ran = checks
        .checks
        .iter()
        .filter(|check| check.result.status != ValidationStatus::Skipped)
        .count();
    lines.push(if !failed.is_empty() {
        format!(
            "Result: {} of {} checks failed ({}). This is the state of the project's files; \
             changing them fixes it.",
            failed.len(),
            checks.checks.len(),
            failed.join(", ")
        )
    } else if ran == checks.checks.len() {
        "Result: every check passed.".into()
    } else if ran == 0 {
        "Result: no check ran; see why above.".into()
    } else {
        "Result: every check that ran passed; see above for the ones that did not run.".into()
    });
    lines.join("\n")
}

/// `ms` as seconds with one decimal.
fn seconds(ms: u64) -> String {
    format!("{}.{}s", ms / 1000, (ms % 1000) / 100)
}

#[cfg(test)]
mod tests {
    use koteli_core::validation::{CheckRun, ProjectCheckRun, ValidationResult};
    use serde_json::json;

    use super::*;

    fn ran(result: ValidationResult, command: &str, ms: u64) -> ProjectCheckRun {
        ProjectCheckRun {
            command: Some(command.into()),
            result: result.with_run(CheckRun::new(std::time::Duration::from_millis(ms), false)),
        }
    }

    #[test]
    fn it_is_confirmed_like_a_delegation() {
        let def = definition();
        assert_eq!(def.name, RUN_CHECKS_TOOL);
        assert!(def.is_destructive);
        assert!(def.input_schema["properties"]["directory"].is_object());
    }

    #[test]
    fn a_directory_must_stay_inside_the_root() {
        let parsed = |args| RunChecksArgs::parse(&args).map(|args| args.directory);
        assert_eq!(parsed(json!({})), Ok(None));
        assert_eq!(parsed(json!({ "directory": null })), Ok(None));
        assert_eq!(parsed(json!({ "directory": "." })), Ok(None));
        assert_eq!(
            parsed(json!({ "directory": "./tool/" })),
            Ok(Some("tool".into()))
        );
        assert_eq!(
            parsed(json!({ "directory": "apps\\cli" })),
            Ok(Some("apps/cli".into()))
        );
        for refused in [
            json!({ "directory": "../elsewhere" }),
            json!({ "directory": "tool/../../x" }),
            json!({ "directory": "/etc" }),
            json!({ "directory": 3 }),
            json!({ "directory": "x".repeat(MAX_DIRECTORY_BYTES + 1) }),
        ] {
            assert!(parsed(refused.clone()).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_failed_check_is_named_with_its_command_and_first_lines() {
        let output = (1..=45)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let checks = ProjectChecks {
            manifest: Some("Cargo.toml".into()),
            checks: vec![
                ran(
                    ValidationResult::failed("TypeCheck", true, output),
                    "cargo check --workspace --quiet",
                    3_250,
                ),
                ran(
                    ValidationResult::passed("Tests", false),
                    "cargo test --workspace --quiet --no-fail-fast",
                    900,
                ),
            ],
        };
        let text = report(&checks, Some("crates/member"), 2);

        assert!(
            text.contains("- `TypeCheck` failed in 3.2s: `cargo check --workspace --quiet`"),
            "{text}"
        );
        assert!(text.contains("  line 1\n"), "{text}");
        assert!(text.contains("  line 40\n"), "{text}");
        assert!(!text.contains("line 41"), "{text}");
        assert!(text.contains("  … 5 more lines"), "{text}");
        assert!(
            text.contains(
                "- `Tests` passed in 0.9s: `cargo test --workspace --quiet --no-fail-fast`"
            ),
            "{text}"
        );
        assert!(
            text.contains("Result: 1 of 2 checks failed (TypeCheck)."),
            "{text}"
        );
        assert!(text.contains("whole workspace was checked"), "{text}");
        assert!(
            text.contains("Checked with 2 files this turn changed"),
            "{text}"
        );
    }

    #[test]
    fn every_passed_check_reads_as_passed() {
        let checks = ProjectChecks {
            manifest: Some("tool/Cargo.toml".into()),
            checks: vec![ran(
                ValidationResult::passed("TypeCheck", true),
                "cargo check --manifest-path tool/Cargo.toml --workspace --quiet",
                10,
            )],
        };
        let text = report(&checks, Some("tool"), 0);

        assert!(
            text.contains("Project: the crate at `tool` (`tool/Cargo.toml`)"),
            "{text}"
        );
        assert!(text.ends_with("Result: every check passed."), "{text}");
        assert!(!text.contains("has not committed"), "{text}");
    }

    #[test]
    fn a_project_with_nothing_to_build_says_why() {
        let reason = "the project root has no Cargo.toml; crates below it: `tool`";
        let checks = ProjectChecks {
            manifest: None,
            checks: vec![ProjectCheckRun {
                command: None,
                result: ValidationResult::skipped("TypeCheck", true, reason),
            }],
        };
        let text = report(&checks, None, 0);

        assert!(text.contains("- `TypeCheck` did not run\n"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(
            text.ends_with("Result: no check ran; see why above."),
            "{text}"
        );
    }
}
