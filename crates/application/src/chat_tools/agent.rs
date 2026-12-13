//! The `agent` tool's definition and arguments (ADR-0024 Decision 1).
//!
//! Its `change` kind hands two or more parts of a change to change agents,
//! one per part, each writing only its part's files into the root turn's
//! staged writes. The daemon runs them (`daemon::chat::subagents`); this
//! module only says what the model may ask for and refuses the rest.

use std::collections::BTreeMap;

use koteli_core::tool::ToolDef;
use serde_json::Value;

use super::coding_task::normalize_target;

pub const AGENT_TOOL: &str = "agent";

/// The kind that changes files.
pub const CHANGE_KIND: &str = "change";

/// Most parts one call may hand out.
///
/// WHY a bound: each part is an agent whose model calls the turn pays for,
/// and a split into many small parts is the per-file split ADR-0024 rejects.
pub const MAX_PARTS: usize = 8;

/// Most files one part may name.
const MAX_PART_FILES: usize = 32;

/// Longest prompt one part may carry.
const MAX_PROMPT_BYTES: usize = 16 * 1024;

pub fn definition() -> ToolDef {
    ToolDef {
        name: AGENT_TOOL.into(),
        description: "Hand two or more parts of one change to change agents, one agent per \
            part. Each agent starts from a brief koteli writes for it (your prompt for the part, \
            the part's files, and what it uses of the other parts' files), not from this \
            conversation, and may change only its part's files; its writes join this turn's \
            changes, each confirmed as yours are. When every agent is done, the project's \
            checks run once, and the result holds each agent's answer, the files it changed, \
            and the checks. Use it only when the user asks for agents or when a change has \
            parts that can be made apart; make a small change, or a change of one part, \
            yourself. Two parts may not name the same file. In each part's prompt, say what \
            the part must do and name anything the parts share (a type, a function, a format)."
            .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": [CHANGE_KIND],
                    "description": "`change`: each part's agent changes its own files."
                },
                "parts": {
                    "type": "array",
                    "minItems": 2,
                    "maxItems": MAX_PARTS,
                    "description": "The parts of the change, one agent each.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "prompt": {
                                "type": "string",
                                "description": "What this part's agent must do, with anything it shares with the other parts."
                            },
                            "files": {
                                "type": "array",
                                "minItems": 1,
                                "items": { "type": "string" },
                                "description": "The files this part may create or change, relative to the workspace root."
                            }
                        },
                        "required": ["prompt", "files"]
                    }
                }
            },
            "required": ["kind", "parts"]
        }),
        is_destructive: true,
    }
}

/// One part of a `change` call: what its agent must do, and the only files
/// it may create or change, normalized and in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub prompt: String,
    pub files: Vec<String>,
}

/// A `change` call's parts, checked against each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeArgs {
    pub parts: Vec<Part>,
}

impl ChangeArgs {
    /// Parse and check `args`, or say why the call is refused.
    ///
    /// WHY refused here, before any agent starts (ADR-0024 Decision 2): one
    /// part is the turn's own change, and two parts writing one file would
    /// overwrite each other's staged bytes.
    pub fn parse(args: &Value) -> Result<Self, String> {
        match args.get("kind").and_then(Value::as_str) {
            Some(CHANGE_KIND) => {}
            Some(other) => {
                return Err(format!(
                    "kind {other:?} is not available: use \"{CHANGE_KIND}\""
                ));
            }
            None => return Err(format!("`kind` must be \"{CHANGE_KIND}\"")),
        }
        let raw_parts = match args.get("parts") {
            Some(Value::Array(parts)) => parts,
            _ => return Err("`parts` must be a list of parts".into()),
        };
        if raw_parts.len() < 2 {
            return Err(format!(
                "a change call needs two or more parts, and this one has {}: make a change \
                 of one part yourself in this turn",
                raw_parts.len()
            ));
        }
        if raw_parts.len() > MAX_PARTS {
            return Err(format!(
                "a change call may have at most {MAX_PARTS} parts, and this one has {}",
                raw_parts.len()
            ));
        }
        let mut parts = Vec::with_capacity(raw_parts.len());
        for (index, raw) in raw_parts.iter().enumerate() {
            parts.push(parse_part(index + 1, raw)?);
        }
        refuse_shared_files(&parts)?;
        Ok(Self { parts })
    }
}

fn parse_part(number: usize, raw: &Value) -> Result<Part, String> {
    let prompt = raw
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .ok_or_else(|| format!("part {number} needs a `prompt` saying what its agent must do"))?;
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(format!(
            "part {number}'s prompt exceeds {MAX_PROMPT_BYTES} bytes"
        ));
    }
    let raw_files = match raw.get("files") {
        Some(Value::Array(files)) if !files.is_empty() => files,
        _ => {
            return Err(format!(
                "part {number} needs `files`, the files its agent may create or change"
            ));
        }
    };
    if raw_files.len() > MAX_PART_FILES {
        return Err(format!(
            "part {number} names {} files, more than {MAX_PART_FILES}",
            raw_files.len()
        ));
    }
    let mut files: Vec<String> = Vec::with_capacity(raw_files.len());
    for raw_file in raw_files {
        let raw_file = raw_file
            .as_str()
            .ok_or_else(|| format!("part {number}'s files must be paths"))?;
        let file = normalize_target(raw_file).map_err(|error| format!("part {number}: {error}"))?;
        // WHY: an agent's grant is the files it may write, and a directory
        // would let two parts reach one file unseen.
        if file == "." || file.ends_with('/') {
            return Err(format!(
                "part {number} names {raw_file:?}, a directory: name the files the part may \
                 create or change"
            ));
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(Part {
        prompt: prompt.to_owned(),
        files,
    })
}

/// Refuse parts that name a file in common, naming the file and the parts.
fn refuse_shared_files(parts: &[Part]) -> Result<(), String> {
    let mut owners: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, part) in parts.iter().enumerate() {
        for file in &part.files {
            owners.entry(file.as_str()).or_default().push(index + 1);
        }
    }
    let shared: Vec<String> = owners
        .into_iter()
        .filter(|(_, owners)| owners.len() > 1)
        .map(|(file, owners)| {
            let named: Vec<String> = owners.iter().map(usize::to_string).collect();
            format!("`{file}` (parts {})", named.join(" and "))
        })
        .collect();
    if shared.is_empty() {
        return Ok(());
    }
    Err(format!(
        "two parts may not change the same file, and {} {} named by more than one: give \
         each file to one part, or make the change yourself in this turn",
        shared.join(", "),
        if shared.len() == 1 { "is" } else { "are" }
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn part(prompt: &str, files: &[&str]) -> Value {
        json!({"prompt": prompt, "files": files})
    }

    #[test]
    fn two_parts_with_their_own_files_are_taken_normalized() {
        let args = json!({
            "kind": "change",
            "parts": [
                part("fix the count", &["./src/count.rs", "src\\count.rs"]),
                part("add --json", &["src/main.rs", "README.md"]),
            ]
        });

        let parsed = ChangeArgs::parse(&args).unwrap();

        assert_eq!(
            parsed.parts,
            vec![
                Part {
                    prompt: "fix the count".into(),
                    files: vec!["src/count.rs".into()],
                },
                Part {
                    prompt: "add --json".into(),
                    files: vec!["src/main.rs".into(), "README.md".into()],
                },
            ]
        );
    }

    #[test]
    fn fewer_than_two_parts_are_refused_as_the_turns_own_change() {
        let one = json!({"kind": "change", "parts": [part("do it", &["src/a.rs"])]});

        let error = ChangeArgs::parse(&one).unwrap_err();

        assert!(
            error.contains("needs two or more parts, and this one has 1"),
            "{error}"
        );
        assert!(
            error.contains("make a change of one part yourself"),
            "{error}"
        );
    }

    #[test]
    fn parts_naming_one_file_are_refused_naming_the_file_and_the_parts() {
        let args = json!({
            "kind": "change",
            "parts": [
                part("a", &["src/a.rs", "src/shared.rs"]),
                part("b", &["src/b.rs"]),
                part("c", &["./src/shared.rs"]),
            ]
        });

        let error = ChangeArgs::parse(&args).unwrap_err();

        assert!(
            error.contains("`src/shared.rs` (parts 1 and 3) is named by more than one"),
            "{error}"
        );
    }

    #[test]
    fn malformed_parts_are_refused_saying_why() {
        let cases = [
            (json!({"parts": []}), "`kind` must be \"change\""),
            (
                json!({"kind": "explore", "parts": []}),
                "kind \"explore\" is not available",
            ),
            (json!({"kind": "change"}), "`parts` must be a list"),
            (
                json!({"kind": "change", "parts": [part("a", &["x.rs"]), {"files": ["y.rs"]}]}),
                "part 2 needs a `prompt`",
            ),
            (
                json!({"kind": "change", "parts": [part("a", &["x.rs"]), part("b", &[])]}),
                "part 2 needs `files`",
            ),
            (
                json!({"kind": "change", "parts": [part("a", &["src/"]), part("b", &["y.rs"])]}),
                "part 1 names \"src/\", a directory",
            ),
            (
                json!({"kind": "change", "parts": [part("a", &["."]), part("b", &["y.rs"])]}),
                "a directory",
            ),
            (
                json!({"kind": "change", "parts": [part("a", &["../x.rs"]), part("b", &["y.rs"])]}),
                "part 1: target \"../x.rs\" must stay inside the workspace root",
            ),
            (
                json!({"kind": "change", "parts": [part("a", &[".git/config"]), part("b", &["y.rs"])]}),
                "inside git metadata",
            ),
        ];
        for (args, expected) in cases {
            let error = ChangeArgs::parse(&args).unwrap_err();
            assert!(error.contains(expected), "{args}: {error}");
        }
        let many: Vec<Value> = (0..=MAX_PARTS)
            .map(|index| part("p", &[&format!("f{index}.rs")]))
            .collect();
        let error = ChangeArgs::parse(&json!({"kind": "change", "parts": many})).unwrap_err();
        assert!(error.contains("at most 8 parts"), "{error}");
    }

    #[test]
    fn the_definition_is_destructive_and_offers_the_change_kind() {
        let definition = definition();

        assert_eq!(definition.name, "agent");
        assert!(definition.is_destructive);
        assert_eq!(
            definition.input_schema["properties"]["kind"]["enum"],
            json!(["change"])
        );
        assert_eq!(
            definition.input_schema["required"],
            json!(["kind", "parts"])
        );
    }
}
