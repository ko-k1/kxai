use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatAgentUndoParams, ChatMessage,
    ChatSessionDelta,
};
use std::io::IsTerminal;

use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

use crate::commands::skills::{CHAT_COMMANDS, SkillLine, classify};
use crate::error::{CliError, CliResult};
use crate::gateway::{
    ChatAgentGateway, ChatGateway, ExtensionGateway, McpGateway, SideQuestionGateway,
    SkillsGateway, StatusGateway, TaughtMemoryGateway,
};

use super::banner::{BannerInfo, print_banner};
use super::composer::{Composer, ComposerOutcome};
use super::interrupt::{Interrupt, Stop, StoppableAnswers, Stopped, stop_on_press};
use super::render::{
    AnswerInput, COMMANDS, ForwardedLines, prompt_resolved_line, render_chat_event,
    user_message_line,
};
use super::transcript::{ChatView, SPIN_EVERY};

/// Deltas buffered between the daemon's turn and the terminal.
///
/// WHY: bounded so a slow terminal — or a user staring at a confirmation
/// prompt — applies backpressure to the daemon instead of growing a queue.
pub(super) const DELTA_CHANNEL_CAPACITY: usize = 64;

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

/// Where the REPL reads from.
enum ChatInput {
    /// The gray input box for messages, and the terminal's own line reading
    /// for a prompt's answers, when stdin and stdout are both a terminal.
    Terminal {
        composer: Composer,
        answers: tokio::io::BufReader<tokio::io::Stdin>,
    },
    /// `> ` lines for both, when either is piped: scripts and tests type
    /// whole lines.
    ///
    /// WHY read by a thread: Ctrl+C at the prompt ends the chat (I-101 N1),
    /// and a tokio stdin read still waiting would hold its exit up.
    Lines(ForwardedLines),
}

impl ChatInput {
    fn for_this_terminal() -> Self {
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            Self::Terminal {
                composer: Composer::default(),
                answers: tokio::io::BufReader::new(tokio::io::stdin()),
            }
        } else {
            Self::Lines(ForwardedLines(super::forward_stdin()))
        }
    }

    /// The next message, or `None` once the user leaves, presses Ctrl+C at
    /// the `> ` prompt, or input ends. In the box Ctrl+C is a key it reads.
    async fn next(&mut self, interrupt: &Interrupt) -> CliResult<Option<String>> {
        match self {
            Self::Lines(lines) => {
                print!("\n> ");
                std::io::Write::flush(&mut std::io::stdout())?;
                tokio::select! {
                    line = lines.0.recv() => Ok(line),
                    () = interrupt.pressed() => {
                        println!();
                        Ok(None)
                    }
                }
            }
            Self::Terminal { composer, .. } => {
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

    /// After a stop left a prompt's answer unread (I-101 N1): a terminal's
    /// line read cannot be called off, and left waiting it would take the
    /// first keys typed into the box, so one Enter finishes it here.
    async fn finish_unread_answer(&mut self) -> CliResult<()> {
        if let Self::Terminal { answers, .. } = self {
            println!("Press Enter to go on.");
            let mut line = String::new();
            answers.read_line(&mut line).await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl AnswerInput for ChatInput {
    async fn read_answer(&mut self) -> std::io::Result<String> {
        match self {
            Self::Terminal { answers, .. } => answers.read_answer().await,
            Self::Lines(lines) => lines.read_answer().await,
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
    // this process is watching.
    let chat_id = new_chat_id();
    let mut conversation_id = chat_id.clone();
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

    // The only reader over stdin: a prompt's answers are read through it
    // too, so neither side buffers a line the other needed. The input box
    // reads keys only while it is open, between turns, when nothing else
    // reads.
    let mut typed = ChatInput::for_this_terminal();
    // WHY Ctrl+C: it stops a turn or a side question (I-101 N1).
    let interrupt = Interrupt::CtrlC;
    let mut view = ChatView::for_this_terminal();
    let mut memory = super::memory::MemoryView::default();
    let mut side = super::btw::SidePanel::default();
    // WHY once: the line is a hint, shown on the session's first turn
    // (ADR-0023 decision 5).
    let mut first_turn = true;

    loop {
        let Some(line) = typed.next(&interrupt).await? else {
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
            conversation_id = format!("{chat_id}-fork-{forks}");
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
                    side.ask(
                        &*gateway,
                        &stored_id,
                        question,
                        &mut std::io::stdout(),
                        &interrupt,
                    )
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
            "/thinking" | "/details" => {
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
        let ended = run_turn(
            &*gateway,
            &conversation_id,
            (&started.session_id, started.next_cursor),
            &mut typed,
            &mut view,
            &interrupt,
        )
        .await?;
        // WHY a stopped turn's too: its transcript holds the calls it kept,
        // which "go on" continues from.
        history = ended
            .outcome
            .into_history(history.into_iter().chain(turn).collect());
        turns.push(UndoableTurn::ended(
            started.session_id,
            history_len,
            ended.stopped,
        ));
        if let Some(stopped) = ended.stopped {
            view.note(&stopped.line())?;
        }
        if ended.unread_answer {
            typed.finish_unread_answer().await?;
        }
    }

    Ok(())
}

/// The id of a new in-process chat's conversation.
///
/// WHY not the pid alone: the conversation is stored under its id, and pids
/// are used again, so a new chat replaced an old one's record and would get
/// the request that one left stopped (T-494). WHY the prefix: the TUI lists
/// daemon conversations by a plain UUID, and this chat is none.
fn new_chat_id() -> String {
    format!("koteli-cli-{}", crate::commands::ask::new_conversation_id())
}

/// A turn `/undo` can take back: its daemon session, how long the history
/// was before it, and whether a stop dropped it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UndoableTurn {
    session_id: String,
    history_len: usize,
    /// A stop dropped it from the conversation (I-092 D33). It still holds
    /// what a command the stop ended had changed (ADR-0025 Decision 4), so
    /// `/undo` asks for it all the same; see [`undo_last_turn`].
    dropped: bool,
}

impl UndoableTurn {
    /// The turn that just ended in `session_id`, as `/undo` books it.
    fn ended(session_id: String, history_len: usize, stopped: Option<Stopped>) -> Self {
        Self {
            session_id,
            history_len,
            dropped: stopped == Some(Stopped::Dropped),
        }
    }
}

/// `/undo`: the daemon restores the last turn's files first, and only then
/// does the turn leave `history`, so a refused undo changes nothing. The
/// line to print.
///
/// WHY on to the turn before a dropped one that left nothing: the
/// conversation never kept it, so the last turn the user sees is the one
/// before it (I-101 S5).
async fn undo_last_turn(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    turns: &mut Vec<UndoableTurn>,
    history: &mut Vec<ChatMessage>,
) -> String {
    while let Some(turn) = turns.last() {
        let (history_len, dropped) = (turn.history_len, turn.dropped);
        let params = ChatAgentUndoParams {
            conversation_id: conversation_id.to_owned(),
            session_id: turn.session_id.clone(),
        };
        let result = match gateway.undo_agent_turn(params).await {
            Ok(result) => result,
            Err(error) => return super::render::undo_refused_line(&error),
        };
        history.truncate(history_len);
        turns.pop();
        if !(dropped && super::render::left_nothing(&result)) {
            return super::render::undo_line(&result);
        }
    }
    koteli_protocol::wording::undo::NOTHING.into()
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

/// How a turn ended, and what it left behind.
#[derive(Debug)]
struct TurnEnd {
    outcome: TurnOutcome,
    /// How Ctrl+C stopped it, if it did (I-101 N1).
    stopped: Option<Stopped>,
    /// The stop left a prompt's answer unread.
    unread_answer: bool,
}

/// Render one daemon turn, answering its prompts by id, until it ends or a
/// press stops it (I-101 N1): the daemon then stops the turn, which keeps
/// its completed calls and ends with its transcript.
async fn run_turn<W: std::io::Write>(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    (session_id, cursor): (&str, u64),
    answers: &mut impl AnswerInput,
    view: &mut ChatView<W>,
    interrupt: &Interrupt,
) -> CliResult<TurnEnd> {
    let stop = Stop::default();
    let mut answers = StoppableAnswers::new(answers, stop.clone());
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach(session_id, cursor, &[], tx);
    let (attached, rendered) = {
        let render = render_deltas(gateway, session_id, &mut rx, &mut answers, view, true);
        let turn = async { tokio::join!(attach, render) };
        let stopping = stop_on_press(gateway, conversation_id, interrupt, &stop);
        tokio::pin!(turn, stopping);
        tokio::select! {
            ended = &mut turn => {
                // WHY finished: a press sent a stop; see `stop_on_press`.
                if stop.raised() {
                    stopping.await;
                }
                ended
            }
            () = &mut stopping => turn.await,
        }
    };
    let unread_answer = answers.left_unread();
    let outcome = rendered?;
    match attached {
        Ok(()) => Ok(TurnEnd {
            outcome,
            stopped: None,
            unread_answer,
        }),
        // WHY only after a press: a turn the daemon failed was not stopped.
        Err(error) => match Stopped::of(&error).filter(|_| stop.raised()) {
            Some(stopped) => Ok(TurnEnd {
                outcome,
                stopped: Some(stopped),
                unread_answer,
            }),
            None => Err(error),
        },
    }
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
            // WHY not sent: the daemon dropped the prompt with the stopped
            // turn (I-101 N1).
            Ok(Some(_)) if input.stopped() => {}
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
    /// I-101 N7: a command the TUI or the GUI also has is listed with the
    /// words they list it with.
    #[test]
    fn a_shared_command_is_listed_with_the_shared_words() {
        for command in super::super::render::COMMANDS {
            if let Some(shared) = koteli_protocol::wording::slash::shared(command.name) {
                assert_eq!(command.about, shared, "{}", command.name);
            }
        }
    }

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
        unsupported_undo: bool,
    }

    impl RecordingGateway {
        fn new() -> Self {
            Self {
                confirmations: Mutex::new(Vec::new()),
                delivered: true,
                undos: Mutex::new(Vec::new()),
                refuse_undo: false,
                unsupported_undo: false,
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
            if self.unsupported_undo {
                return Err(crate::error::CliError::Unsupported(
                    "unknown method `chat_agent.undo`".into(),
                ));
            }
            self.undos.lock().unwrap().push(params.session_id.clone());
            Ok(koteli_protocol::ChatAgentUndoResult {
                reverted: match params.session_id.as_str() {
                    "s2" => vec!["src/lib.rs".into()],
                    _ => Vec::new(),
                },
                delegated_kept: params.session_id == "s1",
                // WHY: the store marks every turn as it starts, a dropped
                // one too, and trims the conversation to that mark.
                conversation_trimmed_to: Some(0),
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
            UndoableTurn::ended("s1".into(), 0, None),
            UndoableTurn::ended("s2".into(), 2, None),
        ];

        gateway.refuse_undo = true;
        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(
            line,
            "Undo refused (src/lib.rs changed since the turn); nothing was undone."
        );
        assert_eq!((history.len(), turns.len()), (4, 2));

        // I-101 M1: a daemon too old to undo is worded as the TUI words it.
        gateway.refuse_undo = false;
        gateway.unsupported_undo = true;
        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;
        assert_eq!(
            line,
            "This daemon cannot undo file changes; nothing was undone."
        );
        assert_eq!((history.len(), turns.len()), (4, 2));

        gateway.unsupported_undo = false;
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

    /// I-101 S5: a stop drops a turn from the conversation (I-092 D33), but
    /// what a command it ended had changed stays, with the turn's undo
    /// record (ADR-0025 Decision 4). `/undo` asks the daemon for the dropped
    /// turn first: what it left is taken back, and with nothing left, the
    /// turn before it is, in the same `/undo`.
    #[tokio::test]
    async fn undo_after_a_dropped_stop_takes_back_what_it_left_or_the_turn_before_it() {
        let gateway = RecordingGateway::new();
        let turn = |session_id: &str, history_len, stopped| {
            UndoableTurn::ended(session_id.into(), history_len, stopped)
        };
        // The stop ended a command of `s2`, whose change to src/lib.rs stays.
        let mut history = vec![ChatMessage::user("first"), ChatMessage::assistant("one")];
        let mut turns = Vec::new();
        turns.push(turn("s1", 0, None));
        turns.push(turn("s2", 2, Some(Stopped::Dropped)));

        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;

        assert_eq!(line, "Took back the last turn and restored src/lib.rs.");
        assert_eq!(history.len(), 2, "the dropped turn left no messages");
        assert_eq!(turns.len(), 1);

        // `s3` was stopped before anything ran, so it left nothing.
        turns.push(turn("s3", 2, Some(Stopped::Dropped)));

        let line = undo_last_turn(&gateway, "c", &mut turns, &mut history).await;

        assert_eq!(
            line,
            "Took back the last turn; it changed no files. The coding task it delegated keeps its merged change."
        );
        assert!(history.is_empty() && turns.is_empty());
        assert_eq!(*gateway.undos.lock().unwrap(), ["s2", "s3", "s1"]);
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

    /// A turn that streams until the daemon is asked to stop it, then ends
    /// as a stopped turn ends (I-092, D33): its transcript, then the stop's
    /// failure. With `keeps` a tool call had completed, so the transcript
    /// holds the prompt and that batch and the failure says it was kept;
    /// without, the turn is dropped and the transcript is the conversation
    /// before it. It first asks to run a tool when `asks` is set.
    ///
    /// Its stop is answered after the turn's stream ended, as the daemon
    /// answers `cancel_turn` once the turn stopped; `answered` holds each
    /// stop whose answer was read.
    #[derive(Default)]
    struct StoppableTurn {
        asks: bool,
        keeps: bool,
        cancelled: Mutex<Vec<String>>,
        answered: Mutex<Vec<String>>,
        stop_asked: tokio::sync::Notify,
        stream_ended: tokio::sync::Notify,
        confirmations: Mutex<Vec<ChatAgentConfirmParams>>,
    }

    #[async_trait]
    impl ChatAgentGateway for StoppableTurn {
        async fn start_agent_turn(
            &self,
            _params: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            unreachable!("the test attaches to a started turn")
        }

        async fn attach(
            &self,
            _session_id: &str,
            _cursor: u64,
            _events: &[&str],
            deltas: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            let first = if self.asks {
                delta(
                    0,
                    ChatAgentEvent::ConfirmRequest {
                        id: "c7".into(),
                        name: "write_file".into(),
                        details: "notes.txt".into(),
                    },
                )
            } else {
                token(0, "Reading the parser")
            };
            let _ = deltas.send(first).await;
            self.stop_asked.notified().await;
            let (messages, failure) = if self.keeps {
                (
                    kept_batch(),
                    format!(
                        "{}: {}",
                        koteli_core::chat::STOPPED_REASON,
                        koteli_core::chat::KEPT_NOTE
                    ),
                )
            } else {
                (earlier(), koteli_core::chat::STOPPED_REASON.to_owned())
            };
            let transcript = ChatAgentEvent::Transcript {
                messages,
                failed_turn: None,
            };
            let _ = deltas.send(delta(1, transcript)).await;
            self.stream_ended.notify_one();
            Err(CliError::OperationFailed(failure))
        }

        async fn confirm_agent_tool(
            &self,
            params: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            self.confirmations.lock().unwrap().push(params);
            Ok(ChatAgentConfirmResult { delivered: false })
        }

        async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()> {
            self.cancelled
                .lock()
                .unwrap()
                .push(conversation_id.to_owned());
            self.stop_asked.notify_one();
            self.stream_ended.notified().await;
            // WHY yields: the answer comes some polls after the stream
            // ended, so a caller that drops the stop once the turn ends
            // never reads it, whatever order the polls take.
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
            self.answered
                .lock()
                .unwrap()
                .push(conversation_id.to_owned());
            Ok(())
        }

        async fn undo_agent_turn(
            &self,
            _params: ChatAgentUndoParams,
        ) -> CliResult<koteli_protocol::ChatAgentUndoResult> {
            unreachable!("the test undoes nothing")
        }
    }

    /// What a stopped turn keeps once a tool call completed: its prompt and
    /// that batch.
    fn kept_batch() -> Vec<ChatMessage> {
        vec![
            ChatMessage::user("fix the parser"),
            ChatMessage::assistant_with_tool_calls(
                "",
                vec![koteli_protocol::ToolCall {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({"path": "src/parser.rs"}),
                }],
            ),
            ChatMessage::tool("call-1", "fn parse() {}"),
        ]
    }

    /// The conversation before a dropped turn.
    fn earlier() -> Vec<ChatMessage> {
        vec![ChatMessage::user("hello"), ChatMessage::assistant("hi")]
    }

    /// A Ctrl+C a test presses with `notify_one`.
    fn press() -> (std::sync::Arc<tokio::sync::Notify>, Interrupt) {
        let press = std::sync::Arc::new(tokio::sync::Notify::new());
        (press.clone(), Interrupt::Test(press))
    }

    /// Long enough for any of these turns; a hang fails, it does not stall.
    const ENDS_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

    /// I-101 N1: Ctrl+C asks the daemon to stop the turn of this chat's
    /// conversation; the turn's transcript, which holds what it kept, is the
    /// history the next message is sent with, and the turn reads as kept.
    #[tokio::test]
    async fn ctrl_c_stops_the_running_turn_and_keeps_its_transcript() {
        let gateway = StoppableTurn {
            keeps: true,
            ..StoppableTurn::default()
        };
        let (pressed, interrupt) = press();
        pressed.notify_one();

        let ended = tokio::time::timeout(
            ENDS_WITHIN,
            run_turn(
                &gateway,
                "koteli-cli-7",
                ("session", 0),
                &mut no_input(),
                &mut view(),
                &interrupt,
            ),
        )
        .await
        .expect("a stopped turn ends")
        .unwrap();

        assert_eq!(ended.stopped, Some(Stopped::Kept));
        assert!(!ended.unread_answer);
        assert_eq!(*gateway.cancelled.lock().unwrap(), ["koteli-cli-7"]);
        // WHY: a stop left unanswered on the daemon's control connection is
        // read as the next request's answer, which then fails.
        assert_eq!(*gateway.answered.lock().unwrap(), ["koteli-cli-7"]);
        assert_eq!(ended.outcome.into_history(earlier()), kept_batch());
    }

    /// T-494: a chat never takes over the record of an earlier one.
    #[test]
    fn each_new_chat_has_an_id_of_its_own() {
        let id = new_chat_id();
        assert!(id.starts_with("koteli-cli-"), "{id}");
        assert!(id.len() < 100, "a fork's id still names a file: {id}");
        assert_ne!(id, new_chat_id());
    }

    /// I-101 N1, I-092 D33: a turn stopped before any tool call completed
    /// is dropped: it reads as dropped, and the next message goes with the
    /// conversation before it, not with its streamed text.
    #[tokio::test]
    async fn ctrl_c_before_a_call_completes_drops_the_turn() {
        let gateway = StoppableTurn::default();
        let (pressed, interrupt) = press();
        pressed.notify_one();

        let ended = tokio::time::timeout(
            ENDS_WITHIN,
            run_turn(
                &gateway,
                "koteli-cli-7",
                ("session", 0),
                &mut no_input(),
                &mut view(),
                &interrupt,
            ),
        )
        .await
        .expect("a stopped turn ends")
        .unwrap();

        assert_eq!(ended.stopped, Some(Stopped::Dropped));
        let mut sent = earlier();
        sent.push(ChatMessage::user("fix the parser"));
        assert_eq!(ended.outcome.into_history(sent), earlier());
    }

    /// Answers nothing, as a user who has not typed yet; says when it is
    /// first read.
    struct NotTyped(std::sync::Arc<tokio::sync::Notify>);

    #[async_trait]
    impl AnswerInput for NotTyped {
        async fn read_answer(&mut self) -> std::io::Result<String> {
            self.0.notify_one();
            std::future::pending().await
        }
    }

    /// I-101 N1: Ctrl+C while a prompt waits stops the turn; the prompt's
    /// read is left unread, and no answer is sent for a prompt the daemon
    /// dropped with the turn.
    #[tokio::test]
    async fn ctrl_c_at_a_prompt_stops_the_turn_and_answers_nothing() {
        let gateway = StoppableTurn {
            asks: true,
            ..StoppableTurn::default()
        };
        let reading = std::sync::Arc::new(tokio::sync::Notify::new());
        let mut answers = NotTyped(reading.clone());
        let (pressed, interrupt) = press();
        let mut view = view();

        let turn = run_turn(
            &gateway,
            "koteli-cli-7",
            ("session", 0),
            &mut answers,
            &mut view,
            &interrupt,
        );
        let press_while_asked = async {
            reading.notified().await;
            pressed.notify_one();
        };
        let (ended, ()) =
            tokio::time::timeout(ENDS_WITHIN, async { tokio::join!(turn, press_while_asked) })
                .await
                .expect("a stopped turn ends while its prompt waits");
        let ended = ended.unwrap();

        assert_eq!(ended.stopped, Some(Stopped::Dropped));
        assert!(ended.unread_answer);
        assert!(gateway.confirmations.lock().unwrap().is_empty());
    }

    /// I-101 N1: at the `> ` prompt no turn runs, so Ctrl+C ends the chat,
    /// as it did before the chat caught it.
    #[tokio::test]
    async fn ctrl_c_at_the_line_prompt_ends_the_chat() {
        let (_typing, typed) = mpsc::channel(1);
        let mut input = ChatInput::Lines(ForwardedLines(typed));
        let (pressed, interrupt) = press();
        pressed.notify_one();

        let next = tokio::time::timeout(ENDS_WITHIN, input.next(&interrupt))
            .await
            .expect("a press ends the wait for a message");

        assert_eq!(next.unwrap(), None);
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
