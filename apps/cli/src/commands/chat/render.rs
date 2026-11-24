use koteli_protocol::{ChatAgentEvent, ChatConfirmationAction, PromptKind};
use koteli_shared::context::truncate_chars;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt};

use crate::error::{CliError, CliResult};

/// WHY: the REPL loop owns input/turn scheduling while this module owns
/// per-event terminal rendering; retry delays and confirmation prompts change
/// for UX reasons, turn scheduling changes for protocol reasons.
pub(super) fn render_banner(provider_name: &str) {
    println!("╭─ koteli chat ─────────────────────────────────╮");
    println!("│  /exit to quit   Ctrl+C to interrupt         │");
    println!(
        "│  provider: {}                                ",
        provider_name
    );
    println!("╰──────────────────────────────────────────────╯");
}

/// A decision the daemon is still holding open, addressed by `confirmation_id`.
///
/// WHY: the reply channel lives in the daemon beside the paused tool call, so
/// rendering cannot answer directly. Returning the answer keeps this module
/// free of the gateway, and keeps the REPL the only place that talks to it.
pub(super) struct ConfirmationAnswer {
    pub(super) confirmation_id: String,
    pub(super) action: ChatConfirmationAction,
}

/// Longest tool-argument preview shown inline, in characters.
const TOOL_ARGS_PREVIEW_CHARS: usize = 200;

pub(crate) fn format_retry_delay(delay_ms: u64) -> String {
    if delay_ms.is_multiple_of(1000) {
        format!("{}s", delay_ms / 1000)
    } else {
        format!("{delay_ms}ms")
    }
}

/// Where a confirmation answer is read from: the REPL's stdin reader, or the
/// lines a resumed chat's stdin task forwards.
///
/// WHY a trait: a resumed chat watches the daemon while it waits for input,
/// and `read_line` cannot be cancelled inside `select!` without losing a
/// partial line, so its stdin is read by a task of its own.
#[async_trait::async_trait]
pub(crate) trait AnswerInput: Send {
    /// One line; empty when the input is closed.
    async fn read_answer(&mut self) -> std::io::Result<String>;
}

#[async_trait::async_trait]
impl<R: AsyncBufRead + Unpin + Send> AnswerInput for R {
    async fn read_answer(&mut self) -> std::io::Result<String> {
        let mut answer = String::new();
        self.read_line(&mut answer).await?;
        Ok(answer)
    }
}

/// Lines forwarded from stdin by a task (see [`AnswerInput`]).
pub(crate) struct ForwardedLines(pub(crate) tokio::sync::mpsc::Receiver<String>);

#[async_trait::async_trait]
impl AnswerInput for ForwardedLines {
    async fn read_answer(&mut self) -> std::io::Result<String> {
        Ok(self.0.recv().await.unwrap_or_default())
    }
}

/// How another client's message is shown: who sent it, then its text.
pub(super) fn user_message_line(
    by_client: &str,
    messages: &[koteli_protocol::ChatMessage],
) -> String {
    let text = messages
        .iter()
        .map(|message| message.content.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    format!("\x1b[36m[{by_client}] > {text}\x1b[0m")
}

/// How a prompt settled outside this terminal is shown.
pub(super) fn prompt_resolved_line(
    name: &str,
    answer: Option<&ChatConfirmationAction>,
    by_client: Option<&str>,
) -> String {
    let decision = answer.map(|answer| match answer {
        ChatConfirmationAction::AllowOnce
        | ChatConfirmationAction::AllowSession
        | ChatConfirmationAction::AllowDir => koteli_protocol::PromptDecision::Allowed,
        ChatConfirmationAction::AskAgent { .. } => koteli_protocol::PromptDecision::Answered,
        ChatConfirmationAction::Deny => koteli_protocol::PromptDecision::Denied,
    });
    // WHY the shared sentence: every client words a settled prompt alike.
    format!(
        "\x1b[2m· {}\x1b[0m",
        koteli_protocol::prompt_settled_text(name, decision, by_client)
    )
}

/// What to type after a typed prompt.
pub(crate) fn prompt_hint(kind: &PromptKind) -> &'static str {
    match kind {
        PromptKind::WorkerQuestion { .. } => "[type an answer; Enter alone declines]",
        PromptKind::MergeGate { .. } => "[y/N]",
        PromptKind::ToolPermission { .. } => "[y/N, or a message for the agent]",
    }
}

/// The answer a line typed after a typed prompt gives.
///
/// WHY anything but yes denies a call or a merge: they gate a write, so an
/// ambiguous answer must not authorize it. A worker's question takes the
/// text as its answer; only a blank line declines it.
pub(crate) fn prompt_answer(kind: &PromptKind, line: &str) -> ChatConfirmationAction {
    let text = line.trim();
    let yes = matches!(text.to_lowercase().as_str(), "y" | "yes");
    let no = matches!(text.to_lowercase().as_str(), "" | "n" | "no");
    match kind {
        PromptKind::WorkerQuestion { .. } if text.is_empty() => ChatConfirmationAction::Deny,
        PromptKind::WorkerQuestion { .. } => ChatConfirmationAction::AskAgent {
            message: text.to_owned(),
        },
        PromptKind::MergeGate { .. } if yes => ChatConfirmationAction::AllowOnce,
        PromptKind::MergeGate { .. } => ChatConfirmationAction::Deny,
        PromptKind::ToolPermission { .. } if yes => ChatConfirmationAction::AllowOnce,
        PromptKind::ToolPermission { .. } if no => ChatConfirmationAction::Deny,
        PromptKind::ToolPermission { .. } => ChatConfirmationAction::AskAgent {
            message: text.to_owned(),
        },
    }
}

/// Render one agent step, reading a confirmation answer from `input` when the
/// step asks for one.
///
/// `input` is the REPL's own reader: a second reader over the same stdin would
/// buffer lines the other never sees.
pub(super) async fn render_chat_event(
    event: ChatAgentEvent,
    streamed_reasoning: &mut String,
    input: &mut impl AnswerInput,
) -> CliResult<Option<ConfirmationAnswer>> {
    match event {
        ChatAgentEvent::Retry(status) => {
            if status.reset_partial {
                eprintln!("\n[discarded partial output]");
                streamed_reasoning.clear();
            }
            let delay = format_retry_delay(status.delay_ms);
            eprintln!(
                "retrying {}/{} in {delay} · {}",
                status.attempt, status.max_attempts, status.message
            );
        }
        ChatAgentEvent::Token { text } => {
            print!("{text}");
            tokio::io::stdout().flush().await?;
        }
        ChatAgentEvent::ThoughtDelta { text } => {
            streamed_reasoning.push_str(&text);
            print!("{text}");
            tokio::io::stdout().flush().await?;
        }
        ChatAgentEvent::ThoughtCompleted { text, .. } => {
            print!(
                "{}",
                text.strip_prefix(streamed_reasoning.as_str())
                    .unwrap_or(&text)
            );
            streamed_reasoning.clear();
            tokio::io::stdout().flush().await?;
        }
        ChatAgentEvent::ToolCallMade { name, args, .. } => {
            println!("\n\x1b[33m[tool: {name}]\x1b[0m");
            if let Ok(args_str) = serde_json::to_string_pretty(&args) {
                println!("{}", truncate_chars(&args_str, TOOL_ARGS_PREVIEW_CHARS));
            }
        }
        ChatAgentEvent::ToolSuccess { output, .. } => {
            println!("\x1b[32m✓ {output}\x1b[0m");
        }
        ChatAgentEvent::ToolError { error, .. } => {
            println!("\x1b[31m✗ {error}\x1b[0m");
        }
        ChatAgentEvent::ToolProgress { task_id, text, .. } => {
            let line = crate::output::format::progress_line(&task_id, &text);
            println!("  \x1b[2m… {line}\x1b[0m");
        }
        // The live block is a TUI design; the CLI prints the final output.
        ChatAgentEvent::ToolOutput { .. } => {}
        ChatAgentEvent::ConfirmRequest { id, details, .. } => {
            print!("\x1b[33m{details} {CONFIRMATION_HINT} \x1b[0m");
            tokio::io::stdout().flush().await?;
            let answer = input.read_answer().await?;
            return Ok(Some(ConfirmationAnswer {
                confirmation_id: id,
                action: confirmation_action(&answer),
            }));
        }
        ChatAgentEvent::Prompt {
            id,
            kind,
            title,
            details,
            ..
        } => {
            println!("\n\x1b[33m{title}\x1b[0m");
            print!("\x1b[33m{details} {} \x1b[0m", prompt_hint(&kind));
            tokio::io::stdout().flush().await?;
            let answer = input.read_answer().await?;
            return Ok(Some(ConfirmationAnswer {
                confirmation_id: id,
                action: prompt_answer(&kind, &answer),
            }));
        }
        ChatAgentEvent::TokenUsage { .. } => {}
        ChatAgentEvent::LlmCallCompleted(_) => {}
        ChatAgentEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => eprintln!("warning: context at {percent}% ({estimated_tokens} estimated tokens)"),
        // History is the REPL's concern, not the terminal's.
        ChatAgentEvent::Transcript { .. } => {}
        ChatAgentEvent::Done => {}
        // WHY not here: whether to show them depends on whose turn and whose
        // answer it was, which the REPL knows (`session.rs`).
        ChatAgentEvent::UserMessage { .. } | ChatAgentEvent::PromptResolved { .. } => {}
        ChatAgentEvent::Error(error) => {
            return Err(CliError::OperationFailed(format!(
                "chat turn failed: {error}"
            )));
        }
    }
    Ok(None)
}

/// Answer hint shown after a confirmation request. The capital letter marks
/// the default a blank answer takes, which [`confirmation_action`] makes deny.
const CONFIRMATION_HINT: &str = "[y/N]";

/// Anything but an explicit yes denies the call.
///
/// WHY: the prompt gates a destructive tool, so an ambiguous answer — a stray
/// newline, a closed stdin, a typo — must not authorize a write.
fn confirmation_action(answer: &str) -> ChatConfirmationAction {
    match answer.trim().to_lowercase().as_str() {
        "y" | "yes" => ChatConfirmationAction::AllowOnce,
        _ => ChatConfirmationAction::Deny,
    }
}

#[cfg(test)]
mod tests {
    /// The table of what a typed line answers (ADR-0015, I-045 S5).
    #[test]
    fn a_typed_line_answers_each_kind_of_prompt() {
        use koteli_protocol::PromptKind;
        let question = PromptKind::WorkerQuestion {
            task_id: "t".into(),
        };
        let gate = PromptKind::MergeGate {
            task_id: "t".into(),
        };
        let tool = PromptKind::ToolPermission {
            tool: "bash".into(),
        };
        let text = |message: &str| ChatConfirmationAction::AskAgent {
            message: message.into(),
        };
        let cases = [
            (&question, "use seconds\n", text("use seconds")),
            (&question, "y", text("y")),
            (&question, "  \n", ChatConfirmationAction::Deny),
            (&gate, "yes", ChatConfirmationAction::AllowOnce),
            (&gate, "merge it", ChatConfirmationAction::Deny),
            (&gate, "", ChatConfirmationAction::Deny),
            (&tool, "Y", ChatConfirmationAction::AllowOnce),
            (&tool, "n", ChatConfirmationAction::Deny),
            (&tool, "", ChatConfirmationAction::Deny),
            (&tool, "use a temp dir", text("use a temp dir")),
        ];
        for (kind, line, expected) in cases {
            assert_eq!(prompt_answer(kind, line), expected, "{kind:?} {line:?}");
        }
    }

    use super::*;

    #[test]
    fn retry_delays_render_as_seconds_or_milliseconds() {
        assert_eq!(format_retry_delay(2000), "2s");
        assert_eq!(format_retry_delay(0), "0s");
        assert_eq!(format_retry_delay(250), "250ms");
    }

    #[test]
    fn previews_cut_on_character_boundaries() {
        // Three bytes per character: a byte-offset cut at 200 lands mid-char.
        let japanese = "あ".repeat(TOOL_ARGS_PREVIEW_CHARS + 50);

        let shown = truncate_chars(&japanese, TOOL_ARGS_PREVIEW_CHARS);

        assert_eq!(
            shown,
            format!("{}...", "あ".repeat(TOOL_ARGS_PREVIEW_CHARS))
        );
        assert_eq!(truncate_chars("short", TOOL_ARGS_PREVIEW_CHARS), "short");
        let exact = "x".repeat(TOOL_ARGS_PREVIEW_CHARS);
        assert_eq!(truncate_chars(&exact, TOOL_ARGS_PREVIEW_CHARS), exact);
    }

    #[tokio::test]
    async fn delegation_progress_renders_without_prompting() {
        use koteli_shared::id::TaskId;

        let mut input: &[u8] = b"";
        let answer = render_chat_event(
            ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "worker thinking".into(),
                call_id: None,
            },
            &mut String::new(),
            &mut input,
        )
        .await
        .unwrap();

        assert!(
            answer.is_none(),
            "progress is display-only, never a question"
        );
        assert_eq!(input, b"", "rendering consumes no input");
    }

    #[tokio::test]
    async fn a_confirm_request_reads_its_answer_from_the_given_input() {
        let request = || ChatAgentEvent::ConfirmRequest {
            id: "c1".into(),
            name: "write_file".into(),
            details: "notes.txt".into(),
        };

        let mut yes: &[u8] = b"y\nleft for the next prompt\n";
        let allowed = render_chat_event(request(), &mut String::new(), &mut yes)
            .await
            .unwrap()
            .expect("a confirm request must produce an answer");
        let mut closed: &[u8] = b"";
        let denied = render_chat_event(request(), &mut String::new(), &mut closed)
            .await
            .unwrap()
            .expect("a closed input still answers");

        assert_eq!(allowed.confirmation_id, "c1");
        assert_eq!(allowed.action, ChatConfirmationAction::AllowOnce);
        // Exactly one line consumed: the rest belongs to the REPL.
        assert_eq!(yes, b"left for the next prompt\n");
        assert_eq!(denied.action, ChatConfirmationAction::Deny);
    }

    #[test]
    fn only_an_explicit_yes_authorizes_a_destructive_tool() {
        for allowed in ["y", "yes", "Y\n", " YES \r\n"] {
            assert_eq!(
                confirmation_action(allowed),
                ChatConfirmationAction::AllowOnce,
                "{allowed:?} must allow"
            );
        }
        for denied in ["", "\n", "n", "no", "sure", "ye"] {
            assert_eq!(
                confirmation_action(denied),
                ChatConfirmationAction::Deny,
                "{denied:?} must deny"
            );
        }
    }

    #[test]
    fn hint_advertises_the_default_a_blank_answer_takes() {
        assert_eq!(confirmation_action(""), ChatConfirmationAction::Deny);
        assert!(
            CONFIRMATION_HINT.contains('N'),
            "deny must be the marked default"
        );
        assert!(
            !CONFIRMATION_HINT.contains('Y'),
            "allow must not look like the default"
        );
    }
}
