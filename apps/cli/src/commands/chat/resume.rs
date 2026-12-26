//! `koteli-cli chat --resume <id>`: chat on a conversation the running
//! daemon keeps, beside any other client on it (ADR-0015).

use std::collections::HashSet;
use std::time::Duration;

use koteli_protocol::{
    ChatAgentUndoParams, ChatMessage, ChatRole, EVENT_PROMPT, EVENT_PROMPT_RESOLVED,
    EVENT_USER_MESSAGE, SessionMessagesResult, SessionOutcome, SessionSendParams,
};
use koteli_shared::context::truncate_chars;
use tokio::sync::mpsc;

use crate::error::CliResult;
use crate::gateway::{
    ChatAgentGateway, ConversationGateway, ExtensionGateway, McpGateway, SideQuestionGateway,
    SkillsGateway, TaughtMemoryGateway,
};

use super::interrupt::{Interrupt, Stop, StoppableAnswers, Stopped, stop_on_press};
use super::session::render_deltas;
use super::transcript::ChatView;
use super::typed::Typed;

/// How many stored messages are shown when a chat resumes.
const SHOWN_ON_RESUME: usize = 6;
/// Longest stored message shown on resume, in characters.
const SHOWN_CHARS: usize = 500;

/// What a resumed chat sends with each turn.
pub(super) struct ResumeOptions {
    pub(super) root: String,
    pub(super) allow_destructive: bool,
    pub(super) system_prompt: Option<String>,
    /// How often the daemon is asked for a turn another client started.
    pub(super) watch_every: Duration,
    /// What stops a turn or a side question, and at the prompt ends the
    /// chat (I-101 N1).
    pub(super) interrupt: Interrupt,
}

/// Run the REPL on `conversation_id` until `/exit` or the end of input.
///
/// Each turn sends only its new message; the daemon holds the history.
/// While waiting for input, a turn another client sends on the
/// conversation is shown, who sent it included, running or just finished.
pub(super) async fn run_resumed_chat<W: std::io::Write>(
    gateway: &(
         impl ChatAgentGateway
         + ConversationGateway
         + TaughtMemoryGateway
         + SkillsGateway
         + McpGateway
         + ExtensionGateway
         + SideQuestionGateway
     ),
    conversation_id: &str,
    options: &ResumeOptions,
    lines: &mut impl Typed,
    view: &mut ChatView<W>,
) -> CliResult<()> {
    // WHY owned: `/fork` moves the chat to the fork (I-094).
    let mut conversation_id = conversation_id.to_owned();
    let stored = gateway.read_conversation(&conversation_id).await?;
    print_resumed(&stored);
    // The turns already shown or followed: never shown twice.
    let mut seen = HashSet::new();
    // This terminal's turns, newest last, for `/undo` on a daemon that names
    // none.
    let mut own_turns: Vec<UndoableTurn> = Vec::new();
    let mut memory = super::memory::MemoryView::default();
    let mut side = super::btw::SidePanel::default();
    if let Some(turn) = gateway.latest_turn(&conversation_id).await? {
        seen.insert(turn.session_id.clone());
        if turn.running {
            println!("(a turn is running in this session; following it)");
            if follow(
                gateway,
                &turn.session_id,
                turn.oldest_cursor,
                lines,
                view,
                false,
                (&conversation_id, options),
                &mut side,
            )
            .await
            .exit
            {
                return Ok(());
            }
        }
    }
    let mut prompted = false;
    loop {
        if !prompted {
            lines.ask()?;
            prompted = true;
        }
        tokio::select! {
            message = lines.message() => {
                prompted = false;
                let Some(line) = message? else { break };
                let forked: String;
                let mut input = line.trim();
                if let Some(prompt) = super::fork::fork_line(input) {
                    let title = prompt.as_deref().map(super::fork::title_of);
                    match gateway.fork_conversation(&conversation_id, title).await {
                        Ok(fork) => {
                            println!("{}", super::fork::forked_line(&conversation_id, &fork.session_id));
                            conversation_id = fork.session_id;
                            // WHY: the fork undoes only its own turns.
                            own_turns.clear();
                            side.close();
                        }
                        Err(error) => {
                            println!("{error}");
                            continue;
                        }
                    }
                    let Some(prompt) = prompt else { continue };
                    forked = prompt;
                    input = &forked;
                }
                if let Some(question) = super::btw::btw_line(input) {
                    match question {
                        Some(question) => {
                            side.ask(gateway, &conversation_id, question, &mut std::io::stdout(), &options.interrupt)
                                .await;
                        }
                        None => println!("{}", super::btw::BTW_USAGE),
                    }
                    continue;
                }
                if let Some(reply) = memory.answer(gateway, input).await {
                    println!("{reply}");
                    continue;
                }
                if input == "/skills" {
                    println!("{}", super::session::skills_reply(gateway).await);
                    continue;
                }
                if let Some(reply) = super::session::mcp_reply(gateway, input).await {
                    println!("{reply}");
                    continue;
                }
                if input == "/plugins" {
                    println!("{}", super::session::plugins_reply(gateway).await);
                    continue;
                }
                match input {
                    "" => continue,
                    "/exit" | "/quit" => break,
                    "/help" => {
                        println!("{}", super::render::help_text(true));
                        continue;
                    }
                    "/undo" => {
                        println!("{}", undo_last_turn(gateway, &conversation_id, &mut own_turns).await);
                        continue;
                    }
                    "/thinking" | "/details" => {
                        view.toggle_thinking()?;
                        continue;
                    }
                    _ => {}
                }
                let skill = match crate::commands::skills::classify(gateway, input).await {
                    crate::commands::skills::SkillLine::Message => None,
                    crate::commands::skills::SkillLine::Run(skill) => Some(skill),
                    crate::commands::skills::SkillLine::Answer(answer) => {
                        println!("{answer}");
                        continue;
                    }
                };
                // WHY: the session goes on, so a later side question starts
                // afresh.
                side.close();
                let started = gateway
                    .send_to_conversation(SessionSendParams {
                        skill: skill.clone(),
                        session_id: conversation_id.clone(),
                        root: options.root.clone(),
                        messages: vec![ChatMessage::user(input)],
                        system_prompt: options.system_prompt.clone(),
                        allow_destructive: options.allow_destructive,
                        ..SessionSendParams::default()
                    })
                    .await;
                let started = match started {
                    Err(error) if skill.is_some() => {
                        println!("{error}");
                        continue;
                    }
                    started => started?,
                };
                // WHY no follow: the message joined a running task and
                // started no turn of its own (I-063 S2).
                if let Some(task) = &started.joined_task {
                    println!("{}", joined_line(task));
                    continue;
                }
                seen.insert(started.session_id.clone());
                own_turns.push(UndoableTurn {
                    session_id: started.session_id.clone(),
                    dropped: false,
                });
                let followed = follow(gateway, &started.session_id, started.next_cursor, lines, view, true, (&conversation_id, options), &mut side).await;
                if followed.stopped == Some(Stopped::Dropped)
                    && let Some(turn) = own_turns.last_mut()
                {
                    turn.dropped = true;
                }
                if followed.exit {
                    return Ok(());
                }
            }
            // WHY quit: the prompt waits on no turn; Ctrl+C there ends the
            // chat as it did before this chat caught it (I-101 N1).
            () = options.interrupt.pressed() => {
                lines.step_aside()?;
                println!();
                break;
            }
            () = tokio::time::sleep(options.watch_every) => {
                let Some(turn) = gateway.latest_turn(&conversation_id).await? else {
                    continue;
                };
                // WHY finished turns too: a quick turn can start and end
                // between two checks; attaching replays what is kept.
                if seen.insert(turn.session_id.clone()) {
                    prompted = false;
                    lines.step_aside()?;
                    if follow(gateway, &turn.session_id, turn.oldest_cursor, lines, view, false, (&conversation_id, options), &mut side).await.exit {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

/// Show one turn until it ends, answering its prompts from `lines`.
///
/// WHY a failure is printed, not returned: the conversation outlives a
/// failed turn, and this terminal can send the next one.
/// What a line typed while a turn runs is sent to: the conversation, with
/// this terminal's options.
type SendTo<'a> = (&'a str, &'a ResumeOptions);

/// Show `session_id`'s turn from `cursor` until it ends. A line typed
/// meanwhile answers the prompt the turn waits on, if any; otherwise it is
/// sent to the conversation, where it joins a running task the turn
/// delegated, or is refused (I-063, I-067 S2).
#[allow(clippy::too_many_arguments)]
async fn follow<W: std::io::Write>(
    gateway: &(impl ChatAgentGateway + ConversationGateway + SideQuestionGateway),
    session_id: &str,
    cursor: u64,
    lines: &mut impl Typed,
    view: &mut ChatView<W>,
    own_turn: bool,
    send_to: SendTo<'_>,
    side: &mut super::btw::SidePanel,
) -> Followed {
    let (tx, mut rx) = mpsc::channel(super::session::DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach(
        session_id,
        cursor,
        &[EVENT_USER_MESSAGE, EVENT_PROMPT_RESOLVED, EVENT_PROMPT],
        tx,
    );
    let (answers, answer_lines) = mpsc::channel(4);
    let asking = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut prompt = PromptLines {
        lines: answer_lines,
        asking: asking.clone(),
    };
    // WHY a press stops any turn followed here, another client's too: the
    // TUI's Esc stops whichever turn runs in the session (I-101 N1).
    let stop = Stop::default();
    let mut input_open = true;
    // WHY held: `/exit` typed during a turn ends the chat once it ends.
    let mut exit = false;
    let (attached, rendered) = {
        let mut stoppable = StoppableAnswers::new(&mut prompt, stop.clone());
        let render = render_deltas(gateway, session_id, &mut rx, &mut stoppable, view, own_turn);
        let turn = async { tokio::join!(attach, render) };
        tokio::pin!(turn);
        let stop_turn = || {
            Box::pin(stop_on_press(
                gateway,
                send_to.0,
                &send_to.1.interrupt,
                &stop,
            ))
        };
        let mut stopping = stop_turn();
        let mut stop_answered = false;
        let done = loop {
            tokio::select! {
                done = &mut turn => break done,
                () = &mut stopping, if !stop_answered => stop_answered = true,
                line = lines.line(), if input_open => match line {
                    None => input_open = false,
                    // WHY by the flag: the renderer reads a line only while a
                    // prompt waits, and that line is its answer.
                    Some(line) if asking.load(std::sync::atomic::Ordering::SeqCst) => {
                        if answers.send(line).await.is_err() {
                            input_open = false;
                        }
                    }
                    Some(line) if matches!(line.trim(), "/exit" | "/quit") => {
                        exit = true;
                        println!("\n(the chat ends when this turn does)");
                    }
                    // WHY answered at once: a side question never waits for the
                    // turn, which goes on (ADR-0022 Decision 2); the turn's rows
                    // resume below the answer.
                    Some(line) if super::btw::btw_line(line.trim()).is_some() => {
                        match super::btw::btw_line(line.trim()).flatten() {
                            Some(question) => {
                                println!();
                                side.ask(gateway, send_to.0, question, &mut std::io::stdout(), &send_to.1.interrupt).await;
                                // WHY afresh: a Ctrl+C reaches every listener,
                                // and one that stopped the side question must
                                // not stop the turn too (I-101 N1).
                                if !stop.raised() {
                                    stopping = stop_turn();
                                }
                            }
                            None => println!("\n{}", super::btw::BTW_USAGE),
                        }
                    }
                    Some(line) => println!("\n{}", send_during_turn(gateway, send_to, line.trim()).await),
                },
            }
        };
        // WHY finished: a press sent a stop; see `stop_on_press`.
        if stop.raised() && !stop_answered {
            stopping.await;
        }
        done
    };
    let stopped = match rendered.and(attached) {
        Ok(_) => None,
        // WHY any stop, not only this terminal's: the turn ended as it was
        // asked to, which is no failure; the line says what it kept.
        Err(error) => match Stopped::of(&error) {
            Some(stopped) => {
                let _ = view.note(&stopped.line());
                Some(stopped)
            }
            None => {
                eprintln!("\n{error}");
                None
            }
        },
    };
    Followed { exit, stopped }
}

/// How following a turn ended.
struct Followed {
    /// `/exit` was typed while the turn ran: the chat ends with it.
    exit: bool,
    /// How a stop ended the turn, if one did (I-101 N1).
    stopped: Option<Stopped>,
}

/// While it lives, a prompt's read waits for a line.
struct Asking<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A prompt's answers, which `follow` routes here while one waits.
struct PromptLines {
    lines: mpsc::Receiver<String>,
    asking: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait::async_trait]
impl super::render::AnswerInput for PromptLines {
    async fn read_answer(&mut self) -> std::io::Result<String> {
        self.asking.store(true, std::sync::atomic::Ordering::SeqCst);
        // WHY on drop: a stopped turn drops this read (I-101 N1), and a line
        // typed after must go to the session, not to a prompt nobody asks.
        let _asking = Asking(&self.asking);
        Ok(self.lines.recv().await.unwrap_or_default())
    }
}

/// Send `line`, typed while a turn runs, and say what came of it.
async fn send_during_turn(
    gateway: &(impl ChatAgentGateway + ConversationGateway),
    (conversation_id, options): SendTo<'_>,
    line: &str,
) -> String {
    if line.is_empty() {
        return String::new();
    }
    if line.starts_with('/') {
        return format!("({line} is taken once the turn ends; type it again then)");
    }
    let sent = gateway
        .send_to_conversation(SessionSendParams {
            session_id: conversation_id.to_owned(),
            root: options.root.clone(),
            messages: vec![ChatMessage::user(line)],
            system_prompt: options.system_prompt.clone(),
            allow_destructive: options.allow_destructive,
            ..SessionSendParams::default()
        })
        .await;
    match sent {
        Ok(result) => match result.joined_task {
            Some(task) => joined_line(&task),
            None => format!("(sent; it started turn {})", result.session_id),
        },
        Err(error) => format!("Not sent: {error}"),
    }
}

/// A turn `/undo` can take back.
struct UndoableTurn {
    session_id: String,
    /// A stop dropped it from the conversation (I-092 D33). It still holds
    /// what a command the stop ended had changed (ADR-0025 Decision 4), so
    /// `/undo` asks for it all the same; see [`undo_newest`].
    dropped: bool,
}

/// The turns of a stored session, oldest first.
fn stored_turns(stored: &SessionMessagesResult) -> Vec<UndoableTurn> {
    let ends = stored
        .turns
        .iter()
        .skip(1)
        .map(|next| next.start)
        .chain([stored.summary.message_count]);
    stored
        .turns
        .iter()
        .zip(ends)
        .map(|(turn, end)| UndoableTurn {
            session_id: turn.run_id.clone(),
            dropped: turn.start >= end,
        })
        .collect()
}

/// `/undo`: the daemon takes back the files and the messages of the
/// session's last turn, whichever client sent it, as the TUI's does.
///
/// WHY the daemon's list: this terminal did not see the turns from before it
/// was opened, nor what another client took back (T-496).
async fn undo_last_turn(
    gateway: &(impl ChatAgentGateway + ConversationGateway),
    conversation_id: &str,
    own_turns: &mut Vec<UndoableTurn>,
) -> String {
    let mut stored = match gateway.read_conversation(conversation_id).await {
        Ok(stored) => stored_turns(&stored),
        Err(error) => return super::render::undo_refused_line(&error),
    };
    let turns = if stored.is_empty() {
        own_turns
    } else {
        // WHY forgotten: only a daemon that names no turn needs them.
        own_turns.clear();
        &mut stored
    };
    undo_newest(gateway, conversation_id, turns).await
}

/// Take back the newest of `turns`.
///
/// WHY on to the turn before a dropped one that left nothing: the
/// conversation never kept it, so the last turn this terminal sees is the
/// one before it (I-101 S5).
async fn undo_newest(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    turns: &mut Vec<UndoableTurn>,
) -> String {
    while let Some(turn) = turns.last() {
        let dropped = turn.dropped;
        let params = ChatAgentUndoParams {
            conversation_id: conversation_id.to_owned(),
            session_id: turn.session_id.clone(),
        };
        let result = match gateway.undo_agent_turn(params).await {
            Ok(result) => result,
            Err(error) => return super::render::undo_refused_line(&error),
        };
        turns.pop();
        if !(dropped && super::render::left_nothing(&result)) {
            return super::render::undo_line(&result);
        }
    }
    koteli_protocol::wording::undo::NOTHING.into()
}

/// The resumed conversation: its title and its last few messages.
fn print_resumed(stored: &SessionMessagesResult) {
    let title = stored.summary.title.as_deref().unwrap_or("(untitled)");
    println!(
        "Resumed \"{title}\" · {} messages",
        stored.summary.message_count
    );
    for line in resumed_lines(&stored.messages) {
        println!("{line}");
    }
    for line in unfinished_lines(stored) {
        println!("{line}");
    }
}

/// What the resumed chat shows of a last turn that did not finish: the
/// request, when the messages lack it, and how to continue. Nothing when it
/// finished, or still runs.
fn unfinished_lines(stored: &SessionMessagesResult) -> Vec<String> {
    let Some(unfinished) = &stored.failed_turn else {
        return Vec::new();
    };
    let kept = unfinished.checkpoint_len > unfinished.turn_start;
    let next = match stored.summary.last_outcome {
        Some(SessionOutcome::Cancelled | SessionOutcome::Interrupted) => {
            "(stopped before it was finished; say \"go on\" to continue)"
        }
        Some(SessionOutcome::Failed) if kept => "(it failed partway; say \"go on\" to continue)",
        // WHY not "go on": the daemon leaves a failed request out of the
        // next turn, which it could fail too (T-494).
        Some(SessionOutcome::Failed) => "(it failed; send the message again to retry)",
        _ => return Vec::new(),
    };
    let mut lines = resumed_lines(&unfinished.prepared);
    lines.push(next.to_owned());
    lines
}

/// The last [`SHOWN_ON_RESUME`] user and assistant messages with text.
fn resumed_lines(messages: &[ChatMessage]) -> Vec<String> {
    let shown: Vec<_> = messages
        .iter()
        .filter(|message| matches!(message.role, ChatRole::User | ChatRole::Assistant))
        .filter(|message| !message.content.trim().is_empty())
        .collect();
    shown[shown.len().saturating_sub(SHOWN_ON_RESUME)..]
        .iter()
        .map(|message| {
            let text = truncate_chars(message.content.trim(), SHOWN_CHARS);
            match message.role {
                // A notice the daemon added (ADR-0017), not the user's words.
                ChatRole::User
                    if message.source.as_deref() == Some(koteli_protocol::TASK_NOTICE_SOURCE) =>
                {
                    format!("· {text}")
                }
                ChatRole::User => format!("> {text}"),
                _ => text.to_string(),
            }
        })
        .collect()
}

/// What the terminal prints for a message that joined running task `task`.
fn joined_line(task: &str) -> String {
    format!("Sent to {task} (its worker reads it before its next step)")
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_protocol::{
        ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatAgentStartParams,
        ChatAgentUndoResult, ChatSessionDelta, ChatSessionStartResult, ChatSessionStatus,
        SessionListResult, SessionSummary,
    };

    use super::super::render::ForwardedLines;
    use super::*;

    /// A daemon whose undo restored a file and kept a delegated task's
    /// merged change.
    struct KeptDelegation;

    #[async_trait]
    impl ChatAgentGateway for KeptDelegation {
        async fn start_agent_turn(
            &self,
            _: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            unreachable!("undo starts no turn")
        }
        async fn attach(
            &self,
            _: &str,
            _: u64,
            _: &[&str],
            _: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            unreachable!("undo attaches to no turn")
        }
        async fn confirm_agent_tool(
            &self,
            _: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            unreachable!("undo answers no prompt")
        }
        async fn cancel_turn(&self, _: &str) -> CliResult<()> {
            unreachable!("undo cancels no turn")
        }
        async fn undo_agent_turn(&self, _: ChatAgentUndoParams) -> CliResult<ChatAgentUndoResult> {
            Ok(ChatAgentUndoResult {
                reverted: vec!["src/a.rs".into()],
                delegated_kept: true,
                ..ChatAgentUndoResult::default()
            })
        }
    }

    /// A resumed `/undo` says what a new chat's does, the kept delegation
    /// included.
    #[tokio::test]
    async fn undo_names_the_restored_files_and_a_kept_delegation() {
        let mut own_turns = vec![UndoableTurn {
            session_id: "turn-1".into(),
            dropped: false,
        }];

        let line = undo_newest(&KeptDelegation, "c1", &mut own_turns).await;

        assert_eq!(
            line,
            "Took back the last turn and restored src/a.rs. The coding task it delegated \
             keeps its merged change."
        );
        assert!(own_turns.is_empty());
    }

    /// A daemon's undo records, oldest first, as `UndoStore` keeps them: a
    /// turn without one takes nothing back, and only the newest is taken
    /// back. Each turn asked for, in order.
    struct Records {
        held: Mutex<Vec<(String, ChatAgentUndoResult)>>,
        asked: Mutex<Vec<String>>,
    }

    impl Records {
        /// Turns whose undo restores the one file named.
        fn restoring(turns: &[(&str, &str)]) -> Self {
            let held = turns
                .iter()
                .map(|(turn, file)| {
                    let result = ChatAgentUndoResult {
                        reverted: vec![(*file).into()],
                        ..ChatAgentUndoResult::default()
                    };
                    ((*turn).to_owned(), result)
                })
                .collect();
            Self {
                held: Mutex::new(held),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ChatAgentGateway for Records {
        async fn start_agent_turn(
            &self,
            _: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            unreachable!("undo starts no turn")
        }
        async fn attach(
            &self,
            _: &str,
            _: u64,
            _: &[&str],
            _: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            unreachable!("undo attaches to no turn")
        }
        async fn confirm_agent_tool(
            &self,
            _: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            unreachable!("undo answers no prompt")
        }
        async fn cancel_turn(&self, _: &str) -> CliResult<()> {
            unreachable!("undo cancels no turn")
        }
        async fn undo_agent_turn(
            &self,
            params: ChatAgentUndoParams,
        ) -> CliResult<ChatAgentUndoResult> {
            self.asked.lock().unwrap().push(params.session_id.clone());
            let mut held = self.held.lock().unwrap();
            // WHY trimmed: the store marks every turn as it starts, a
            // dropped one too, and trims the conversation to that mark.
            let Some(at) = held.iter().position(|(turn, _)| *turn == params.session_id) else {
                return Ok(ChatAgentUndoResult {
                    conversation_trimmed_to: Some(0),
                    ..ChatAgentUndoResult::default()
                });
            };
            if at + 1 != held.len() {
                return Err(CliError::OperationFailed(
                    "a later turn changed files too; undo it first".into(),
                ));
            }
            Ok(held.remove(at).1)
        }
    }

    /// I-101 S5: a turn a stop dropped is asked for first, for it still
    /// holds what a command the stop ended had changed (ADR-0025 Decision
    /// 4); one that left nothing passes `/undo` to the turn before it.
    #[tokio::test]
    async fn undo_takes_back_what_a_dropped_turn_left_or_the_turn_before_it() {
        let daemon = Records::restoring(&[("turn-1", "src/a.rs"), ("turn-2", "Cargo.lock")]);
        let turn = |session_id: &str, dropped| UndoableTurn {
            session_id: session_id.into(),
            dropped,
        };
        // `turn-2`'s stop ended a command that changed Cargo.lock; `turn-3`
        // was stopped before anything ran.
        let mut own_turns = vec![
            turn("turn-1", false),
            turn("turn-2", true),
            turn("turn-3", true),
        ];

        let first = undo_newest(&daemon, "c1", &mut own_turns).await;
        let second = undo_newest(&daemon, "c1", &mut own_turns).await;
        let third = undo_newest(&daemon, "c1", &mut own_turns).await;

        assert_eq!(first, "Took back the last turn and restored Cargo.lock.");
        assert_eq!(second, "Took back the last turn and restored src/a.rs.");
        assert_eq!(third, "Nothing to undo.");
        assert_eq!(
            *daemon.asked.lock().unwrap(),
            ["turn-3", "turn-2", "turn-1"]
        );
    }

    #[test]
    fn a_message_that_joined_a_task_says_which() {
        assert_eq!(
            joined_line("task-1"),
            "Sent to task-1 (its worker reads it before its next step)"
        );
    }
    use crate::error::CliError;
    use crate::gateway::LatestTurn;

    /// A daemon holding one conversation; it records what it is sent, and
    /// reports `other-1` running from its `latest_turn` call `other_from` on.
    struct FakeDaemon {
        known: bool,
        other_from: usize,
        /// Whether `other-1` is still running when it is found.
        other_running: bool,
        latest_calls: Mutex<usize>,
        sent: Mutex<Vec<SessionSendParams>>,
        attached: Mutex<Vec<(String, u64, Vec<String>)>>,
        /// How long an attached turn runs before it ends.
        hold: Duration,
        /// The task a send joins, as a running turn's daemon answers.
        joins: Option<String>,
        /// Whether a send arrived while a turn was attached and running.
        sent_while_running: Mutex<Vec<bool>>,
        running: std::sync::atomic::AtomicBool,
        /// Whether `session.fork` is answered, as a daemon listing
        /// `session_fork` does; each fork asked, `(source, title)`.
        can_fork: bool,
        forked: Mutex<Vec<(String, Option<String>)>>,
        undone: Mutex<Vec<ChatAgentUndoParams>>,
        /// The turns the stored session names, `(run, start)`.
        turns: Vec<(&'static str, u64)>,
        /// Each side question: its session, question, how many earlier
        /// exchanges it carried, and whether a turn was running.
        asked_aside: Mutex<Vec<(String, String, usize, bool)>>,
        /// Whether an attached turn runs until it is stopped, then ends as
        /// a stopped turn ends; each conversation whose turn was stopped.
        stoppable: bool,
        /// Whether the stopped turn had completed a tool call, so the
        /// daemon kept it (I-092, D33).
        keeps: bool,
        cancelled: Mutex<Vec<String>>,
        stop_asked: tokio::sync::Notify,
        /// Each stop whose answer was read: the daemon answers
        /// `cancel_turn` after the turn's stream ended.
        cancel_answered: Mutex<Vec<String>>,
        stream_ended: tokio::sync::Notify,
    }

    impl FakeDaemon {
        fn new(other_from: usize) -> Self {
            Self {
                known: true,
                other_from,
                other_running: true,
                latest_calls: Mutex::new(0),
                sent: Mutex::new(Vec::new()),
                attached: Mutex::new(Vec::new()),
                hold: Duration::ZERO,
                joins: None,
                sent_while_running: Mutex::new(Vec::new()),
                running: std::sync::atomic::AtomicBool::new(false),
                can_fork: true,
                forked: Mutex::new(Vec::new()),
                undone: Mutex::new(Vec::new()),
                turns: Vec::new(),
                asked_aside: Mutex::new(Vec::new()),
                stoppable: false,
                keeps: false,
                cancelled: Mutex::new(Vec::new()),
                stop_asked: tokio::sync::Notify::new(),
                cancel_answered: Mutex::new(Vec::new()),
                stream_ended: tokio::sync::Notify::new(),
            }
        }
    }

    fn delta(session_id: &str, cursor: u64, event: ChatAgentEvent) -> ChatSessionDelta {
        ChatSessionDelta {
            session_id: session_id.into(),
            cursor,
            reasoning: String::new(),
            content: String::new(),
            retry: None,
            event: Some(Box::new(event)),
        }
    }

    /// A daemon with no extension, for the tests that never type `/plugins`.
    #[async_trait]
    impl ExtensionGateway for FakeDaemon {
        async fn extensions(&self) -> CliResult<koteli_protocol::ExtensionListResult> {
            Ok(koteli_protocol::ExtensionListResult::default())
        }
    }

    /// A daemon with no MCP server, for the tests that never type `/mcp`.
    #[async_trait]
    impl McpGateway for FakeDaemon {
        async fn mcp(&self) -> CliResult<koteli_protocol::McpListResult> {
            Ok(koteli_protocol::McpListResult::default())
        }

        async fn approve_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
            Err(crate::error::CliError::InvalidInput(format!(
                "no server `{name}`"
            )))
        }

        async fn revoke_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
            Err(crate::error::CliError::InvalidInput(format!(
                "no server `{name}`"
            )))
        }
    }

    /// A daemon with no skill, for the tests that never type `/skills`.
    #[async_trait]
    impl SkillsGateway for FakeDaemon {
        async fn skills(&self) -> CliResult<koteli_protocol::SkillsListResult> {
            Ok(koteli_protocol::SkillsListResult::default())
        }
    }

    /// A daemon with nothing taught, for the tests that never type `/memory`.
    #[async_trait]
    impl TaughtMemoryGateway for FakeDaemon {
        async fn taught(&self) -> CliResult<Vec<koteli_protocol::TaughtItemSummary>> {
            Ok(Vec::new())
        }

        async fn remove_taught(
            &self,
            number: u32,
            _: &str,
        ) -> CliResult<koteli_protocol::MemoryRemoveResult> {
            Err(CliError::InvalidInput(format!("there is no item {number}")))
        }
    }

    #[async_trait]
    impl ConversationGateway for FakeDaemon {
        async fn list_conversations(&self) -> CliResult<SessionListResult> {
            Ok(SessionListResult::default())
        }

        async fn read_conversation(&self, id: &str) -> CliResult<SessionMessagesResult> {
            if !self.known {
                return Err(CliError::InvalidInput(format!(
                    "no session {id:?} is stored"
                )));
            }
            Ok(SessionMessagesResult {
                summary: SessionSummary {
                    session_id: id.into(),
                    title: Some("Fix the parser".into()),
                    created_at: String::new(),
                    updated_at: String::new(),
                    message_count: 2,
                    last_outcome: None,
                    retry_available: false,
                    unattended: None,
                    size_bytes: 0,
                    awaiting: None,
                    destructive_allowed: false,
                },
                messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
                offset: 0,
                failed_turn: None,
                turns: self
                    .turns
                    .iter()
                    .map(|(run, start)| koteli_protocol::SessionTurn {
                        run_id: (*run).to_owned(),
                        start: *start,
                    })
                    .collect(),
            })
        }

        async fn send_to_conversation(
            &self,
            params: SessionSendParams,
        ) -> CliResult<ChatSessionStartResult> {
            self.sent.lock().unwrap().push(params);
            let running = self.running.load(std::sync::atomic::Ordering::SeqCst);
            self.sent_while_running.lock().unwrap().push(running);
            Ok(ChatSessionStartResult {
                session_id: "own-1".into(),
                next_cursor: 0,
                status: ChatSessionStatus::Running,
                joined_task: self.joins.clone().filter(|_| running),
            })
        }

        async fn fork_conversation(
            &self,
            id: &str,
            title: Option<String>,
        ) -> CliResult<SessionSummary> {
            if !self.can_fork {
                return Err(CliError::Unsupported(
                    "this kotelid cannot fork a session; upgrade it".into(),
                ));
            }
            self.forked.lock().unwrap().push((id.into(), title.clone()));
            Ok(SessionSummary {
                session_id: "fork-1".into(),
                title,
                created_at: String::new(),
                updated_at: String::new(),
                message_count: 2,
                last_outcome: None,
                retry_available: false,
                unattended: None,
                size_bytes: 0,
                awaiting: None,
                destructive_allowed: false,
            })
        }

        async fn latest_turn(&self, _id: &str) -> CliResult<Option<LatestTurn>> {
            let mut calls = self.latest_calls.lock().unwrap();
            *calls += 1;
            // WHY here: the daemon's turn already runs when it is found.
            if *calls >= self.other_from && self.other_running && !self.hold.is_zero() {
                self.running
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok((*calls >= self.other_from).then(|| LatestTurn {
                session_id: "other-1".into(),
                running: self.other_running,
                oldest_cursor: 0,
            }))
        }
    }

    #[async_trait]
    impl crate::gateway::SideQuestionGateway for FakeDaemon {
        async fn side_question(
            &self,
            id: &str,
            question: &str,
            history: Vec<koteli_protocol::SideQuestionExchange>,
            deltas: mpsc::Sender<koteli_protocol::ChatStreamDelta>,
        ) -> CliResult<koteli_protocol::SessionSideQuestionResult> {
            let running = self.running.load(std::sync::atomic::Ordering::SeqCst);
            self.asked_aside.lock().unwrap().push((
                id.into(),
                question.into(),
                history.len(),
                running,
            ));
            let answer = format!("aside: {question}");
            let _ = deltas
                .send(koteli_protocol::ChatStreamDelta {
                    content: answer.clone(),
                    ..Default::default()
                })
                .await;
            Ok(koteli_protocol::SessionSideQuestionResult {
                answer,
                token_usage: 1,
            })
        }
    }

    #[async_trait]
    impl ChatAgentGateway for FakeDaemon {
        async fn start_agent_turn(
            &self,
            _: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            unreachable!("a resumed chat never imports its history")
        }
        async fn attach(
            &self,
            session_id: &str,
            cursor: u64,
            events: &[&str],
            deltas: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            self.attached.lock().unwrap().push((
                session_id.into(),
                cursor,
                events.iter().map(|name| (*name).to_owned()).collect(),
            ));
            let opening = ChatAgentEvent::UserMessage {
                messages: vec![ChatMessage::user("hello")],
                by_client: "client-2".into(),
            };
            self.running
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = deltas.send(delta(session_id, 0, opening)).await;
            if self.stoppable {
                self.stop_asked.notified().await;
                self.running
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                let reason = koteli_core::chat::STOPPED_REASON;
                self.stream_ended.notify_one();
                return Err(crate::error::CliError::OperationFailed(if self.keeps {
                    format!("{reason}: {}", koteli_core::chat::KEPT_NOTE)
                } else {
                    reason.to_owned()
                }));
            }
            tokio::time::sleep(self.hold).await;
            self.running
                .store(false, std::sync::atomic::Ordering::SeqCst);
            let _ = deltas
                .send(delta(session_id, 1, ChatAgentEvent::Done))
                .await;
            Ok(())
        }
        async fn confirm_agent_tool(
            &self,
            _: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            Ok(ChatAgentConfirmResult { delivered: true })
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
            self.cancel_answered
                .lock()
                .unwrap()
                .push(conversation_id.to_owned());
            Ok(())
        }
        async fn undo_agent_turn(
            &self,
            params: ChatAgentUndoParams,
        ) -> CliResult<ChatAgentUndoResult> {
            self.undone.lock().unwrap().push(params);
            Ok(ChatAgentUndoResult::default())
        }
    }

    /// Rows written where the test cannot see them, as the old `println!`
    /// lines were captured.
    fn quiet() -> ChatView<Vec<u8>> {
        ChatView::plain(Vec::new())
    }

    fn options() -> ResumeOptions {
        ResumeOptions {
            root: "/project".into(),
            allow_destructive: false,
            system_prompt: None,
            watch_every: Duration::from_millis(10),
            interrupt: Interrupt::Test(std::sync::Arc::new(tokio::sync::Notify::new())),
        }
    }

    /// Type `lines` into a chat resumed on `c1`, then end the input.
    async fn typed(daemon: &FakeDaemon, lines: &[&str]) {
        let (typed, received) = mpsc::channel(8);
        for line in lines {
            typed.send((*line).to_owned()).await.unwrap();
        }
        drop(typed);
        run_resumed_chat(
            daemon,
            "c1",
            &options(),
            &mut ForwardedLines(received),
            &mut quiet(),
        )
        .await
        .unwrap();
    }

    /// I-094 S2: `/fork <request>` copies the session and sends the request
    /// to the copy, titled after it; the chat goes on there.
    #[tokio::test]
    async fn a_fork_moves_the_chat_to_the_copy_and_sends_its_request_there() {
        let daemon = FakeDaemon::new(usize::MAX);

        typed(&daemon, &["/fork try it with a map", "and test it"]).await;

        assert_eq!(
            *daemon.forked.lock().unwrap(),
            vec![("c1".to_owned(), Some("try it with a map".to_owned()))]
        );
        let sent = daemon.sent.lock().unwrap();
        let to: Vec<_> = sent
            .iter()
            .map(|send| (send.session_id.as_str(), send.messages[0].content.as_str()))
            .collect();
        assert_eq!(
            to,
            vec![("fork-1", "try it with a map"), ("fork-1", "and test it")]
        );
    }

    /// I-101 N4: `/details`, the TUI's name, folds or shows the thinking as
    /// `/thinking` does, and sends nothing.
    #[tokio::test]
    async fn details_shows_the_thinking_as_thinking_does() {
        let daemon = FakeDaemon::new(usize::MAX);
        let (typed, received) = mpsc::channel(8);
        typed.send("/details".to_owned()).await.unwrap();
        drop(typed);
        let mut view = quiet();

        run_resumed_chat(
            &daemon,
            "c1",
            &options(),
            &mut ForwardedLines(received),
            &mut view,
        )
        .await
        .unwrap();

        assert!(daemon.sent.lock().unwrap().is_empty());
        let shown = String::from_utf8_lossy(view.written()).into_owned();
        assert!(shown.contains("thinking is shown in full"), "{shown}");
    }

    /// I-101 N1: Ctrl+C while a turn runs asks the daemon to stop it, and
    /// the chat goes on; the turn reads as stopped, not as failed, and says
    /// whether the daemon kept it (I-092, D33).
    #[tokio::test]
    async fn ctrl_c_stops_the_running_turn_and_the_chat_goes_on() {
        for (keeps, line) in [
            (true, "Stopped. What this turn changed is kept"),
            (false, "Stopped before a step was finished; say \"go on\""),
        ] {
            assert!(
                stopped_resumed_turn(keeps).await.contains(line),
                "keeps {keeps}: {line}"
            );
        }
    }

    /// What a resumed chat shows after Ctrl+C stops the turn it follows.
    async fn stopped_resumed_turn(keeps: bool) -> String {
        let mut daemon = FakeDaemon::new(usize::MAX);
        daemon.stoppable = true;
        daemon.keeps = keeps;
        let press = std::sync::Arc::new(tokio::sync::Notify::new());
        let mut options = options();
        options.interrupt = Interrupt::Test(press.clone());
        let (typed, received) = mpsc::channel(8);
        typed.send("fix the parser".to_owned()).await.unwrap();
        let mut lines = ForwardedLines(received);
        let mut view = quiet();

        let chat = run_resumed_chat(&daemon, "c1", &options, &mut lines, &mut view);
        let press_then_leave = async {
            while daemon.attached.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            press.notify_one();
            while daemon.cancelled.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            drop(typed);
        };
        let (ran, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(chat, press_then_leave)
        })
        .await
        .expect("the stopped turn ends and the chat goes on");
        ran.unwrap();

        assert_eq!(*daemon.cancelled.lock().unwrap(), ["c1"]);
        // WHY: a stop left unanswered on the control connection is read as
        // the next request's answer, which then fails (seen live).
        assert_eq!(*daemon.cancel_answered.lock().unwrap(), ["c1"]);
        String::from_utf8_lossy(view.written()).into_owned()
    }

    /// I-101 N1: at the prompt no turn runs, so Ctrl+C ends the chat, as it
    /// did before the chat caught it.
    #[tokio::test]
    async fn ctrl_c_at_the_prompt_ends_the_chat() {
        let daemon = FakeDaemon::new(usize::MAX);
        let press = std::sync::Arc::new(tokio::sync::Notify::new());
        let mut options = options();
        options.interrupt = Interrupt::Test(press.clone());
        let (_typing, received) = mpsc::channel(1);
        press.notify_one();

        tokio::time::timeout(
            Duration::from_secs(5),
            run_resumed_chat(
                &daemon,
                "c1",
                &options,
                &mut ForwardedLines(received),
                &mut quiet(),
            ),
        )
        .await
        .expect("a press at the prompt ends the chat")
        .unwrap();

        assert!(daemon.sent.lock().unwrap().is_empty());
    }

    /// I-101 S5: `/undo` after a stop asks the daemon for the stopped turn,
    /// kept or dropped: a dropped one still holds what a command the stop
    /// ended had changed (ADR-0025 Decision 4).
    #[tokio::test]
    async fn undo_after_a_stop_asks_the_daemon_for_the_stopped_turn() {
        for keeps in [true, false] {
            let mut daemon = FakeDaemon::new(usize::MAX);
            daemon.stoppable = true;
            daemon.keeps = keeps;
            let press = std::sync::Arc::new(tokio::sync::Notify::new());
            let mut options = options();
            options.interrupt = Interrupt::Test(press.clone());
            let (typed, received) = mpsc::channel(8);
            typed.send("fix the parser".to_owned()).await.unwrap();
            let mut lines = ForwardedLines(received);
            let mut view = quiet();

            let chat = run_resumed_chat(&daemon, "c1", &options, &mut lines, &mut view);
            let stop_then_undo = async {
                while daemon.attached.lock().unwrap().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                press.notify_one();
                while daemon.cancel_answered.lock().unwrap().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                // WHY: the chat looks for another client's turn only at its
                // prompt, so a new look says the stopped turn is behind it
                // and `/undo` is read as a command, not a line for the turn.
                let at_stop = *daemon.latest_calls.lock().unwrap();
                while *daemon.latest_calls.lock().unwrap() == at_stop {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                typed.send("/undo".to_owned()).await.unwrap();
                drop(typed);
            };
            let (ran, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(chat, stop_then_undo)
            })
            .await
            .expect("the chat takes /undo after the stop and ends");
            ran.unwrap();

            let undone: Vec<String> = daemon
                .undone
                .lock()
                .unwrap()
                .iter()
                .map(|params| params.session_id.clone())
                .collect();
            assert_eq!(undone, ["own-1"], "keeps {keeps}");
        }
    }

    /// A bare `/fork` sends nothing; the next line is the copy's first.
    #[tokio::test]
    async fn a_bare_fork_sends_nothing_and_the_next_line_goes_to_the_copy() {
        let daemon = FakeDaemon::new(usize::MAX);

        typed(&daemon, &["/fork", "next"]).await;

        assert_eq!(
            *daemon.forked.lock().unwrap(),
            vec![("c1".to_owned(), None)]
        );
        let sent = daemon.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].session_id, "fork-1");
        assert_eq!(sent[0].messages[0].content, "next");
    }

    /// A daemon that cannot fork leaves the chat where it was, and the
    /// request after `/fork` is not sent anywhere.
    #[tokio::test]
    async fn a_daemon_that_cannot_fork_leaves_the_chat_where_it_was() {
        let mut daemon = FakeDaemon::new(usize::MAX);
        daemon.can_fork = false;

        typed(&daemon, &["/fork try it with a map", "next"]).await;

        let sent = daemon.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "the fork's request was not sent");
        assert_eq!(sent[0].session_id, "c1");
        assert_eq!(sent[0].messages[0].content, "next");
    }

    /// Send `first` as a turn, then type `after` once that turn has ended
    /// and the chat waits for input again; the undos the daemon was asked.
    ///
    /// WHY wait: a line typed while a turn runs is sent into it, not read
    /// as a command.
    async fn undos_after_a_turn(after: &[&str]) -> Vec<ChatAgentUndoParams> {
        let daemon = FakeDaemon::new(usize::MAX);
        let (typed, received) = mpsc::channel(8);
        let mut lines = ForwardedLines(received);
        let drive = async {
            typed.send("first".to_owned()).await.unwrap();
            while daemon.attached.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // The chat asks for a turn another client started only while
            // it waits for input: the followed turn has ended.
            let asked = *daemon.latest_calls.lock().unwrap();
            while *daemon.latest_calls.lock().unwrap() <= asked {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            for line in after {
                typed.send((*line).to_owned()).await.unwrap();
            }
            drop(typed);
        };
        let (options, mut view) = (options(), quiet());
        let (chat, ()) = tokio::join!(
            run_resumed_chat(&daemon, "c1", &options, &mut lines, &mut view),
            drive
        );
        chat.unwrap();
        daemon.undone.lock().unwrap().clone()
    }

    /// T-496, live: in a chat opened again `/undo` said there was nothing to
    /// undo. It takes back the session's last turn, whichever client sent
    /// it, and past one a stop left nothing of (I-101 S5).
    #[tokio::test]
    async fn a_reopened_chat_undoes_the_turn_the_daemon_names() {
        for (turns, asked) in [
            (vec![("run-1", 0)], vec!["run-1"]),
            (vec![("run-1", 0), ("run-2", 2)], vec!["run-2", "run-1"]),
            (vec![("run-1", 0), ("run-2", 1)], vec!["run-2"]),
            (Vec::new(), Vec::new()),
        ] {
            let mut daemon = FakeDaemon::new(usize::MAX);
            daemon.turns = turns;

            typed(&daemon, &["/undo"]).await;

            let undone: Vec<_> = std::mem::take(&mut *daemon.undone.lock().unwrap())
                .into_iter()
                .map(|params| params.session_id)
                .collect();
            assert_eq!(undone, asked);
        }
    }

    /// The fork undoes only its own turns: a turn this terminal sent before
    /// it is not taken back from the copy; without the fork, it is.
    #[tokio::test]
    async fn after_a_fork_undo_does_not_reach_the_source_turns() {
        let undone = undos_after_a_turn(&["/undo"]).await;
        assert_eq!(undone.len(), 1, "the control: the turn is undone");
        assert_eq!(undone[0].conversation_id, "c1");

        assert!(undos_after_a_turn(&["/fork", "/undo"]).await.is_empty());
    }

    /// I-094 S3: `/btw` is asked aside, never sent as a message; a follow-up
    /// carries the panel's earlier exchange, and a message sent to the
    /// session starts the panel afresh.
    #[tokio::test]
    async fn btw_asks_aside_with_the_panel_and_a_message_closes_it() {
        let daemon = FakeDaemon::new(usize::MAX);

        typed(
            &daemon,
            &["/btw first?", "/btw second?", "go on", "/btw third?"],
        )
        .await;

        let asked: Vec<_> = daemon
            .asked_aside
            .lock()
            .unwrap()
            .iter()
            .map(|(id, question, history, _)| (id.clone(), question.clone(), *history))
            .collect();
        assert_eq!(
            asked,
            vec![
                ("c1".to_owned(), "first?".to_owned(), 0),
                ("c1".to_owned(), "second?".to_owned(), 1),
                ("c1".to_owned(), "third?".to_owned(), 0),
            ]
        );
        let sent: Vec<_> = daemon
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|send| send.messages[0].content.clone())
            .collect();
        assert_eq!(
            sent,
            vec!["go on".to_owned()],
            "no side question was sent as a message"
        );
    }

    /// Typed while a turn runs, `/btw` is asked at once and the turn goes on.
    #[tokio::test]
    async fn btw_typed_while_a_turn_runs_is_asked_at_once() {
        let mut daemon = FakeDaemon::new(1);
        daemon.hold = Duration::from_millis(300);
        let (typed, received) = mpsc::channel(4);
        typed.send("/btw what now?".into()).await.unwrap();
        typed.send("/exit".into()).await.unwrap();

        run_resumed_chat(
            &daemon,
            "c1",
            &options(),
            &mut ForwardedLines(received),
            &mut quiet(),
        )
        .await
        .unwrap();

        let asked = daemon.asked_aside.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].1, "what now?");
        assert!(asked[0].3, "asked while the followed turn ran");
        assert!(
            daemon.sent.lock().unwrap().is_empty(),
            "nothing sent to the turn"
        );
        assert_eq!(daemon.attached.lock().unwrap()[0].0, "other-1");
    }

    #[tokio::test]
    async fn a_line_typed_while_a_turn_runs_is_sent_into_it_at_once() {
        let mut daemon = FakeDaemon::new(1);
        daemon.hold = Duration::from_millis(200);
        daemon.joins = Some("task-1".into());
        let (typed, received) = mpsc::channel(4);
        typed
            .send("also handle the empty case".into())
            .await
            .unwrap();
        typed.send("/exit".into()).await.unwrap();

        run_resumed_chat(
            &daemon,
            "c1",
            &options(),
            &mut ForwardedLines(received),
            &mut quiet(),
        )
        .await
        .unwrap();

        let sent = daemon.sent.lock().unwrap();
        assert_eq!(sent[0].messages[0].content, "also handle the empty case");
        assert!(
            daemon.sent_while_running.lock().unwrap()[0],
            "sent while the followed turn ran, not after it"
        );
        assert_eq!(
            sent.len(),
            1,
            "/exit was held until the turn ended, then ended the chat"
        );
    }

    #[tokio::test]
    async fn a_resumed_turn_sends_only_its_new_message() {
        let daemon = FakeDaemon::new(usize::MAX);
        let (typed, received) = mpsc::channel(4);
        typed.send("next question".into()).await.unwrap();
        typed.send("/exit".into()).await.unwrap();

        run_resumed_chat(
            &daemon,
            "c1",
            &options(),
            &mut ForwardedLines(received),
            &mut quiet(),
        )
        .await
        .unwrap();

        let sent = daemon.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].session_id, "c1");
        assert_eq!(sent[0].messages.len(), 1, "the daemon holds the history");
        assert_eq!(sent[0].messages[0].content, "next question");
        let attached = daemon.attached.lock().unwrap();
        assert_eq!(attached[0].0, "own-1");
        assert_eq!(attached[0].2, ["user_message", "prompt_resolved", "prompt"]);
    }

    /// Another client's turn is shown while this terminal is idle, also
    /// one that finished between two checks (seen live: a quick answer).
    #[tokio::test]
    async fn a_turn_another_client_starts_is_followed_while_idle() {
        for other_running in [true, false] {
            // The first check finds nothing; a later one finds `other-1`.
            let mut daemon = FakeDaemon::new(2);
            daemon.other_running = other_running;
            let (typed, received) = mpsc::channel(4);
            let mut lines = ForwardedLines(received);
            let options = options();
            let mut view = quiet();
            let repl = run_resumed_chat(&daemon, "c1", &options, &mut lines, &mut view);
            let user = async {
                for _ in 0..500 {
                    if !daemon.attached.lock().unwrap().is_empty() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                typed.send("/exit".into()).await.unwrap();
            };

            let (ended, ()) = tokio::join!(repl, user);

            ended.unwrap();
            let attached = daemon.attached.lock().unwrap();
            assert_eq!(attached.len(), 1, "running={other_running}: {attached:?}");
            assert_eq!(attached[0].0, "other-1");
            assert!(daemon.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn an_unknown_conversation_is_invalid_input() {
        let mut daemon = FakeDaemon::new(usize::MAX);
        daemon.known = false;
        let (_typed, received) = mpsc::channel(1);

        let error = run_resumed_chat(
            &daemon,
            "nope",
            &options(),
            &mut ForwardedLines(received),
            &mut quiet(),
        )
        .await
        .unwrap_err();

        assert_eq!(error.exit_status(), 2);
    }

    #[test]
    fn resuming_shows_the_last_messages_with_text() {
        let mut messages = vec![ChatMessage::user("ignored, too old")];
        for n in 0..4 {
            messages.push(ChatMessage::user(format!("q{n}")));
            messages.push(ChatMessage::assistant(""));
            messages.push(ChatMessage::assistant(format!("a{n}")));
        }

        let shown = resumed_lines(&messages);

        assert_eq!(shown, ["> q1", "a1", "> q2", "a2", "> q3", "a3"]);
    }

    /// Live on rc.2 (T-494) the request of a turn that died was not shown,
    /// nor how to go on with it.
    #[tokio::test]
    async fn resuming_shows_the_request_that_was_not_finished_and_how_to_go_on() {
        let resumed = FakeDaemon::new(0).read_conversation("c1").await.unwrap();
        assert!(unfinished_lines(&resumed).is_empty());
        let stored = |outcome, prepared: &[&str], checkpoint_len| {
            let mut stored = resumed.clone();
            stored.summary.last_outcome = Some(outcome);
            stored.failed_turn = Some(koteli_protocol::ChatFailedTurn {
                prepared: prepared.iter().copied().map(ChatMessage::user).collect(),
                turn_start: 2,
                checkpoint_len,
                retry_allowed: true,
            });
            stored
        };
        let go_on = "(stopped before it was finished; say \"go on\" to continue)";
        for (outcome, prepared, len, shown) in [
            (
                SessionOutcome::Cancelled,
                &["add notes"][..],
                2,
                &["> add notes", go_on][..],
            ),
            (
                SessionOutcome::Interrupted,
                &["add notes"],
                2,
                &["> add notes", go_on],
            ),
            (SessionOutcome::Cancelled, &[], 5, &[go_on]),
            (
                SessionOutcome::Failed,
                &["add notes"],
                2,
                &[
                    "> add notes",
                    "(it failed; send the message again to retry)",
                ],
            ),
            (
                SessionOutcome::Failed,
                &[],
                5,
                &["(it failed partway; say \"go on\" to continue)"],
            ),
            (SessionOutcome::Running, &["add notes"], 2, &[]),
            (SessionOutcome::Completed, &["add notes"], 2, &[]),
        ] {
            assert_eq!(
                unfinished_lines(&stored(outcome, prepared, len)),
                shown,
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn a_task_notice_is_shown_as_a_notice_not_as_the_users_words() {
        let mut notice = ChatMessage::user_instruction(
            "Task t-1 waits for your approval",
            koteli_protocol::TASK_NOTICE_SOURCE,
        );
        notice.trust = koteli_shared::context::ContextTrust::UntrustedData;

        let shown = resumed_lines(&[ChatMessage::user("fix it"), notice]);

        assert_eq!(shown, ["> fix it", "· Task t-1 waits for your approval"]);
    }
}
