//! `skill` for a daemon turn: a skill's instructions, or a file in its
//! folder, from the skills found when the turn started (I-095 S2,
//! ADR-0020).

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::tool::{ChatMessage, Tool, ToolCall, ToolConcurrency, ToolDef, ToolResult};
use koteli_core::tool_loop::tool_result_message;
use koteli_shared::context::ContextTrust;
use serde_json::Value;

use crate::chat_tools::skill::{self, SkillArgs};
use crate::skills::{Skill, SkillScope, Skills};

/// The `skill` tool of one turn.
pub(super) struct SkillTool {
    skills: Arc<Skills>,
}

impl SkillTool {
    pub(super) fn new(skills: Arc<Skills>) -> Self {
        Self { skills }
    }

    fn named(&self, args: &Value) -> Option<&Skill> {
        let args = SkillArgs::parse(args).ok()?;
        self.skills.offered_named(&args.name)
    }
}

#[async_trait]
impl Tool for SkillTool {
    fn def(&self) -> ToolDef {
        skill::definition()
    }

    fn concurrency(&self) -> ToolConcurrency {
        // WHY shared: it only reads, so two calls cannot change what the
        // other sees.
        ToolConcurrency::Shared
    }

    async fn call(&self, args: Value) -> ToolResult {
        let args = match SkillArgs::parse(&args) {
            Ok(args) => args,
            Err(reason) => return ToolResult::Error(reason),
        };
        let Some(found) = self.skills.offered_named(&args.name).cloned() else {
            let names: Vec<&str> = self
                .skills
                .offered()
                .map(|skill| skill.name.as_str())
                .collect();
            return ToolResult::Error(format!(
                "no skill named `{}`; the skills are: {}",
                args.name,
                names.join(", ")
            ));
        };
        // WHY blocking: it reads the skill's files.
        let loaded = tokio::task::spawn_blocking(move || match &args.file {
            None => found.instructions().map(|body| {
                format!(
                    "Skill `{}` ({}), from {}:\n\n{body}",
                    found.name,
                    found.scope.as_str(),
                    found.folder.display()
                )
            }),
            Some(file) => found
                .file(file)
                .map(|text| format!("File `{file}` of skill `{}`:\n\n{text}", found.name)),
        })
        .await;
        match loaded {
            Ok(Ok(text)) => ToolResult::Text(text),
            Ok(Err(reason)) => ToolResult::Error(reason),
            Err(error) => ToolResult::Error(format!("the skill was not read: {error}")),
        }
    }

    /// A user's skill comes back as the user's own instruction, and a
    /// project's as untrusted data, each labelled with the skill (D26).
    fn result_message(&self, call: &ToolCall, result: &ToolResult) -> ChatMessage {
        let mut message = ChatMessage::tool(&call.id, tool_result_message(result));
        if let (ToolResult::Text(_), Some(found)) = (result, self.named(&call.args)) {
            message.source = Some(found.source());
            if found.scope == SkillScope::User {
                message.trust = ContextTrust::UserInstruction;
            }
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::skills::SkillFolders;

    fn write(folder: &Path, name: &str, front_extra: &str) {
        let dir = folder.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: the {name} skill{front_extra}\n---\nDo {name}.\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), format!("notes of {name}\n")).unwrap();
    }

    /// A tool over a user skill `release`, a project skill `add-command`,
    /// and a project skill `manual` kept to the user's command.
    fn tool() -> (TempDir, SkillTool) {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let project = temp.path().join("repo");
        std::fs::create_dir_all(home.join(".koteli")).unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        write(&home.join(".agents/skills"), "release", "");
        write(&project.join(".agents/skills"), "add-command", "");
        write(
            &project.join(".agents/skills"),
            "manual",
            "\ndisable-model-invocation: true",
        );
        let skills = SkillFolders::new(&home.join(".koteli"), &project).find();
        (temp, SkillTool::new(Arc::new(skills)))
    }

    fn call(args: Value) -> ToolCall {
        ToolCall {
            id: "call-1".into(),
            name: skill::SKILL_TOOL.into(),
            args,
        }
    }

    async fn run(tool: &SkillTool, args: Value) -> (ToolResult, ChatMessage) {
        let result = tool.call(args.clone()).await;
        let message = tool.result_message(&call(args), &result);
        (result, message)
    }

    #[tokio::test]
    async fn a_users_skill_returns_as_the_users_instruction() {
        let (_temp, tool) = tool();

        let (result, message) = run(&tool, json!({"name": "release"})).await;

        let ToolResult::Text(text) = result else {
            panic!("{result:?}")
        };
        assert!(text.starts_with("Skill `release` (user), from "), "{text}");
        assert!(text.ends_with("\n\nDo release.\n"), "{text}");
        assert_eq!(message.trust, ContextTrust::UserInstruction);
        assert_eq!(message.source.as_deref(), Some("skill:user:release"));
        assert_eq!(message.tool_call_id.as_deref(), Some("call-1"));
    }

    #[tokio::test]
    async fn a_projects_skill_and_its_files_return_as_untrusted_data() {
        let (_temp, tool) = tool();

        let (_, message) = run(&tool, json!({"name": "add-command"})).await;
        assert_eq!(message.trust, ContextTrust::UntrustedData);
        assert_eq!(message.source.as_deref(), Some("skill:project:add-command"));
        assert!(message.content.contains("Do add-command."));

        let (result, message) =
            run(&tool, json!({"name": "add-command", "file": "notes.md"})).await;
        assert!(
            matches!(&result, ToolResult::Text(text) if text == "File `notes.md` of skill `add-command`:\n\nnotes of add-command\n"),
            "{result:?}"
        );
        assert_eq!(message.source.as_deref(), Some("skill:project:add-command"));
    }

    #[tokio::test]
    async fn an_unknown_name_or_a_skill_kept_to_the_user_is_refused_as_plain_tool_output() {
        let (_temp, tool) = tool();

        for name in ["missing", "manual"] {
            let (result, message) = run(&tool, json!({"name": name})).await;
            let ToolResult::Error(reason) = result else {
                panic!("{name}: {result:?}")
            };
            assert_eq!(
                reason,
                format!("no skill named `{name}`; the skills are: release, add-command")
            );
            assert_eq!(
                (message.trust, message.source.as_deref()),
                (ContextTrust::UntrustedData, Some("tool_result"))
            );
        }
        let (result, message) = run(&tool, json!({"name": "release", "file": "../../x"})).await;
        assert!(
            matches!(&result, ToolResult::Error(reason) if reason.contains("`..`")),
            "{result:?}"
        );
        assert_eq!(
            message.trust,
            ContextTrust::UntrustedData,
            "a refused file of a user's skill is not the user's"
        );
    }
}
