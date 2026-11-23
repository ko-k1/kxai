//! The typed shape of everything the daemon asks a human (ADR-0015
//! Decision 6).
//!
//! WHY derived from `ConfirmRequest`, not published beside it: one prompt
//! keeps one cursor, and an attachment gets it in the shape it decodes (an
//! older client the `ConfirmRequest` it always got).

use koteli_core::human_question::ASK_HUMAN_TOOL;
use koteli_protocol::{ChatAgentEvent, PromptAnswer, PromptKind};

use super::coding_task::GATE_CONFIRMATION;

/// The [`ChatAgentEvent::Prompt`] for a `ConfirmRequest` of `name`.
///
/// The merge gate's id is `merge_unverified-<task>`, a worker question's
/// `ask_human-<task>-<n>`; anything else is a tool's call id.
pub(super) fn typed_prompt(id: &str, name: &str, details: &str) -> ChatAgentEvent {
    let (kind, title, answers, accepts_text) = if name == GATE_CONFIRMATION {
        let task_id = id
            .strip_prefix(GATE_CONFIRMATION)
            .and_then(|rest| rest.strip_prefix('-'))
            .unwrap_or_default()
            .to_owned();
        (
            PromptKind::MergeGate { task_id },
            "Merge a change that was not fully verified?".to_owned(),
            vec![PromptAnswer::AllowOnce, PromptAnswer::Deny],
            // WHY no text: the gate merges or refuses; nobody reads a reply.
            false,
        )
    } else if name == ASK_HUMAN_TOOL {
        let task_id = id
            .strip_prefix(ASK_HUMAN_TOOL)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.rsplit_once('-'))
            .map(|(task, _)| task.to_owned())
            .unwrap_or_default();
        (
            PromptKind::WorkerQuestion { task_id },
            "A worker asks a question".to_owned(),
            vec![PromptAnswer::AllowOnce, PromptAnswer::Deny],
            true,
        )
    } else {
        (
            PromptKind::ToolPermission {
                tool: name.to_owned(),
            },
            format!("Allow {name}?"),
            vec![
                PromptAnswer::AllowOnce,
                PromptAnswer::AllowSession,
                PromptAnswer::AllowDir,
                PromptAnswer::Deny,
            ],
            // A message instead of a result: "use a different path".
            true,
        )
    };
    ChatAgentEvent::Prompt {
        id: id.to_owned(),
        kind,
        title,
        details: details.to_owned(),
        answers,
        accepts_text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of what each prompt offers.
    #[test]
    fn each_prompt_offers_the_answers_that_apply() {
        let cases = [
            (
                "call-7",
                "write_file",
                PromptKind::ToolPermission {
                    tool: "write_file".into(),
                },
                4,
                true,
            ),
            (
                "merge_unverified-task-01a2",
                GATE_CONFIRMATION,
                PromptKind::MergeGate {
                    task_id: "task-01a2".into(),
                },
                2,
                false,
            ),
            (
                "ask_human-task-01a2-ff-3",
                ASK_HUMAN_TOOL,
                PromptKind::WorkerQuestion {
                    task_id: "task-01a2-ff".into(),
                },
                2,
                true,
            ),
        ];
        for (id, name, expected_kind, answer_count, expected_text) in cases {
            let ChatAgentEvent::Prompt {
                id: prompt_id,
                kind,
                answers,
                accepts_text,
                details,
                ..
            } = typed_prompt(id, name, "the details")
            else {
                panic!("not a prompt");
            };
            assert_eq!(prompt_id, id);
            assert_eq!(kind, expected_kind, "{name}");
            assert_eq!(answers.len(), answer_count, "{name}");
            assert_eq!(
                answers.last(),
                Some(&PromptAnswer::Deny),
                "{name}: deny is offered"
            );
            assert_eq!(accepts_text, expected_text, "{name}");
            assert_eq!(details, "the details");
        }
    }
}
