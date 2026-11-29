//! `world_why`: the chat agent asks the world why a definition, file, or
//! task is the way it is (I-079 S3, design decision 4).
//!
//! WHY a tool, not a compiled section: the answer is asked for, so a turn
//! that never asks pays nothing. Its result reaches the model as untrusted
//! data, as every tool result does: labels quote task descriptions and a
//! human's words.

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolConcurrency, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::daemon::TaskService;
use crate::world::WorldService;

/// The tool's name.
pub(crate) const WORLD_WHY_TOOL: &str = "world_why";

/// Read-only: it walks what the world keeps and changes nothing.
pub(crate) struct WorldWhy {
    world: WorldService,
    tasks: TaskService,
}

impl WorldWhy {
    pub(crate) fn new(world: WorldService, tasks: TaskService) -> Self {
        Self { world, tasks }
    }
}

#[async_trait]
impl Tool for WorldWhy {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            name: WORLD_WHY_TOOL.into(),
            description: "Explain why a definition, file, or task is the way it is, from what \
                koteli recorded: the world versions that changed it, the task, chat turn, or \
                outside edit that made each, their checks and retries, the assumptions they \
                invalidated, a human's interruptions, and a task's parent. Use it when the user \
                asks why something changed or how it came to be."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "A definition as <path>::<name>, a project-relative path, or a task id"
                    },
                    "depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": koteli_core::causal_query::MAX_DEPTH,
                        "default": koteli_core::causal_query::DEFAULT_DEPTH
                    }
                },
                "required": ["target"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(target) = args
            .get("target")
            .and_then(Value::as_str)
            .filter(|target| !target.trim().is_empty())
        else {
            return ToolResult::Error("missing 'target' argument".into());
        };
        let depth = args
            .get("depth")
            .and_then(Value::as_u64)
            .and_then(|depth| usize::try_from(depth).ok());
        let facts = match self.tasks.facts().await {
            Ok(facts) => facts,
            Err(error) => return ToolResult::Error(format!("tasks could not be read: {error}")),
        };
        match self.world.why(target, depth, &facts).await {
            Ok(answer) => ToolResult::Text(tree(&answer)),
            Err(error) => ToolResult::Error(error.to_string()),
        }
    }
}

/// The answer as an indented tree, as `koteli-cli world why` prints it.
pub(crate) fn tree(answer: &koteli_protocol::WorldWhyResult) -> String {
    let mut lines = vec![format!("Why {}:", answer.target)];
    if answer.nodes.len() <= 1 {
        lines.push("  (no recorded cause)".into());
    }
    for node in answer.nodes.iter().skip(1) {
        lines.push(format!(
            "{}{} {}",
            "  ".repeat(node.depth),
            node.via.as_deref().unwrap_or(""),
            node.label
        ));
    }
    lines.extend(answer.cut.iter().map(|line| format!("  … {line}")));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_reads_as_the_cli_tree() {
        let node = |label: &str, depth: usize, via: Option<&str>| koteli_protocol::WorldWhyNode {
            id: label.into(),
            kind: "task".into(),
            label: label.into(),
            depth,
            via: via.map(Into::into),
        };
        let answer = koteli_protocol::WorldWhyResult {
            target: "src/a.rs".into(),
            nodes: vec![
                node("src/a.rs", 0, None),
                node("world v2", 1, Some("changed_in")),
                node("attempt 1: paused by a human", 2, Some("interrupted_by")),
            ],
            edges: Vec::new(),
            cut: vec!["2 older versions of src/a.rs".into()],
        };
        assert_eq!(
            tree(&answer),
            "Why src/a.rs:\n  changed_in world v2\n    interrupted_by attempt 1: paused by a human\n  … 2 older versions of src/a.rs"
        );
        let empty = koteli_protocol::WorldWhyResult {
            target: "x".into(),
            nodes: vec![node("x", 0, None)],
            ..Default::default()
        };
        assert_eq!(tree(&empty), "Why x:\n  (no recorded cause)");
    }
}
