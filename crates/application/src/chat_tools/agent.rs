//! The `agent` tool's definition and arguments (ADR-0024 Decision 1).
//!
//! Its `explore` kind hands a broad read to an explorer, which reads in a
//! context of its own and returns its answer; its `change` kind hands two or
//! more parts of a change to change agents, one per part, each writing only
//! its part's files into the root turn's staged writes. The daemon runs them
//! (`daemon::chat::subagents`); this module only says what the model may ask
//! for and refuses the rest.

use std::collections::BTreeMap;

use koteli_core::tool::ToolDef;
use serde_json::Value;

use super::coding_task::normalize_target;

pub const AGENT_TOOL: &str = "agent";

/// The kind that reads and answers.
pub const EXPLORE_KIND: &str = "explore";

/// The kind that changes files.
pub const CHANGE_KIND: &str = "change";

/// Most parts one call may hand out.
///
/// WHY a bound: each part is an agent whose model calls the turn pays for,
/// and a split into many small parts is the per-file split ADR-0024 rejects.
pub const MAX_PARTS: usize = 8;

/// Most files one part may name.
const MAX_PART_FILES: usize = 32;

/// Longest prompt one agent may carry.
const MAX_PROMPT_BYTES: usize = 16 * 1024;

/// The kinds a turn's `agent` tool offers (ADR-0024 Decision 5): `explore`
/// wherever the turn may read, `change` where it may write and run commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentKinds {
    pub explore: bool,
    pub change: bool,
}

impl AgentKinds {
    /// Whether the tool is offered at all.
    pub fn any(self) -> bool {
        self.explore || self.change
    }

    fn names(self) -> Vec<&'static str> {
        [(self.explore, EXPLORE_KIND), (self.change, CHANGE_KIND)]
            .into_iter()
            .filter_map(|(offered, name)| offered.then_some(name))
            .collect()
    }

    /// The offered kinds, quoted, for a refusal: `"explore" or "change"`.
    fn quoted(self) -> String {
        self.names()
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(" or ")
    }
}

const EXPLORE_DESCRIPTION: &str = "`explore`: hand a broad read to an explorer. It starts from \
    your `prompt` alone, not from this conversation, reads the project with read_file, \
    search_files, grep_code, and the code-graph tools, and cannot change files or run commands; \
    its final answer is the call's result: answer from it, since what it read never enters your \
    context. Use it only when answering needs more read than fits in your context; read the files \
    yourself otherwise, even several. Say in the prompt what to find out and what the answer must \
    name. Several explore calls in one response run at the same time.";

const CHANGE_DESCRIPTION: &str = "`change`: hand two or more parts of one change to change \
    agents, one agent per part. Each agent starts from a brief koteli writes for it (your \
    prompt for the part, the part's files, and what it uses of the other parts' files), not \
    from this conversation, and may change only its part's files; its writes join this turn's \
    changes, each confirmed as yours are. When every agent is done, the project's checks run \
    once, and the result holds each agent's answer, the files it changed, and the checks. Use \
    it only when the user asks for agents or when a change has parts that can be made apart; \
    make a small change, or a change of one part, yourself. Two parts may not name the same \
    file. In each part's prompt, say what the part must do and name anything the parts share \
    (a type, a function, a format).";

/// The tool as a turn offering `kinds` describes it.
pub fn definition(kinds: AgentKinds) -> ToolDef {
    let mut description = String::from("Hand work to agents that run beside this turn.");
    let mut properties = serde_json::Map::new();
    let mut kind_lines = Vec::new();
    if kinds.explore {
        description.push(' ');
        description.push_str(EXPLORE_DESCRIPTION);
        kind_lines.push("`explore`: an explorer reads and answers.");
        properties.insert(
            "prompt".into(),
            serde_json::json!({
                "type": "string",
                "description": "For `explore`: what the explorer must find out, and what its answer must name."
            }),
        );
    }
    if kinds.change {
        description.push(' ');
        description.push_str(CHANGE_DESCRIPTION);
        kind_lines.push("`change`: each part's agent changes its own files.");
        properties.insert(
            "parts".into(),
            serde_json::json!({
                "type": "array",
                "minItems": 2,
                "maxItems": MAX_PARTS,
                "description": "For `change`: the parts of the change, one agent each.",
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
            }),
        );
    }
    properties.insert(
        "kind".into(),
        serde_json::json!({
            "type": "string",
            "enum": kinds.names(),
            "description": kind_lines.join(" ")
        }),
    );
    ToolDef {
        name: AGENT_TOOL.into(),
        description,
        input_schema: serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": ["kind"]
        }),
        // WHY only with `change`: an explorer only reads, and the tool asks
        // per call (`requires_confirmation`) where both kinds are offered.
        is_destructive: kinds.change,
    }
}

/// The kind `args` asks for, unchecked: what the tool loop needs to decide
/// whether the call may run beside others before it is parsed.
pub fn requested_kind(args: &Value) -> Option<&str> {
    args.get("kind").and_then(Value::as_str)
}

/// One `agent` call, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCall {
    /// An explorer, started from `prompt`.
    Explore {
        prompt: String,
    },
    Change(ChangeArgs),
}

impl AgentCall {
    /// Parse and check `args` against the kinds this turn offers, or say
    /// why the call is refused.
    pub fn parse(args: &Value, kinds: AgentKinds) -> Result<Self, String> {
        match requested_kind(args) {
            Some(EXPLORE_KIND) if kinds.explore => {
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|prompt| !prompt.is_empty())
                    .ok_or_else(|| {
                        "an explore call needs a `prompt` saying what to find out".to_owned()
                    })?;
                if prompt.len() > MAX_PROMPT_BYTES {
                    return Err(format!("the prompt exceeds {MAX_PROMPT_BYTES} bytes"));
                }
                Ok(Self::Explore {
                    prompt: prompt.to_owned(),
                })
            }
            Some(CHANGE_KIND) if kinds.change => ChangeArgs::parse(args).map(Self::Change),
            Some(other) => Err(format!(
                "kind {other:?} is not available in this turn: use {}",
                kinds.quoted()
            )),
            None => Err(format!("`kind` must be {}", kinds.quoted())),
        }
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

/// `text` with each backslash JSON knows no escape for dropped, keeping
/// the character after it.
///
/// WHY: every `parts` string a model sent live escaped a backtick
/// (`` \` ``), which JSON does not allow, so none parsed (I-091 S6).
fn without_unknown_escapes(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            kept.push(c);
            continue;
        }
        match chars.next() {
            Some(next @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')) => {
                kept.push('\\');
                kept.push(next);
            }
            Some(next) => kept.push(next),
            None => kept.push('\\'),
        }
    }
    kept
}

/// The parts a `change` call's `parts` holds: the list, or a string
/// holding it as JSON, a backslash JSON has no escape for dropped; `None`
/// for anything else.
///
/// WHY a string taken: a model sent `parts` so in 6 of 10 calls live, and
/// each refusal cost a call or the split (I-091 S4); WHY public: clients
/// name a change call by its parts' files, as the daemon reads them.
pub fn change_parts(args: &Value) -> Option<Vec<Value>> {
    match args.get("parts")? {
        Value::Array(parts) => Some(parts.clone()),
        Value::String(text) => match serde_json::from_str(text)
            .or_else(|_| serde_json::from_str(&without_unknown_escapes(text)))
        {
            Ok(Value::Array(parts)) => Some(parts),
            _ => None,
        },
        _ => None,
    }
}

impl ChangeArgs {
    /// Parse and check a `change` call's parts, or say why the call is
    /// refused.
    ///
    /// WHY refused here, before any agent starts (ADR-0024 Decision 2): one
    /// part is the turn's own change, and two parts writing one file would
    /// overwrite each other's staged bytes.
    fn parse(args: &Value) -> Result<Self, String> {
        let raw_parts =
            change_parts(args).ok_or_else(|| "`parts` must be a list of parts".to_owned())?;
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

    const BOTH: AgentKinds = AgentKinds {
        explore: true,
        change: true,
    };

    fn part(prompt: &str, files: &[&str]) -> Value {
        json!({"prompt": prompt, "files": files})
    }

    fn change(args: &Value) -> Result<ChangeArgs, String> {
        match AgentCall::parse(args, BOTH)? {
            AgentCall::Change(change) => Ok(change),
            other => panic!("not a change call: {other:?}"),
        }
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

        let parsed = change(&args).unwrap();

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
    fn parts_sent_as_a_string_holding_the_list_are_taken_as_the_list() {
        // As Kilo's nemotron sent them in 6 of 10 calls (I-091 S4).
        let list = json!([part("fix a", &["src/a.rs"]), part("fix b", &["src/b.rs"])]);
        let sent_as_string = json!({"kind": "change", "parts": list.to_string()});

        let parsed = change(&sent_as_string).unwrap();

        assert_eq!(
            parsed,
            change(&json!({"kind": "change", "parts": list})).unwrap()
        );
        // As every such string was live: a backtick escaped, which JSON
        // does not allow.
        let escaped = list.to_string().replace("fix a", "fix `a` \\` here");
        let parsed = change(&json!({"kind": "change", "parts": escaped})).unwrap();
        assert_eq!(parsed.parts[0].prompt, "fix `a` ` here");
        for not_a_list in [json!("fix a and b"), json!("{\"prompt\": \"p\"}"), json!(3)] {
            let error = change(&json!({"kind": "change", "parts": not_a_list})).unwrap_err();
            assert_eq!(error, "`parts` must be a list of parts", "{not_a_list}");
        }
    }

    #[test]
    fn fewer_than_two_parts_are_refused_as_the_turns_own_change() {
        let one = json!({"kind": "change", "parts": [part("do it", &["src/a.rs"])]});

        let error = change(&one).unwrap_err();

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

        let error = change(&args).unwrap_err();

        assert!(
            error.contains("`src/shared.rs` (parts 1 and 3) is named by more than one"),
            "{error}"
        );
    }

    #[test]
    fn malformed_parts_are_refused_saying_why() {
        let cases = [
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
            let error = change(&args).unwrap_err();
            assert!(error.contains(expected), "{args}: {error}");
        }
        let many: Vec<Value> = (0..=MAX_PARTS)
            .map(|index| part("p", &[&format!("f{index}.rs")]))
            .collect();
        let error = change(&json!({"kind": "change", "parts": many})).unwrap_err();
        assert!(error.contains("at most 8 parts"), "{error}");
    }

    #[test]
    fn an_explore_call_is_taken_with_its_prompt_trimmed() {
        let args = json!({"kind": "explore", "prompt": "  where is the count kept?\n"});

        assert_eq!(
            AgentCall::parse(&args, BOTH),
            Ok(AgentCall::Explore {
                prompt: "where is the count kept?".into()
            })
        );
        let read_only = AgentKinds {
            explore: true,
            change: false,
        };
        assert!(AgentCall::parse(&args, read_only).is_ok());
    }

    #[test]
    fn a_kind_the_turn_does_not_offer_or_a_missing_prompt_is_refused_saying_why() {
        let read_only = AgentKinds {
            explore: true,
            change: false,
        };
        let change_only = AgentKinds {
            explore: false,
            change: true,
        };
        let two_parts = json!({
            "kind": "change",
            "parts": [part("a", &["a.rs"]), part("b", &["b.rs"])]
        });
        let cases = [
            (
                AgentCall::parse(&two_parts, read_only),
                "kind \"change\" is not available in this turn: use \"explore\"",
            ),
            (
                AgentCall::parse(&json!({"kind": "explore", "prompt": "p"}), change_only),
                "kind \"explore\" is not available in this turn: use \"change\"",
            ),
            (
                AgentCall::parse(&json!({"prompt": "p"}), BOTH),
                "`kind` must be \"explore\" or \"change\"",
            ),
            (
                AgentCall::parse(&json!({"kind": "explore"}), BOTH),
                "an explore call needs a `prompt`",
            ),
            (
                AgentCall::parse(&json!({"kind": "explore", "prompt": " \n"}), BOTH),
                "an explore call needs a `prompt`",
            ),
            (
                AgentCall::parse(
                    &json!({"kind": "explore", "prompt": "x".repeat(MAX_PROMPT_BYTES + 1)}),
                    BOTH,
                ),
                "exceeds 16384 bytes",
            ),
        ];
        for (parsed, expected) in cases {
            let error = parsed.unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn the_definition_offers_only_the_turns_kinds_and_is_destructive_only_with_change() {
        let both = definition(BOTH);
        let read_only = definition(AgentKinds {
            explore: true,
            change: false,
        });

        assert_eq!(both.name, "agent");
        assert!(both.is_destructive);
        assert_eq!(
            both.input_schema["properties"]["kind"]["enum"],
            json!(["explore", "change"])
        );
        assert_eq!(both.input_schema["required"], json!(["kind"]));
        assert!(both.description.contains("`explore`") && both.description.contains("`change`"));
        assert!(!read_only.is_destructive);
        assert_eq!(
            read_only.input_schema["properties"]["kind"]["enum"],
            json!(["explore"])
        );
        assert!(read_only.input_schema["properties"].get("parts").is_none());
        assert!(!read_only.description.contains("`change`"));
    }
}
