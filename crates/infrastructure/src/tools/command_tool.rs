//! Operator-declared command tools: `[[command_tool]]` in `koteli.toml`.
//!
//! WHY argv and no shell: the operator writes the program and its argument
//! template; the model only fills in parameter values, each of which reaches
//! the program as text inside one argument. No value can become a shell
//! command, an extra argument, or a flag.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_shared::event::{
    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::render_process_output;
use super::workspace_bash::{Invocation, WorkspaceExecutor};
use crate::process::argument_escapes_root;

const DEFAULT_TIMEOUT_SECS: u64 = 60;
/// The process policy's ceiling, so a declared timeout means what it says.
const MAX_TIMEOUT_SECS: u64 = 120;
const MAX_NAME_CHARS: usize = 48;
const MAX_VALUE_CHARS: usize = 4096;

/// One `[[command_tool]]` entry.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandToolConfig {
    /// The tool's name as the model sees it.
    pub name: String,
    /// What the tool does, for the model.
    pub description: String,
    /// A bare program name, found on `PATH` (or in the sandbox image).
    pub program: String,
    /// The argument template; `{parameter}` is replaced by its value.
    #[serde(default)]
    pub args: Vec<String>,
    /// Each parameter's name and its description for the model; all are
    /// required strings.
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
    /// Seconds before the process is stopped; default 60, at most 120.
    pub timeout_secs: Option<u64>,
    /// Whether each call is confirmed first; default `true`.
    pub destructive: Option<bool>,
}

impl CommandToolConfig {
    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS))
    }

    fn is_destructive(&self) -> bool {
        self.destructive.unwrap_or(true)
    }
}

/// Check every declared tool, naming the first one that cannot be offered.
///
/// WHY at startup: a broken entry would otherwise surface only when a model
/// first calls it, in the middle of someone's turn.
pub fn validate_command_tools(
    tools: &[CommandToolConfig],
    reserved_names: &[&str],
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for tool in tools {
        let name = &tool.name;
        let fail = |reason: String| Err(format!("[[command_tool]] '{name}': {reason}"));
        if !is_identifier(name) || name.len() > MAX_NAME_CHARS {
            return fail(format!(
                "a name is lower-case letters, digits, and '_', starting with a letter, at most {MAX_NAME_CHARS} characters"
            ));
        }
        if reserved_names.contains(&name.as_str()) {
            return fail("the name belongs to a built-in tool".into());
        }
        if !seen.insert(name.as_str()) {
            return fail("the name is declared twice".into());
        }
        if tool.description.trim().is_empty() {
            return fail("the description is empty".into());
        }
        let program = tool.program.trim();
        if program.is_empty() || program.contains(['/', '\\']) || program != tool.program {
            return fail("program must be a bare program name, without a path".into());
        }
        match tool.timeout_secs {
            Some(0) => return fail("timeout_secs must be greater than zero".into()),
            Some(secs) if secs > MAX_TIMEOUT_SECS => {
                return fail(format!("timeout_secs must be at most {MAX_TIMEOUT_SECS}"));
            }
            _ => {}
        }
        if let Some(parameter) = tool.parameters.keys().find(|key| !is_identifier(key)) {
            return fail(format!(
                "parameter '{parameter}' is not lower-case letters, digits, and '_'"
            ));
        }
        let mut used = BTreeSet::new();
        for argument in &tool.args {
            for placeholder in placeholders(argument) {
                if !tool.parameters.contains_key(placeholder) {
                    return fail(format!("{{{placeholder}}} names no declared parameter"));
                }
                used.insert(placeholder);
            }
            // WHY with a stand-in: the host process policy refuses absolute
            // and parent paths in any argument, so a fixed one would fail on
            // every call; refuse it here instead.
            if argument_escapes_root(&substitute(argument, |_| "x")) {
                return fail(format!(
                    "argument '{argument}' is an absolute or parent path, or a response file"
                ));
            }
        }
        if let Some(unused) = tool
            .parameters
            .keys()
            .find(|key| !used.contains(key.as_str()))
        {
            return fail(format!("parameter '{unused}' is never used in args"));
        }
    }
    Ok(())
}

/// Why a call's arguments were refused.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// The call is malformed (a parameter missing or not a string): not a
    /// policy decision, so it is not recorded.
    Malformed(String),
    /// A value the policy refuses, recorded as `command_value`.
    Value {
        parameter: String,
        /// Which check refused it; never the value itself.
        reason: &'static str,
    },
}

impl Refusal {
    fn message(&self) -> String {
        match self {
            Self::Malformed(message) => message.clone(),
            Self::Value { parameter, .. } => format!(
                "'{parameter}' must not start with '-' or '@', name an absolute or parent path, contain NUL, or exceed {MAX_VALUE_CHARS} characters"
            ),
        }
    }
}

/// The check `value` fails, if any.
///
/// WHY each check: NUL cannot cross argv; a leading '-' or '@' would turn the
/// value into a flag or a response file; an absolute or parent path would
/// reach outside the workspace.
fn refused_value(value: &str) -> Option<&'static str> {
    if value.contains('\0') {
        Some("the value contains NUL")
    } else if value.starts_with('-') {
        Some("the value starts with '-'")
    } else if value.starts_with('@') {
        Some("the value starts with '@'")
    } else if argument_escapes_root(value) {
        Some("the value names an absolute or parent path")
    } else if value.chars().count() > MAX_VALUE_CHARS {
        Some("the value exceeds the length limit")
    } else {
        None
    }
}

/// A declared command, run through a turn's [`WorkspaceExecutor`].
pub struct CommandTool {
    config: CommandToolConfig,
    executor: Arc<WorkspaceExecutor>,
}

impl CommandTool {
    /// Offer `config`, which [`validate_command_tools`] accepted, running in
    /// `executor`'s workspace.
    pub fn new(config: CommandToolConfig, executor: Arc<WorkspaceExecutor>) -> Self {
        Self { config, executor }
    }

    /// The value of each parameter, or why the call is refused.
    fn values<'a>(&self, args: &'a Value) -> Result<BTreeMap<&str, &'a str>, Refusal> {
        let mut values = BTreeMap::new();
        for name in self.config.parameters.keys() {
            let value = args
                .get(name)
                .ok_or_else(|| Refusal::Malformed(format!("missing '{name}' argument")))?
                .as_str()
                .ok_or_else(|| Refusal::Malformed(format!("'{name}' must be a string")))?;
            if let Some(reason) = refused_value(value) {
                return Err(Refusal::Value {
                    parameter: name.clone(),
                    reason,
                });
            }
            values.insert(name.as_str(), value);
        }
        Ok(values)
    }

    /// Record `refusal` when it is a policy decision and the turn keeps an
    /// audit trail.
    ///
    /// WHY the subject is `<tool>.<parameter>`: the refused value can be a
    /// secret the model read, so it never enters the record.
    async fn record(&self, refusal: &Refusal) {
        let (Some(recorder), Refusal::Value { parameter, reason }) =
            (self.executor.recorder(), refusal)
        else {
            return;
        };
        let decision = SecurityDecision::new(
            DecisionOutcome::Denied,
            DecisionPoint::CommandValue,
            DecidedBy::Policy,
            format!("{}.{parameter}", self.config.name),
            DecisionAction::Run,
        )
        .with_reason(*reason);
        recorder.record(decision).await;
    }
}

#[async_trait]
impl Tool for CommandTool {
    fn def(&self) -> ToolDef {
        let properties: serde_json::Map<String, Value> = self
            .config
            .parameters
            .iter()
            .map(|(name, description)| {
                (
                    name.clone(),
                    json!({ "type": "string", "description": description }),
                )
            })
            .collect();
        ToolDef {
            name: self.config.name.clone(),
            description: self.config.description.clone(),
            input_schema: json!({
                "type": "object",
                "properties": properties,
                "required": self.config.parameters.keys().collect::<Vec<_>>(),
            }),
            is_destructive: self.config.is_destructive(),
        }
    }

    /// WHY values naming a hidden path ask even of a tool declared not
    /// destructive: the declaration speaks of the program, and the risk
    /// check asks before `cat .env` whoever wrote it (ADR-0025 Decision 6).
    fn requires_confirmation(&self, args: &Value) -> bool {
        self.config.is_destructive()
            || self.values(args).is_ok_and(|values| {
                self.executor
                    .names_hidden_path(values.values().copied(), None)
            })
    }

    async fn call(&self, args: Value) -> ToolResult {
        let values = match self.values(&args) {
            Ok(values) => values,
            Err(refusal) => {
                self.record(&refusal).await;
                return ToolResult::Error(refusal.message());
            }
        };
        let invocation = Invocation::Program {
            program: self.config.program.clone(),
            args: self
                .config
                .args
                .iter()
                .map(|argument| substitute(argument, |name| values[name]))
                .collect(),
        };
        match self
            .executor
            .execute_with_staging(invocation, None, self.config.timeout(), None, None)
            .await
        {
            Ok(executed) => {
                let mut text = render_process_output(&executed.output);
                if self.executor.writes_in_place() {
                    for warning in &executed.staging_warnings {
                        text.push_str("\n\n");
                        text.push_str(warning);
                    }
                } else if !executed.staging_warnings.is_empty() {
                    text.push_str("\n\nstaging warnings:");
                    for warning in &executed.staging_warnings {
                        text.push_str("\n- ");
                        text.push_str(warning);
                    }
                    text.push_str("\nSome changes were not staged for the turn.");
                }
                ToolResult::Text(text)
            }
            Err(error) => ToolResult::Error(format!("{} error: {error}", self.config.name)),
        }
    }
}

/// Whether `text` is `[a-z][a-z0-9_]*`.
fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The parameter names `{name}` in `argument` refers to. Braces around
/// anything else are literal text.
fn placeholders(argument: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = argument;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_identifier(&after[..close]) => {
                found.push(&after[..close]);
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    found
}

/// `argument` with each placeholder replaced by `value(name)`, in one pass,
/// so a value that itself contains `{name}` is never expanded again.
fn substitute<'v>(argument: &str, value: impl Fn(&str) -> &'v str) -> String {
    let mut result = String::with_capacity(argument.len());
    let mut rest = argument;
    while let Some(open) = rest.find('{') {
        result.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if is_identifier(&after[..close]) => {
                result.push_str(value(&after[..close]));
                rest = &after[close + 1..];
            }
            _ => {
                result.push('{');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::WorkingTreeRepository;
    use crate::tools::AgentIgnorePolicy;
    use koteli_core::repository::WorkspaceRepository;

    fn config(args: &[&str], parameters: &[(&str, &str)]) -> CommandToolConfig {
        CommandToolConfig {
            name: "echo_args".into(),
            description: "Print each argument on its own line.".into(),
            program: "sh".into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            parameters: parameters
                .iter()
                .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
                .collect(),
            timeout_secs: None,
            destructive: None,
        }
    }

    /// A host command tool over a working tree.
    fn host_tool(
        config: CommandToolConfig,
    ) -> (tempfile::TempDir, Arc<WorkspaceRepository>, CommandTool) {
        let root = tempfile::tempdir().unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let executor = Arc::new(WorkspaceExecutor::untrusted_host(workspace.clone(), policy));
        (root, workspace, CommandTool::new(config, executor))
    }

    fn rejection(tools: &[CommandToolConfig]) -> String {
        validate_command_tools(tools, &["bash", "read_file"])
            .err()
            .unwrap_or_default()
    }

    #[test]
    fn placeholders_substitute_once_and_leave_other_braces_alone() {
        assert_eq!(placeholders("--to={unit}{x}"), ["unit", "x"]);
        assert!(placeholders("{} {Unit} {1a} {").is_empty());
        let value = |name: &str| if name == "a" { "{b}" } else { "B" };
        assert_eq!(substitute("<{a}|{b}|{}|{Up}>", value), "<{b}|B|{}|{Up}>");
    }

    #[test]
    fn a_valid_tool_passes_and_each_mistake_is_named() {
        let valid = config(
            &["-c", "echo $1", "x", "--to={unit}"],
            &[("unit", "Target unit")],
        );
        assert_eq!(
            validate_command_tools(std::slice::from_ref(&valid), &["bash"]),
            Ok(())
        );

        type Change = fn(&mut CommandToolConfig);
        let cases: [(Change, &str); 11] = [
            (|t| t.name = "Echo".into(), "a name is"),
            (|t| t.name = "x".repeat(49), "a name is"),
            (|t| t.name = "bash".into(), "built-in"),
            (|t| t.description = " ".into(), "description"),
            (|t| t.program = "/bin/sh".into(), "bare program"),
            (|t| t.program = String::new(), "bare program"),
            (|t| t.timeout_secs = Some(0), "greater than zero"),
            (|t| t.timeout_secs = Some(121), "at most 120"),
            (
                |t| t.args.push("{nope}".into()),
                "names no declared parameter",
            ),
            (|t| t.args.push("/etc/passwd".into()), "absolute or parent"),
            (
                |t| {
                    t.parameters.insert("spare".into(), "unused".into());
                },
                "never used",
            ),
        ];
        for (change, expected) in cases {
            let mut tool = valid.clone();
            change(&mut tool);
            let reason = rejection(&[tool]);
            assert!(reason.contains(expected), "{expected}: {reason}");
        }
        assert!(rejection(&[valid.clone(), valid]).contains("declared twice"));
        assert!(
            toml::from_str::<CommandToolConfig>(
                "name = \"t\"\ndescription = \"d\"\nprogram = \"p\"\nshell = true"
            )
            .is_err()
        );
    }

    #[test]
    fn the_definition_lists_each_parameter_as_a_required_string() {
        let (_root, _workspace, tool) =
            host_tool(config(&["{a}", "{b}"], &[("a", "First"), ("b", "Second")]));
        let def = tool.def();
        assert_eq!(def.name, "echo_args");
        assert!(def.is_destructive, "destructive unless declared otherwise");
        assert_eq!(def.input_schema["required"], json!(["a", "b"]));
        assert_eq!(def.input_schema["properties"]["a"]["type"], "string");
        assert!(tool.requires_confirmation(&json!({})));

        let mut quiet = config(&["{a}"], &[("a", "First")]);
        quiet.destructive = Some(false);
        let (_root, _workspace, quiet) = host_tool(quiet);
        assert!(!quiet.def().is_destructive);
        assert!(!quiet.requires_confirmation(&json!({})));
        assert!(!quiet.requires_confirmation(&json!({ "a": "README.md" })));
        assert!(
            quiet.requires_confirmation(&json!({ "a": ".env" })),
            "a value naming a hidden path asks (ADR-0025 Decision 6)"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn values_reach_the_program_as_single_arguments_without_a_shell() {
        let (root, _workspace, tool) = host_tool(config(
            &[
                "-c",
                "printf '[%s]\\n' \"$@\"",
                "argv0",
                "{text}",
                "--unit={unit}",
            ],
            &[("text", "Any text"), ("unit", "A unit")],
        ));

        let result = tool
            .call(json!({ "text": "$(touch pwned) a;b `id`", "unit": "kg" }))
            .await;

        let ToolResult::Text(output) = result else {
            panic!("expected output: {result:?}");
        };
        assert!(output.starts_with("exit code: 0"), "{output}");
        assert!(
            output.contains("[$(touch pwned) a;b `id`]\n[--unit=kg]"),
            "{output}"
        );
        assert!(!root.path().join("pwned").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn files_it_writes_are_staged_and_nonzero_exits_are_output() {
        use koteli_core::repository::Repository;

        let (root, workspace, tool) = host_tool(config(
            &[
                "-c",
                "printf '%s' \"$1\" > out.txt; exit 4",
                "argv0",
                "{text}",
            ],
            &[("text", "Text to save")],
        ));

        let result = tool.call(json!({ "text": "saved" })).await;

        let ToolResult::Text(output) = result else {
            panic!("expected output: {result:?}");
        };
        assert!(output.starts_with("exit code: 4"), "{output}");
        assert_eq!(
            workspace
                .read_file(std::path::Path::new("out.txt"))
                .await
                .unwrap(),
            b"saved"
        );
        assert!(!root.path().join("out.txt").exists(), "staged, not written");
    }

    #[tokio::test]
    async fn refuses_unsafe_or_missing_values_before_running() {
        let (root, _workspace, tool) = host_tool(config(
            &["-c", "touch ran", "argv0", "{text}"],
            &[("text", "Any text")],
        ));
        let cases = [
            (json!({}), "missing 'text'"),
            (json!({ "text": 3 }), "must be a string"),
            (
                json!({ "text": "--output=/tmp/x" }),
                "must not start with '-'",
            ),
            (json!({ "text": "@args.txt" }), "must not start with '-'"),
            (json!({ "text": "../secret" }), "absolute or parent"),
            (json!({ "text": "/etc/passwd" }), "absolute or parent"),
            (json!({ "text": "a\u{0}b" }), "NUL"),
            (json!({ "text": "x".repeat(MAX_VALUE_CHARS + 1) }), "exceed"),
        ];
        for (args, expected) in cases {
            let ToolResult::Error(error) = tool.call(args).await else {
                panic!("expected a refusal for {expected}");
            };
            assert!(error.contains(expected), "{expected}: {error}");
        }
        assert!(!root.path().join("ran").exists());
    }

    /// Each value the policy refuses is recorded as `command_value` with the
    /// tool and parameter and the failed check, never the value; a malformed
    /// call and an accepted value record nothing.
    #[tokio::test]
    async fn a_refused_value_is_recorded_without_the_value() {
        use koteli_core::audit::DecisionRecorder;
        use koteli_core::event::{EventBus, EventCursor};
        use koteli_shared::event::Event;

        let bus = Arc::new(EventBus::new());
        let root = tempfile::tempdir().unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let executor = Arc::new(
            WorkspaceExecutor::untrusted_host(workspace, policy)
                .with_recorder(DecisionRecorder::new(bus.clone()).for_session("conv-1")),
        );
        let tool = CommandTool::new(
            config(&["-c", "true", "argv0", "{text}"], &[("text", "Any text")]),
            executor,
        );
        let secret = "sk-not-a-real-key";
        let cases = [
            (format!("--{secret}"), "the value starts with '-'"),
            (format!("@{secret}"), "the value starts with '@'"),
            (
                format!("../{secret}"),
                "the value names an absolute or parent path",
            ),
            (format!("{secret}\u{0}"), "the value contains NUL"),
            (
                format!("{secret}{}", "x".repeat(MAX_VALUE_CHARS)),
                "the value exceeds the length limit",
            ),
        ];
        for (value, _) in &cases {
            let result = tool.call(json!({ "text": value })).await;
            assert!(matches!(result, ToolResult::Error(_)), "{result:?}");
        }
        tool.call(json!({})).await;
        tool.call(json!({ "text": 3 })).await;
        tool.call(json!({ "text": "fine" })).await;

        let records = bus.replay(EventCursor::new(0)).await.unwrap().records;
        let decisions: Vec<_> = records
            .iter()
            .filter_map(|record| match &record.event {
                Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect();
        let reasons: Vec<_> = decisions.iter().map(|d| d.reason.as_str()).collect();
        let expected: Vec<_> = cases.iter().map(|(_, reason)| *reason).collect();
        assert_eq!(reasons, expected);
        for decision in &decisions {
            assert_eq!(decision.point, DecisionPoint::CommandValue);
            assert_eq!(decision.outcome, DecisionOutcome::Denied);
            assert_eq!(decision.by, DecidedBy::Policy);
            assert_eq!(decision.action, DecisionAction::Run);
            assert_eq!(decision.subject, "echo_args.text");
            assert_eq!(decision.session.as_deref(), Some("conv-1"));
            let wire = serde_json::to_string(decision).unwrap();
            assert!(!wire.contains(secret), "{wire}");
        }
    }
}
