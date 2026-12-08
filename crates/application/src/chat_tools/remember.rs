//! The `remember` contract (I-093 S2, ADR-0019): its definition and
//! arguments. Running it needs the daemon's memory files, so execution
//! lives in `daemon::chat::remember`.

use koteli_core::tool::ToolDef;
use serde_json::Value;

use crate::taught_memory::Scope;

/// Name the model calls the memory by.
pub const REMEMBER_TOOL: &str = "remember";

/// Definition of `remember`, identical wherever it is offered.
pub fn definition() -> ToolDef {
    ToolDef {
        name: REMEMBER_TOOL.into(),
        description: "Keep one line the user wants remembered in later sessions: a preference, \
            a correction, or a decision they state for later (\"remember …\", \"from now on …\", \
            \"always …\"). Use scope `user` when they speak of all their projects, `project` \
            otherwise. Later sessions and task workers are given what is kept. Never keep a \
            password, key, or token. You cannot remove an item: when the user asks you to \
            forget one, tell them to use `/memory` or edit the file."
            .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "scope": {
                    "type": "string",
                    "enum": ["user", "project"],
                    "description": "`user` for every project, `project` for this one."
                },
                "text": {
                    "type": "string",
                    "description": "The item, in one line of at most 500 characters."
                }
            },
            "required": ["scope", "text"]
        }),
        // WHY confirmed as a write: it changes a file every later session
        // reads, and a file a turn read could ask for it (ADR-0019).
        is_destructive: true,
    }
}

/// Validated arguments of one `remember` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RememberArgs {
    pub scope: Scope,
    pub text: String,
}

impl RememberArgs {
    /// Validate model-supplied arguments; the text's own limits are the
    /// store's, so a call and a file edit meet the same ones.
    pub(crate) fn parse(args: &Value) -> Result<Self, String> {
        let scope = match args.get("scope") {
            Some(Value::String(raw)) => Scope::parse(raw)?,
            _ => {
                return Err(
                    "`scope` must be `user` or `project`, as a string: nothing was kept".into(),
                );
            }
        };
        let text = match args.get("text") {
            Some(Value::String(text)) => text.clone(),
            _ => return Err("`text` must be a string: nothing was kept".into()),
        };
        Ok(Self { scope, text })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_scope_and_a_text_are_read_and_anything_else_is_refused() {
        assert_eq!(
            RememberArgs::parse(&json!({"scope": "user", "text": "use tabs"})),
            Ok(RememberArgs {
                scope: Scope::User,
                text: "use tabs".into()
            })
        );
        for args in [
            json!({"scope": "team", "text": "x"}),
            json!({"text": "x"}),
            json!({"scope": 1, "text": "x"}),
            json!({"scope": "project"}),
            json!({"scope": "project", "text": ["x"]}),
        ] {
            let refused = RememberArgs::parse(&args).unwrap_err();
            assert!(refused.contains("nothing was kept"), "{args}: {refused}");
        }
    }

    #[test]
    fn it_is_confirmed_as_a_write() {
        assert!(definition().is_destructive);
        assert_eq!(definition().name, REMEMBER_TOOL);
    }
}
