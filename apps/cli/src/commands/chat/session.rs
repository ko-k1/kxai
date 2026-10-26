use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatMessage, ChatSessionDelta,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt};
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
    // The daemon turn is stateless, so the conversation travels with each
    // request and comes back, tool traffic included, as the turn's transcript.
    let mut history: Vec<ChatMessage> = Vec::new();

    // The only reader over stdin: confirmation answers are read through it
    // too, so neither side buffers a line the other needed.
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

        let turn = vec![ChatMessage::user(input)];

        let started = gateway
            .start_agent_turn(ChatAgentStartParams {
                conversation_id: conversation_id.clone(),
                root: root.to_string(),
                history: history.clone(),
                messages: turn.clone(),
                retry: None,
                previous_manifest: None,
                profile: None,
                system_prompt: system_prompt.clone(),
                allow_destructive,
            })
            .await?;

        let outcome = stream_turn(
            &*gateway,
            &started.session_id,
            started.next_cursor,
            &mut reader,
        )
        .await?;
        history = outcome.into_history(history.into_iter().chain(turn).collect());
        println!();
    }

    Ok(())
}

/// What one daemon turn left behind for the REPL.
#[derive(Debug)]
struct TurnOutcome {
    /// The daemon's whole conversation after the turn, when it sent one.
    transcript: Option<Vec<ChatMessage>>,
    /// Streamed assistant text, kept only for when no transcript arrives.
    reply: String,
}

impl TurnOutcome {
    /// The history to send with the next turn, given the history sent with
    /// this one.
    ///
    /// WHY: the transcript is authoritative — it holds the tool calls and
    /// results that streamed text cannot reconstruct. Falling back to the text
    /// keeps the conversation going against a daemon that omits it.
    fn into_history(self, sent: Vec<ChatMessage>) -> Vec<ChatMessage> {
        match self.transcript {
            Some(messages) => messages,
            None => sent
                .into_iter()
                .chain(std::iter::once(ChatMessage::assistant(self.reply)))
                .collect(),
        }
    }
}

/// Render one daemon turn, answering confirmations by id.
async fn stream_turn(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    cursor: u64,
    input: &mut (impl AsyncBufRead + Unpin),
) -> CliResult<TurnOutcome> {
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach_session(session_id, cursor, tx);
    let render = render_deltas(gateway, session_id, &mut rx, input);

    let (attached, rendered) = tokio::join!(attach, render);
    attached?;
    rendered
}

async fn render_deltas(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    deltas: &mut mpsc::Receiver<ChatSessionDelta>,
    input: &mut (impl AsyncBufRead + Unpin),
) -> CliResult<TurnOutcome> {
    let mut reply = String::new();
    let mut transcript = None;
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
        let event = match *event {
            // A failed turn's transcript is irrelevant here: the failure
            // ends the REPL through the attach result.
            ChatAgentEvent::Transcript { messages, .. } => {
                transcript = Some(messages);
                continue;
            }
            other => other,
        };
        if let ChatAgentEvent::Token { text } = &event {
            reply.push_str(text);
        }
        match render_chat_event(event, &mut streamed_reasoning, input).await {
            Ok(None) => {}
            Ok(Some(answer)) => {
                let confirmed = gateway
                    .confirm_agent_tool(ChatAgentConfirmParams {
                        session_id: session_id.to_owned(),
                        confirmation_id: answer.confirmation_id,
                        action: answer.action,
                    })
                    .await;
                match confirmed {
                    // The daemon denies a question nobody answered in time, so
                    // say so rather than let the user think the tool ran.
                    Ok(result) if !result.delivered => eprintln!(
                        "confirmation arrived after the daemon stopped waiting; the tool was denied"
                    ),
                    Ok(_) => {}
                    Err(error) => failure = Some(error),
                }
            }
            Err(error) => failure = Some(error),
        }
    }

    match failure {
        Some(error) => Err(error),
        None => Ok(TurnOutcome { transcript, reply }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_protocol::{
        ChatAgentConfirmResult, ChatConfirmationAction, ChatFailure, ChatRole,
        ChatSessionStartResult, ChatSessionStatus,
    };

    use super::*;

    /// Stands in for the daemon so the REPL's rendering can be driven from a
    /// channel; it records every confirmation it is sent.
    struct RecordingGateway {
        confirmations: Mutex<Vec<ChatAgentConfirmParams>>,
        delivered: bool,
    }

    impl RecordingGateway {
        fn new() -> Self {
            Self {
                confirmations: Mutex::new(Vec::new()),
                delivered: true,
            }
        }
    }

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
            params: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            self.confirmations.lock().unwrap().push(params);
            Ok(ChatAgentConfirmResult {
                delivered: self.delivered,
            })
        }

        async fn cancel_turn(&self, _conversation_id: &str) -> CliResult<()> {
            Ok(())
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

    /// Queue `deltas` and close the channel, as a finished turn would.
    async fn finished(deltas: Vec<ChatSessionDelta>) -> mpsc::Receiver<ChatSessionDelta> {
        let (tx, rx) = mpsc::channel(deltas.len().max(1));
        for delta in deltas {
            tx.send(delta).await.unwrap();
        }
        rx
    }

    fn no_input() -> &'static [u8] {
        b""
    }

    #[tokio::test]
    async fn a_transcript_replaces_the_history_sent_with_the_turn() {
        let mut tool_result = ChatMessage::assistant("fn main() {}");
        tool_result.role = ChatRole::Tool;
        tool_result.tool_call_id = Some("t1".into());
        let transcript = vec![
            ChatMessage::user("read it"),
            ChatMessage::assistant("Let me read the file."),
            tool_result,
            ChatMessage::assistant("It is empty."),
        ];
        let mut rx = finished(vec![
            token(0, "Let me read the file."),
            token(1, "It is empty."),
            delta(2, ChatAgentEvent::Done),
            delta(
                3,
                ChatAgentEvent::Transcript {
                    messages: transcript.clone(),
                    failed_turn: None,
                },
            ),
        ])
        .await;

        let outcome = render_deltas(
            &RecordingGateway::new(),
            "session",
            &mut rx,
            &mut no_input(),
        )
        .await
        .expect("a completed turn renders without error");
        let history = outcome.into_history(vec![ChatMessage::user("read it")]);

        // Not the streamed text fused into one reply: the tool result survives.
        assert_eq!(history, transcript);
    }

    #[tokio::test]
    async fn without_a_transcript_the_streamed_reply_is_appended() {
        let mut rx = finished(vec![
            token(0, "hello "),
            delta(1, ChatAgentEvent::TokenUsage { tokens: 3 }),
            token(2, "world"),
            delta(3, ChatAgentEvent::Done),
        ])
        .await;

        let outcome = render_deltas(
            &RecordingGateway::new(),
            "session",
            &mut rx,
            &mut no_input(),
        )
        .await
        .unwrap();
        let history = outcome.into_history(vec![ChatMessage::user("hi")]);

        assert_eq!(
            history,
            [
                ChatMessage::user("hi"),
                ChatMessage::assistant("hello world")
            ]
        );
    }

    #[tokio::test]
    async fn a_confirm_request_is_answered_by_id_through_the_gateway() {
        let gateway = RecordingGateway::new();
        let mut rx = finished(vec![delta(
            0,
            ChatAgentEvent::ConfirmRequest {
                id: "c7".into(),
                name: "write_file".into(),
                details: "notes.txt".into(),
            },
        )])
        .await;
        let mut input: &[u8] = b"yes\n";

        render_deltas(&gateway, "session", &mut rx, &mut input)
            .await
            .unwrap();

        assert_eq!(
            *gateway.confirmations.lock().unwrap(),
            [ChatAgentConfirmParams {
                session_id: "session".into(),
                confirmation_id: "c7".into(),
                action: ChatConfirmationAction::AllowOnce,
            }]
        );
    }

    #[tokio::test]
    async fn a_late_confirmation_does_not_fail_the_turn() {
        let gateway = RecordingGateway {
            delivered: false,
            ..RecordingGateway::new()
        };
        let mut rx = finished(vec![
            delta(
                0,
                ChatAgentEvent::ConfirmRequest {
                    id: "c1".into(),
                    name: "write_file".into(),
                    details: "notes.txt".into(),
                },
            ),
            token(1, "I could not write it."),
        ])
        .await;
        let mut input: &[u8] = b"y\n";

        let outcome = render_deltas(&gateway, "session", &mut rx, &mut input)
            .await
            .expect("an expired question is the daemon's denial, not a CLI failure");

        assert_eq!(outcome.reply, "I could not write it.");
    }

    #[tokio::test]
    async fn a_text_only_delta_is_ignored_by_an_agent_turn() {
        let mut rx = finished(vec![ChatSessionDelta {
            session_id: "session".into(),
            cursor: 0,
            reasoning: String::new(),
            content: "from the plain completion path".into(),
            retry: None,
            event: None,
        }])
        .await;

        let outcome = render_deltas(
            &RecordingGateway::new(),
            "session",
            &mut rx,
            &mut no_input(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.reply, "");
        assert!(outcome.transcript.is_none());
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

        let error = render_deltas(
            &RecordingGateway::new(),
            "session",
            &mut rx,
            &mut no_input(),
        )
        .await
        .expect_err("an error event must fail the turn");

        producer.await.expect("every delta must be drained");
        assert_eq!(error.exit_status(), 5);
    }
}
