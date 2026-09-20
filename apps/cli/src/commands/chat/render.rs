use koteli_core::chat::ChatEvent;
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

pub(super) fn format_retry_delay(delay_ms: u64) -> String {
    if delay_ms.is_multiple_of(1000) {
        format!("{}s", delay_ms / 1000)
    } else {
        format!("{delay_ms}ms")
    }
}

pub(super) async fn render_chat_event(
    event: ChatEvent,
    streamed_reasoning: &mut String,
) -> CliResult<()> {
    match event {
        ChatEvent::Retry(status) => {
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
        ChatEvent::Token(text) => {
            print!("{text}");
            tokio::io::stdout().flush().await?;
        }
        ChatEvent::ThoughtDelta(text) => {
            streamed_reasoning.push_str(&text);
            print!("{text}");
            tokio::io::stdout().flush().await?;
        }
        ChatEvent::ThoughtCompleted { text, .. } => {
            print!(
                "{}",
                text.strip_prefix(streamed_reasoning.as_str())
                    .unwrap_or(&text)
            );
            streamed_reasoning.clear();
            tokio::io::stdout().flush().await?;
        }
        ChatEvent::ToolCallMade { name, args, .. } => {
            println!("\n\x1b[33m[tool: {name}]\x1b[0m");
            if let Ok(args_str) = serde_json::to_string_pretty(&args) {
                if args_str.len() > 200 {
                    println!("{}...", &args_str[..200]);
                } else {
                    println!("{args_str}");
                }
            }
        }
        ChatEvent::ToolSuccess { output, .. } => {
            println!("\x1b[32m✓ {output}\x1b[0m");
        }
        ChatEvent::ToolError { error, .. } => {
            println!("\x1b[31m✗ {error}\x1b[0m");
        }
        ChatEvent::ConfirmRequest {
            details, response, ..
        } => {
            print!("\x1b[33m{details} [Y/n] \x1b[0m");
            tokio::io::stdout().flush().await?;
            let mut answer = String::new();
            tokio::io::BufReader::new(tokio::io::stdin())
                .read_line(&mut answer)
                .await?;
            let action = match answer.trim().to_lowercase().as_str() {
                "y" | "yes" => koteli_core::chat::ConfirmationAction::AllowOnce,
                _ => koteli_core::chat::ConfirmationAction::Deny,
            };
            response.send(action).map_err(|_| {
                CliError::OperationFailed("chat confirmation request expired".into())
            })?;
        }
        ChatEvent::TokenUsage(_) => {}
        ChatEvent::LlmCallCompleted(_) => {}
        ChatEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => eprintln!("warning: context at {percent}% ({estimated_tokens} estimated tokens)"),
        ChatEvent::Done => {}
        ChatEvent::Error(error) => {
            return Err(CliError::OperationFailed(format!(
                "chat turn failed: {error}"
            )));
        }
    }
    Ok(())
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
}
