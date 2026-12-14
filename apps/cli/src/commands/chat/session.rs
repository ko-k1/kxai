use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatAgentUndoParams, ChatMessage,
    ChatSessionDelta,
};
use std::io::IsTerminal;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::commands::skills::{CHAT_COMMANDS, SkillLine, classify};
use crate::error::{CliError, CliResult};
use crate::gateway::{
    ChatAgentGateway, ChatGateway, ExtensionGateway, McpGateway, SideQuestionGateway,
    SkillsGateway, StatusGateway, TaughtMemoryGateway,
};

use super::banner::{BannerInfo, print_banner};
use super::composer::{Composer, ComposerOutcome, SlashCommand};
use super::render::{AnswerInput, prompt_resolved_line, render_chat_event, user_message_line};
use super::transcript::{ChatView, SPIN_EVERY};

/// Deltas buffered between the daemon's turn and the terminal.
///
/// WHY: bounded so a slow terminal — or a user staring at a confirmation
/// prompt — applies backpressure to the daemon instead of growing a queue.
pub(super) const DELTA_CHANNEL_CAPACITY: usize = 64;

/// The commands the input box lists and completes as they are typed.
const COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/help",
        about: "show the commands",
    },
    SlashCommand {
        name: "/undo",
        about: "take back the last turn",
    },
    SlashCommand {
        name: "/thinking",
        about: "show the model's thinking in full, or fold it",
    },
    SlashCommand {
        name: "/skills",
        about: "list the skills; /<name> <request> runs one",
    },
    SlashCommand {
        name: "/mcp",
        about: "list the MCP servers; /mcp approve <name> runs a project's server",
    },
    SlashCommand {
        name: "/plugins",
        about: "list the extensions (Claude Code plugins) and what each adds",
    },
    SlashCommand {
        name: "/memory",
        about: "list what koteli was taught; /memory remove <n> removes one",
    },
    SlashCommand {
        name: "/btw",
        about: "ask aside; the answer is not added to this conversation",
    },
    SlashCommand {
        name: "/fork",
        about: "go on in a copy of this conversation; /fork <request> sends one there",
    },
    SlashCommand {
        name: "/exit",
        about: "leave the chat",
    },
];

/// The reply to `/skills` in either chat (I-095 S3).
pub(super) async fn skills_reply(gateway: &impl SkillsGateway) -> String {
    match gateway.skills().await {
        Ok(listing) => crate::commands::skills::render(&listing, CHAT_COMMANDS),
        Err(error) => format!("the skills could not be listed: {error}"),
    }
}

/// The reply to `/plugins` in either chat (I-097 S3).
pub(super) async fn plugins_reply(gateway: &impl ExtensionGateway) -> String {
    crate::commands::extension::chat_answer(gateway).await
}

/// The reply to a `/mcp` line in either chat (I-096 S3, I-097 S2); `None`
/// for a line that is not `/mcp`.
pub(super) async fn mcp_reply(gateway: &impl McpGateway, input: &str) -> Option<String> {
    crate::commands::mcp::chat_answer(gateway, input).await
}

/// Where the REPL reads the next message from.
enum Prompt {
    /// The gray input box, when stdin and stdout are both a terminal.
    Composer(Composer),
    /// A `> ` line, when either is piped: scripts and tests type whole lines.
    Line,
}

impl Prompt {
    fn for_this_terminal() -> Self {
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            Self::Composer(Composer::default())
        } else {
            Self::Line
        }
    }

    /// The next message, or `None` once the user leaves or input ends.
    async fn next(
        &mut self,
        reader: &mut (impl AsyncBufRead + Unpin),
    ) -> CliResult<Option<String>> {
        match self {
            Self::Line => {
                print!("\n> ");
                tokio::io::stdout().flush().await?;
                let mut line = String::new();
                if reader.read_line(&mut line).await? == 0 {
                    return Ok(None);
                }
                Ok(Some(line))
            }
            Self::Composer(composer) => {
                println!();
                // WHY off the runtime: the box blocks on the terminal until
                // the user sends, and the in-process runtime keeps working.
                let mut owned = std::mem::take(composer);
                let (owned, outcome) = tokio::task::spawn_blocking(move || {
                    let outcome = owned.read(COMMANDS);
                    (owned, outcome)
                })
                .await
                .map_err(|error| CliError::internal(anyhow::anyhow!(error)))?;
                *composer = owned;
                match outcome? {
                    ComposerOutcome::Submit(message) => Ok(Some(message)),
                    ComposerOutcome::Exit => Ok(None),
                }
            }
        }
    }
}

/// WHY: the REPL owns input scheduling and conversation history while the
/// daemon owns the agent loop and every tool it runs. Closing the CLI mid-turn
/// therefore cannot abandon a half-applied workspace change.
pub(super) async fn run_chat_session(
    gateway: &mut (
             impl ChatGateway
             + StatusGateway
             + ChatAgentGateway
             + TaughtMemoryGateway
             + SkillsGateway
             + McpGateway
             + ExtensionGateway
             + SideQuestionGateway
         ),
    root: &str,
    allow_destructive: bool,
    system_prompt: Option<String>,
) -> CliResult<()> {
    super::prepare_chat(gateway, |status| {
        print_banner(&BannerInfo::new_chat(status, root));
    })
    .await?;

    // One id for the whole REPL so the daemon can resolve and cancel the turn
    // this process is watching. A pid is unique among live processes, which is
    // exactly the window in which a conversation is addressable.
    let mut conversation_id = format!("koteli-cli-{}", std::process::id());
    // How many times `/fork` moved this chat to a copy (I-094).
    let mut forks = 0_u32;
    // The conversation a side question is asked about: the one this
    // runtime last stored a turn of. WHY not `conversation_id`: after a bare
    // `/fork` the copy is stored only once a turn runs in it, and until then
    // its source holds the same conversation (I-094 S5).
    let mut stored_id = conversation_id.clone();
    // The daemon turn is stateless, so the conversation travels with each
    // request and comes back, tool traffic included, as the turn's transcript.
    let mut history: Vec<ChatMessage> = Vec::new();
    // The turns `/undo` may take back, newest last.
    let mut turns: Vec<UndoableTurn> = Vec::new();

    // The only line reader over stdin: confirmation answers are read through
    // it too, so neither side buffers a line the other needed. The input box
    // reads keys only while it is open, between turns, when this reader is
    // not reading.
    let stdin = tokio::io::stdin();
    let mut reader = tokio::io::BufReader::new(stdin);
    let mut prompt = Prompt::for_this_terminal();
    let mut view = ChatView::for_this_terminal();
    let mut memory = super::memory::MemoryView::default();
    let mut side = super::btw::SidePanel::default();
    // WHY once: the line is a hint, shown on the session's first turn
    // (ADR-0023 decision 5).
    let mut first_turn = true;

    loop {
        let Some(line) = prompt.next(&mut reader).await? else {
            break;
        };
        let mut input = line.trim().to_string();
        if input.is_empty() {
            continue;
        }
        if let Some(prompt) = super::fork::fork_line(&input) {
            // WHY a new id over the same history: this chat's runtime keeps
            // no session to copy, and every turn carries its history, so the
            // next turn starts the copy and the conversation before it stays
            // as it was (ADR-0022 Decision 4).
            forks += 1;
            conversation_id = format!("koteli-cli-{}-fork-{forks}", std::process::id());
            turns.clear();
            side.close();
            println!("{}", super::fork::FORKED_IN_PROCESS);
            let Some(prompt) = prompt else { continue };
            input = prompt;
        }
        if let Some(question) = super::btw::btw_line(&input) {
            match question {
                // WHY asked here: this chat's runtime stores the
                // conversation only once a turn ran in it.
                Some(_) if history.is_empty() => {
                    println!("Nothing to ask about yet: send a message first.");
                }
                Some(question) => {
                    side.ask(&*gateway, &stored_id, question, &mut std::io::stdout())
                        .await;
                }
                None => println!("{}", super::btw::BTW_USAGE),
            }
            continue;
        }
        if let Some(reply) = memory.answer(&*gateway, &input).await {
            println!("{reply}");
            continue;
        }
        if input == "/skills" {
            println!("{}", skills_reply(&*gateway).await);
            continue;
        }
        if let Some(reply) = mcp_reply(&*gateway, &input).await {
            println!("{reply}");
            continue;
        }
        if input == "/plugins" {
            println!("{}", plugins_reply(&*gateway).await);
            continue;
        }

        match input.as_str() {
            "/exit" | "/quit" => break,
            "/help" => {
                println!("{}", super::render::help_text(false));
                continue;
            }
            "/undo" => {
                let line =
                    undo_last_turn(&*gateway, &conversation_id, &mut turns, &mut history).await;
                println!("{line}");
                continue;
            }
            "/thinking" => {
                view.toggle_thinking()?;
                continue;
            }
            _ => {}
        }

        // WHY the line as typed: the transcript shows what the user ran.
        let skill = match classify(&*gateway, &input).await {
            SkillLine::Message => None,
            SkillLine::Run(skill) => Some(skill),
            SkillLine::Answer(answer) => {
                println!("{answer}");
                continue;
            }
        };
        if std::mem::take(&mut first_turn)
            && let Some(line) = crate::commands::mcp::pending_line(&*gateway).await
        {
            println!("{line}");
        }
        let turn = vec![ChatMessage::user(input)];
        let history_len = history.len();
        // WHY: the session goes on, so a later side question starts afresh.
        side.close();

        let started = gateway
            .start_agent_turn(ChatAgentStartParams {
                skill: skill.clone(),
                conversation_id: conversation_id.clone(),
                root: root.to_string(),
                history: history.clone(),
                messages: turn.clone(),
                retry: None,
                previous_manifest: None,
                profile: None,
                model_profile: None,
                model: None,
                reasoning_effort: None,
                system_prompt: system_prompt.clone(),
                allow_destructive,
                interactive_input: false,
                unattended: None,
            })
            .await;
        // WHY the chat goes on: a skill the daemon has not got is a typo to
        // correct, not a reason to leave.
        let started = match started {
            Err(error) if skill.is_some() => {
                println!("{error}");
                continue;
            }
            started => started?,
        };

        stored_id = conversation_id.clone();
        let outcome = stream_turn(
            &*gateway,
            &started.session_id,
            started.next_cursor,
            &mut reader,
            &mut view,
        )
        .await?;
        history = outcome.into_history(history.into_iter().chain(turn).collect());
        turns.push(UndoableTurn {
            session_id: started.session_id,
            history_len,
        });
    }

    Ok(())
}

/// A turn `/undo` can take back: its daemon session, and how long the
/// history was before it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UndoableTurn {
    session_id: String,
    history_len: usize,
}

/// `/undo`: the daemon restores the last turn's files first, and only then
/// does the turn leave `history`, so a refused undo changes nothing. The
/// line to print.
async fn undo_last_turn(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    turns: &mut Vec<UndoableTurn>,
    history: &mut Vec<ChatMessage>,
) -> String {
    let Some(turn) = turns.last() else {
        return "Nothing to undo.".into();
    };
    let params = ChatAgentUndoParams {
        conversation_id: conversation_id.to_owned(),
        session_id: turn.session_id.clone(),
    };
    let result = match gateway.undo_agent_turn(params).await {
        Ok(result) => result,
        Err(error) => return format!("Undo refused ({error}); nothing was undone."),
    };
    history.truncate(turn.history_len);
    turns.pop();
    super::render::undo_line(&result)
}

/// The line a shared-stream event prints, if any: another client's opening
/// message (never this terminal's own), and a prompt settled by someone
/// other than this terminal.
fn shared_event_line(
    event: &ChatAgentEvent,
    own_turn: bool,
    answered: &std::collections::HashSet<String>,
) -> Option<String> {
    match event {
        ChatAgentEvent::UserMessage {
            messages,
            by_client,
        } if !own_turn => Some(user_message_line(by_client, messages)),
        ChatAgentEvent::PromptResolved {
            id,
            name,
            answer,
            by_client,
        } if !answered.contains(id) => Some(prompt_resolved_line(
            name,
            answer.as_ref(),
            by_client.as_deref(),
        )),
        _ => None,
    }
}

/// What one daemon turn left behind for the REPL.
#[derive(Debug)]
pub(super) struct TurnOutcome {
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
async fn stream_turn<W: std::io::Write>(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    cursor: u64,
    input: &mut impl AnswerInput,
    view: &mut ChatView<W>,
) -> CliResult<TurnOutcome> {
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach(session_id, cursor, &[], tx);
    let render = render_deltas(gateway, session_id, &mut rx, input, view, true);

    let (attached, rendered) = tokio::join!(attach, render);
    attached?;
    rendered
}

/// Render one turn's deltas. `own_turn` is whether this terminal sent the
/// turn: another client's opening message is shown, its own is not.
pub(super) async fn render_deltas<W: std::io::Write>(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    deltas: &mut mpsc::Receiver<ChatSessionDelta>,
    input: &mut impl AnswerInput,
    view: &mut ChatView<W>,
    own_turn: bool,
) -> CliResult<TurnOutcome> {
    // The prompts this terminal's answer settled: their resolution needs
    // no line, the user just gave it.
    let mut answered = std::collections::HashSet::new();
    let mut reply = String::new();
    let mut transcript = None;
    let mut failure = None;
    view.begin_turn(own_turn);
    let mut spin = tokio::time::interval(SPIN_EVERY);
    spin.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let delta = tokio::select! {
            delta = deltas.recv() => match delta {
                Some(delta) => delta,
                None => break,
            },
            // WHY ignored: a spinner that cannot draw must not stop the
            // turn from draining.
            _ = spin.tick(), if view.spinning() => {
                let _ = view.spin();
                continue;
            }
        };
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
            shared @ (ChatAgentEvent::UserMessage { .. }
            | ChatAgentEvent::PromptResolved { .. }) => {
                if let Some(line) = shared_event_line(&shared, own_turn, &answered)
                    && let Err(error) = view.note(&line)
                {
                    failure = Some(error.into());
                }
                continue;
            }
            other => other,
        };
        if let ChatAgentEvent::Token { text } = &event {
            reply.push_str(text);
        }
        match render_chat_event(event, view, input).await {
            Ok(None) => {}
            Ok(Some(answer)) => {
                let confirmation_id = answer.confirmation_id.clone();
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
                    // WHY not "denied": another client may have answered
                    // first, either way.
                    Ok(result) if !result.delivered => {
                        let _ = view.warn(
                            "your answer arrived after the prompt was settled; it was not used",
                        );
                    }
                    Ok(_) => {
                        answered.insert(confirmation_id);
                    }
                    Err(error) => failure = Some(error),
                }
            }
            Err(error) => failure = Some(error),
        }
    }
    // WHY ignored: the turn's own outcome is what the REPL needs.
    let _ = view.end_turn();

    match failure {
        Some(error) => Err(error),
        None => Ok(TurnOutcome { transcript, reply }),
    }
}

#[cfg(test)]
mod tests {
    /// The table of what the shared events print (ADR-0015, I-045 S4c).
    #[test]
    fn shared_events_print_only_what_happened_elsewhere() {
        let asked = ChatAgentEvent::UserMessage {
            messages: vec![ChatMessage::user("fix the parser")],
            by_client: "client-2".into(),
        };
        let settled = |answer, by: Option<&str>| ChatAgentEvent::PromptResolved {
            id: "call-1".into(),
            name: "write_file".into(),
            answer,
            by_client: by.map(str::to_owned),
        };
        let none = std::collections::HashSet::new();
        let mine = std::collections::HashSet::from(["call-1".to_string()]);
        let strip = |line: Option<String>| {
            line.map(|line| {
                line.replace("\x1b[36m", "")
                    .replace("\x1b[2m", "")
                    .replace("\x1b[0m", "")
            })
        };

        assert_eq!(
            strip(shared_event_line(&asked, true, &none)),
            None,
            "own message"
        );
        assert_eq!(
            strip(shared_event_line(&asked, false, &none)).as_deref(),
            Some("[client-2] > fix the parser")
        );
        let allowed = settled(Some(ChatConfirmationAction::AllowOnce), Some("client-3"));
        assert_eq!(
            strip(shared_event_line(&allowed, true, &none)).as_deref(),
            Some("· write_file allowed by client-3")
        );
        assert_eq!(
            shared_event_line(&allowed, true, &mine),
            None,
            "answered here"
        );
        let automated = settled(Some(ChatConfirmationAction::AllowOnce), Some("automation"));
        assert_eq!(
            strip(shared_event_line(&automated, true, &none)).as_deref(),
            Some("· write_file allowed by automation")
        );
        assert_eq!(
            strip(shared_event_line(&settled(None, None), true, &none)).as_deref(),
            Some("· the write_file prompt expired unanswered; the call was denied")
        );
    }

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
        /// The sessions it was asked to undo, in order.
        undos: Mutex<Vec<String>>,
        refuse_undo: bool,
    }

    impl RecordingGateway {
        fn new() -> Self {
            Self {
                confirmations: Mutex::new(Vec::new()),
                delivered: true,
                undos: Mutex::new(Vec::new()),
                refuse_undo: false,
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
                joined_task: None,
            })
        }

        async fn attach(
            &self,
            _session_id: &str,
            _cursor: u64,
            _events: &[&str],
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

        async fn undo_agent_turn(
            &self,
            params: ChatAgentUndoParams,
        ) -> CliResult<koteli_protocol::ChatAgentUndoResult> {
            if self.refuse_undo {
                return Err(crate::error::CliError::OperationFailed(
                    "src/lib.rs changed since the turn".into(),
                ));
            }
            self.undos.lock().unwrap().push(params.session_id.clone());
            Ok(koteli_protocol::ChatAgentUndoResult {
                reverted: match params.session_id.as_str() {
                    "s2" => vec!["src/lib.rs".into()],
                    _ => Vec::new(),
                },
                delegated_kept: params.session_id == "s1",
                conversation_trimmed_to: None,
                not_taken_back: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn undo_takes_back_one_turn_at_a_time_and_a_refusal_changes_nothing() {
        let mut gateway = RecordingGateway::new();
        let mut history = vec![
            ChatMessage::user("first"),
            ChatMessage::assistant("one"),
            ChatMessage::user("second"),
            ChatMessage::assistant("two"),
        ];
        let mut turns = vec![
            UndoableTurn {
                session_id: "s1".into(),
                history_len: 0,
            },
            UndoableTurn {
                session_id: "s2".into(),
                history_len: 2,
            },
        ];

        gateway.refuse_undo = true;
        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(
            line,
            "Undo refused (src/lib.rs changed since the turn); nothing was undone."
        );
        assert_eq!((history.len(), turns.len()), (4, 2));

        gateway.refuse_undo = false;
        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(line, "Took back the last turn and restored src/lib.rs.");
        assert_eq!(
            history,
            [ChatMessage::user("first"), ChatMessage::assistant("one")]
        );

        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(
            line,
            "Took back the last turn; it changed no files. The coding task it delegated keeps its merged change."
        );
        assert!(history.is_empty() && turns.is_empty());

        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(line, "Nothing to undo.");
        assert_eq!(*gateway.undos.lock().unwrap(), ["s2", "s1"]);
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

    fn view() -> ChatView<Vec<u8>> {
        ChatView::plain(Vec::new())
    }

    #[tokio::test]
    async fn a_turn_renders_as_rows_that_end_in_done() {
        let mut rx = finished(vec![
            delta(
                0,
                ChatAgentEvent::ToolCallMade {
                    id: "t1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({"path": "src/lib.rs"}),
                },
            ),
            delta(
                1,
                ChatAgentEvent::ToolSuccess {
                    id: "t1".into(),
                    output: "fn a() {}\nfn b() {}\n".into(),
                },
            ),
            token(2, "Two functions."),
            delta(3, ChatAgentEvent::TokenUsage { tokens: 1_234 }),
            delta(4, ChatAgentEvent::Done),
        ])
        .await;
        let mut shown = view();

        render_deltas(
            &RecordingGateway::new(),
            "session",
            &mut rx,
            &mut no_input(),
            &mut shown,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            String::from_utf8(shown.written().clone()).unwrap(),
            "✓ read_file src/lib.rs   2 lines\nTwo functions.\n\n● done · 1.2k tokens\n"
        );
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
            &mut view(),
            true,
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
            &mut view(),
            true,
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

        render_deltas(&gateway, "session", &mut rx, &mut input, &mut view(), true)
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

        let outcome = render_deltas(&gateway, "session", &mut rx, &mut input, &mut view(), true)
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
            &mut view(),
            true,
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
            &mut view(),
            true,
        )
        .await
        .expect_err("an error event must fail the turn");

        producer.await.expect("every delta must be drained");
        assert_eq!(error.exit_status(), 5);
    }
}
