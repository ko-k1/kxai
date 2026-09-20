use koteli_core::chat::{ChatConfig, ConversationalAgent};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::error::{CliError, CliResult};
use crate::gateway::{ChatGateway, StatusGateway};

use super::render::{render_banner, render_chat_event};

/// WHY: the REPL loop owns input scheduling and turn lifetime while
/// `render` owns per-event terminal output; the agent lives for the whole
/// session so conversation history survives across turns.
pub(super) async fn run_chat_session(
    gateway: &mut (impl ChatGateway + StatusGateway),
    root: &str,
    allow_destructive: bool,
    system_prompt: Option<String>,
) -> CliResult<()> {
    let (backend, provider_name, tools) = super::prepare_chat(gateway, root).await?;

    let config = ChatConfig {
        allow_destructive,
        system_prompt: system_prompt.unwrap_or_else(|| ChatConfig::default().system_prompt),
        ..ChatConfig::default()
    };

    let mut agent = ConversationalAgent::with_runtime(backend, tools, config);

    render_banner(&provider_name);

    let stdin = tokio::io::stdin();
    let mut reader = tokio::io::BufReader::new(stdin);

    loop {
        print!("\n> ");
        tokio::io::stdout().flush().await?;

        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let input = line.trim().to_string();
        if input.is_empty() {
            continue;
        }

        match input.as_str() {
            "/exit" | "/quit" => break,
            "/help" => {
                println!("/exit    Exit chat");
                println!("/help   Show this message");
                continue;
            }
            _ => {}
        }

        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_EVENT_CHANNEL_CAPACITY);

        let process = agent.process_turn(input, tx);
        tokio::pin!(process);
        let mut streamed_reasoning = String::new();

        loop {
            tokio::select! {
                biased;
                result = &mut process => {
                    result.map_err(|error| {
                        CliError::OperationFailed(format!("chat turn failed: {error}"))
                    })?;
                    break;
                }
                event = rx.recv() => {
                    let Some(event) = event else { break };
                    render_chat_event(event, &mut streamed_reasoning).await?;
                }
            }
        }
        println!();
    }

    Ok(())
}
