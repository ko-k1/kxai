use koteli_protocol::{ChatAgentEvent, ChatConfirmationAction};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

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

pub(super) fn format_retry_delay(delay_ms: u64) -> String {
    if delay_ms.is_multiple_of(1000) {
        format!("{}s", delay_ms / 1000)
    } else {
        format!("{delay_ms}ms")
    }
}

pub(super) async fn render_chat_event(
    event: ChatAgentEvent,
    streamed_reasoning: &mut String,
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
                if args_str.len() > 200 {
                    println!("{}...", &args_str[..200]);
                } else {
                    println!("{args_str}");
                }
            }
        }
        ChatAgentEvent::ToolSuccess { output, .. } => {
            println!("\x1b[32m✓ {output}\x1b[0m");
        }
        ChatAgentEvent::ToolError { error, .. } => {
            println!("\x1b[31m✗ {error}\x1b[0m");
        }
        ChatAgentEvent::ConfirmRequest { id, details, .. } => {
            print!("\x1b[33m{details} [Y/n] \x1b[0m");
            tokio::io::stdout().flush().await?;
            let mut answer = String::new();
            tokio::io::BufReader::new(tokio::io::stdin())
                .read_line(&mut answer)
                .await?;
            return Ok(Some(ConfirmationAnswer {
                confirmation_id: id,
                action: confirmation_action(&answer),
            }));
        }
        ChatAgentEvent::TokenUsage { .. } => {}
        ChatAgentEvent::LlmCallCompleted(_) => {}
        ChatAgentEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => eprintln!("warning: context at {percent}% ({estimated_tokens} estimated tokens)"),
        ChatAgentEvent::Done => {}
        ChatAgentEvent::Error(error) => {
            return Err(CliError::OperationFailed(format!(
                "chat turn failed: {error}"
            )));
        }
    }
    Ok(None)
}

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
    use super::*;

    #[test]
    fn retry_delays_render_as_seconds_or_milliseconds() {
        assert_eq!(format_retry_delay(2000), "2s");
        assert_eq!(format_retry_delay(0), "0s");
        assert_eq!(format_retry_delay(250), "250ms");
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
}
