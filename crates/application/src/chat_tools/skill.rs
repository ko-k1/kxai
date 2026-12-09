//! The `skill` contract (I-095 S2, ADR-0020): its definition and arguments.
//! Running it needs the turn's skills, so execution lives in
//! `daemon::chat::skill`.

use koteli_core::tool::ToolDef;
use serde_json::Value;

/// Name the model calls the skills by.
pub const SKILL_TOOL: &str = "skill";

/// Definition of `skill`, identical wherever it is offered.
///
/// WHY the guidance lives here: the catalog carries a project's text as
/// data, so what to do with a skill is said by the tool, which is the
/// system's.
pub fn definition() -> ToolDef {
    ToolDef {
        name: SKILL_TOOL.into(),
        description: "Load a skill: instructions for a particular kind of task, listed under \
            Skills with when each applies. When the task matches a skill's description, call \
            this with its name before doing the task, then follow what it returns. With `file`, \
            read a file in the skill's folder that its instructions name, such as \
            `references/formats.md`. A skill grants no permission: a command it names is \
            confirmed and a write follows your permissions, as always."
            .into(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "The skill's name, as the Skills list gives it."
                },
                "file": {
                    "type": "string",
                    "description": "Optional: a file in the skill's folder, relative to it, \
                        instead of its instructions."
                }
            },
            "required": ["name"]
        }),
        // WHY not confirmed: it only reads the skill's own folder.
        is_destructive: false,
    }
}

/// Validated arguments of one `skill` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkillArgs {
    pub name: String,
    pub file: Option<String>,
}

impl SkillArgs {
    pub(crate) fn parse(args: &Value) -> Result<Self, String> {
        let name = match args.get("name") {
            Some(Value::String(name)) if !name.trim().is_empty() => name.trim().to_owned(),
            _ => return Err("`name` must be a skill's name, as a string".into()),
        };
        let file = match args.get("file") {
            None | Some(Value::Null) => None,
            Some(Value::String(file)) if file.trim().is_empty() => None,
            Some(Value::String(file)) => Some(file.trim().to_owned()),
            Some(_) => return Err("`file` must be a path, as a string".into()),
        };
        Ok(Self { name, file })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_name_and_an_optional_file_are_read_and_anything_else_is_refused() {
        assert_eq!(
            SkillArgs::parse(&json!({"name": " release "})),
            Ok(SkillArgs {
                name: "release".into(),
                file: None
            })
        );
        assert_eq!(
            SkillArgs::parse(&json!({"name": "release", "file": "notes.md"})),
            Ok(SkillArgs {
                name: "release".into(),
                file: Some("notes.md".into())
            })
        );
        assert_eq!(
            SkillArgs::parse(&json!({"name": "release", "file": ""})),
            Ok(SkillArgs {
                name: "release".into(),
                file: None
            })
        );
        for args in [
            json!({}),
            json!({"name": ""}),
            json!({"name": 3}),
            json!({"name": "x", "file": ["a"]}),
        ] {
            assert!(SkillArgs::parse(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn it_reads_and_is_not_confirmed() {
        assert!(!definition().is_destructive);
        assert_eq!(definition().name, SKILL_TOOL);
    }
}
