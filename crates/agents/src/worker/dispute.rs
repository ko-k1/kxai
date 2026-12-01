//! `dispute_review`: an implementer answers a review finding it holds wrong.
//!
//! Roadmap 4.2 (ADR-0013, AO7): the factory offers this tool to the worker
//! of a high-risk task, the only kind the independent review judges. The
//! tool only files the dispute; the next review weighs it, and the system
//! decides what it counts for (`koteli_core::dispute`).

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::dispute::{Dispute, DisputeLedger};
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_shared::task::Task;
use serde_json::{Value, json};
use tracing::info;

/// Files a dispute of one unmet review finding for the task's next review.
pub struct DisputeReview {
    task: Task,
    ledger: Arc<DisputeLedger>,
}

impl DisputeReview {
    /// The tool of the agent running `task`; `ledger` is the one its
    /// review reads.
    pub fn new(task: Task, ledger: Arc<DisputeLedger>) -> Self {
        Self { task, ledger }
    }
}

fn text(args: &Value, name: &str) -> Result<String, String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("missing '{name}' argument"))
}

fn dispute_of(args: &Value) -> Result<Dispute, String> {
    Ok(Dispute {
        criterion: text(args, "criterion")?,
        file: text(args, "file")?,
        quote: text(args, "quote")?,
        claim: text(args, "claim")?,
    })
}

#[async_trait]
impl Tool for DisputeReview {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "dispute_review".into(),
            description: "Dispute a review finding that says your change does not meet an \
                acceptance criterion, when you are sure it does. Quote the line of your changed \
                file that meets it, exactly. The next review sees your dispute; if the reviewer \
                still disagrees, both sides are recorded and the change is not sent back for \
                that criterion (a human decides on a high-risk change). Each criterion can be \
                disputed once; fix the code instead when the finding is right."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "criterion": { "type": "string", "description": "The criterion as the review failure names it" },
                    "file": { "type": "string", "description": "Relative path of the changed file" },
                    "quote": { "type": "string", "description": "One line copied exactly from that file after your change" },
                    "claim": { "type": "string", "description": "One sentence: why that line meets the criterion" }
                },
                "required": ["criterion", "file", "quote", "claim"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let dispute = match dispute_of(&args) {
            Ok(dispute) => dispute,
            Err(reason) => return ToolResult::Error(reason),
        };
        if !self.task.can_write_path(Path::new(&dispute.file)) {
            return ToolResult::Error(format!(
                "dispute_review refused: {} is not a file this task changes",
                dispute.file
            ));
        }
        match self.ledger.submit(self.task.id, dispute) {
            Ok(criterion) => {
                info!(task = %self.task.id, %criterion, "implementer disputes a review finding");
                ToolResult::Text(format!(
                    "Dispute of {criterion:?} filed. Finish your change; the next review weighs \
                     it only if your quote is a line of the changed file."
                ))
            }
            Err(error) => ToolResult::Error(format!("dispute_review refused: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, TaskBudget, TaskState, ToolPermissions,
    };

    use super::*;

    const CRITERION: &str = "a session older than an hour is rejected";

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/auth/session.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions {
                write: true,
                ..ToolPermissions::default()
            },
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn args(file: &str) -> Value {
        json!({
            "criterion": CRITERION,
            "file": file,
            "quote": "pub const TTL: u64 = 3600;",
            "claim": "3600 seconds is an hour",
        })
    }

    #[tokio::test]
    async fn a_dispute_is_filed_only_against_a_finding_on_a_file_of_the_task() {
        let ledger = Arc::new(DisputeLedger::new(8));
        let task = task();
        let tool = DisputeReview::new(task.clone(), ledger.clone());

        let ToolResult::Error(nothing) = tool.call(args("src/auth/session.rs")).await else {
            panic!("no review found anything unmet yet");
        };
        assert!(nothing.contains("nothing to dispute"), "{nothing}");

        ledger.record_unmet(task.id, vec![CRITERION.into()]);
        let ToolResult::Error(outside) = tool.call(args("src/main.rs")).await else {
            panic!("a file outside the task is refused");
        };
        assert!(
            outside.contains("not a file this task changes"),
            "{outside}"
        );
        let ToolResult::Error(missing) = tool.call(json!({ "criterion": CRITERION })).await else {
            panic!("every argument is required");
        };
        assert_eq!(missing, "missing 'file' argument");

        assert!(matches!(
            tool.call(args("src/auth/session.rs")).await,
            ToolResult::Text(_)
        ));
        assert_eq!(ledger.take(task.id).len(), 1);
    }
}
