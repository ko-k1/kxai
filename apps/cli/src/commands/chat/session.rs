use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatMessage, ChatSessionDelta,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::error::CliResult;
use crate::gateway::{ChatAgentGateway, ChatGateway, StatusGateway};

use super::render::{render_banner, render_chat_event};

/// Deltas buffered between the daemon's turn and the terminal.
///
/// WHY: bounded so a slow terminal — or a user staring at a confirmation
/// prompt — applies backpressure to the daemon instead of growing a queue.
const DELTA_CHANNEL_CAPACITY: usize = 64;

/// WHY: the REPL owns input scheduling and conversation history while the
/// daemon owns the agent loop and every tool it runs. Closing the CLI mid-turn
/// therefore cannot abandon a half-applied workspace change.
pub(super) async fn run_chat_session(
    gateway: &mut (impl ChatGateway + StatusGateway + ChatAgentGateway),
    root: &str,
    allow_destructive: bool,
    system_prompt: Option<String>,
) -> CliResult<()> {
    let provider_name = super::prepare_chat(gateway).await?;

    render_banner(&provider_name);

    // One id for the whole REPL so the daemon can resolve and cancel the turn
    // this process is watching. A pid is unique among live processes, which is
    // exactly the window in which a conversation is addressable.
    let conversation_id = format!("koteli-cli-{}", std::process::id());
    // The daemon turn is stateless, so the full conversation travels with each
    // request; the agent's own tool messages stay daemon-side.
    let mut history: Vec<ChatMessage> = Vec::new();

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

        history.push(ChatMessage::user(input));

        let started = gateway
            .start_agent_turn(ChatAgentStartParams {
                conversation_id: conversation_id.clone(),
                root: root.to_string(),
                messages: history.clone(),
                profile: None,
                system_prompt: system_prompt.clone(),
                allow_destructive,
            })
            .await?;

        let reply = stream_turn(&*gateway, &started.session_id, started.next_cursor).await?;
        history.push(ChatMessage::assistant(reply));
        println!();
    }

    Ok(())
}

/// Render one daemon turn, answering confirmations by id, and return the
/// assistant text so the next turn can carry it.
async fn stream_turn(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    cursor: u64,
) -> CliResult<String> {
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach_session(session_id, cursor, tx);
    let render = render_deltas(gateway, session_id, &mut rx);

    let (attached, rendered) = tokio::join!(attach, render);
    attached?;
    rendered
}

async fn render_deltas(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    deltas: &mut mpsc::Receiver<ChatSessionDelta>,
) -> CliResult<String> {
    let mut reply = String::new();
    let mut streamed_reasoning = String::new();
    let mut failure = None;

    while let Some(delta) = deltas.recv().await {
        // Text-only deltas belong to the plain completion path; an agent turn
        // carries each step in `event`.
        let Some(event) = delta.event else { continue };
        // Keep draining after a failure: the attached stream blocks on a full
        // channel, and the turn must be allowed to finish before we report.
        if failure.is_some() {
            continue;
        }
        if let ChatAgentEvent::Token { text } = event.as_ref() {
            reply.push_str(text);
        }
        match render_chat_event(*event, &mut streamed_reasoning).await {
            Ok(None) => {}
            Ok(Some(answer)) => {
                if let Err(error) = gateway
                    .confirm_agent_tool(ChatAgentConfirmParams {
                        session_id: session_id.to_owned(),
                        confirmation_id: answer.confirmation_id,
                        action: answer.action,
                    })
                    .await
                {
                    failure = Some(error);
                }
            }
            Err(error) => failure = Some(error),
        }
    }

    match failure {
        Some(error) => Err(error),
        None => Ok(reply),
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::{
        ChatAgentConfirmResult, ChatFailure, ChatSessionStartResult, ChatSessionStatus,
    };

    use super::*;

    /// Stands in for the daemon so the REPL's rendering can be driven from a
    /// channel; turns are started elsewhere, so only confirmations are recorded.
    struct RecordingGateway;

    #[async_trait]
    impl ChatAgentGateway for RecordingGateway {
        async fn start_agent_turn(
            &self,
            _params: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            Ok(ChatSessionStartResult {
                session_id: "session".into(),
                next_cursor: 0,
                status: ChatSessionStatus::Running,
            })
        }

        async fn attach_session(
            &self,
            _session_id: &str,
            _cursor: u64,
            _deltas: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            Ok(())
        }

        async fn confirm_agent_tool(
            &self,
            _params: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            Ok(ChatAgentConfirmResult { delivered: true })
        }
    }

    fn delta(cursor: u64, event: ChatAgentEvent) -> ChatSessionDelta {
        ChatSessionDelta {
            session_id: "session".into(),
            cursor,
            reasoning: String::new(),
            content: String::new(),
            retry: None,
            event: Some(Box::new(event)),
        }
    }

    fn token(cursor: u64, text: &str) -> ChatSessionDelta {
        delta(
            cursor,
            ChatAgentEvent::Token {
                text: text.to_owned(),
            },
        )
    }

    #[tokio::test]
    async fn token_events_accumulate_into_the_assistant_reply() {
        let (tx, mut rx) = mpsc::channel(8);
        tx.send(token(0, "hello ")).await.unwrap();
        tx.send(delta(1, ChatAgentEvent::TokenUsage { tokens: 3 }))
            .await
            .unwrap();
        tx.send(token(2, "world")).await.unwrap();
        tx.send(delta(3, ChatAgentEvent::Done)).await.unwrap();
        drop(tx);

        let reply = render_deltas(&RecordingGateway, "session", &mut rx)
            .await
            .expect("a completed turn renders without error");

        // Only assistant text carries forward; steps stay daemon-side.
        assert_eq!(reply, "hello world");
    }

    #[tokio::test]
    async fn a_text_only_delta_is_ignored_by_an_agent_turn() {
        let (tx, mut rx) = mpsc::channel(4);
        tx.send(ChatSessionDelta {
            session_id: "session".into(),
            cursor: 0,
            reasoning: String::new(),
            content: "from the plain completion path".into(),
            retry: None,
            event: None,
        })
        .await
        .unwrap();
        drop(tx);

        let reply = render_deltas(&RecordingGateway, "session", &mut rx)
            .await
            .unwrap();

        assert_eq!(reply, "");
    }

    #[tokio::test]
    async fn a_failed_turn_reports_the_error_after_draining_every_delta() {
        let (tx, mut rx) = mpsc::channel(2);
        let producer = tokio::spawn(async move {
            tx.send(delta(
                0,
                ChatAgentEvent::Error(ChatFailure::invalid("provider refused")),
            ))
            .await
            .unwrap();
            // More deltas than the channel holds: a renderer that stopped
            // receiving here would block this send forever.
            for cursor in 1..=6 {
                tx.send(token(cursor, "ignored")).await.unwrap();
            }
        });

        let error = render_deltas(&RecordingGateway, "session", &mut rx)
            .await
            .expect_err("an error event must fail the turn");

        producer.await.expect("every delta must be drained");
        assert_eq!(error.exit_status(), 5);
    }
}
