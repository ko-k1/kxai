//! `koteli-cli chat --resume <id>`: chat on a conversation the running
//! daemon keeps, beside any other client on it (ADR-0015).

use std::collections::HashSet;
use std::time::Duration;

use koteli_protocol::{
    ChatAgentUndoParams, ChatMessage, ChatRole, ConversationGetResult, ConversationSendParams,
    EVENT_PROMPT, EVENT_PROMPT_RESOLVED, EVENT_USER_MESSAGE,
};
use koteli_shared::context::truncate_chars;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::error::CliResult;
use crate::gateway::{ChatAgentGateway, ConversationGateway};

use super::render::ForwardedLines;
use super::session::render_deltas_as;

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
}

/// Run the REPL on `conversation_id` until `/exit` or the end of input.
///
/// Each turn sends only its new message; the daemon holds the history.
/// While waiting for input, a turn another client sends on the
/// conversation is shown, who sent it included, running or just finished.
pub(super) async fn run_resumed_chat(
    gateway: &(impl ChatAgentGateway + ConversationGateway),
    conversation_id: &str,
    options: &ResumeOptions,
    lines: &mut ForwardedLines,
) -> CliResult<()> {
    let stored = gateway.read_conversation(conversation_id).await?;
    print_resumed(&stored);
    // The turns already shown or followed: never shown twice.
    let mut seen = HashSet::new();
    // This terminal's turns, newest last, for `/undo`.
    let mut own_turns: Vec<String> = Vec::new();
    if let Some(turn) = gateway.latest_turn(conversation_id).await? {
        seen.insert(turn.session_id.clone());
        if turn.running {
            println!("(a turn is running on this conversation; following it)");
            follow(gateway, &turn.session_id, turn.oldest_cursor, lines, false).await;
        }
    }
    let mut prompted = false;
    loop {
        if !prompted {
            print!("\n> ");
            tokio::io::stdout().flush().await?;
            prompted = true;
        }
        tokio::select! {
            line = lines.0.recv() => {
                prompted = false;
                let Some(line) = line else { break };
                let input = line.trim();
                match input {
                    "" => continue,
                    "/exit" | "/quit" => break,
                    "/help" => {
                        println!("/exit    Exit chat (the conversation stays in the daemon)");
                        println!("/undo    Take back this terminal's last turn");
                        println!("/help    Show this message");
                        continue;
                    }
                    "/undo" => {
                        println!("{}", undo_own_turn(gateway, conversation_id, &mut own_turns).await);
                        continue;
                    }
                    _ => {}
                }
                let started = gateway
                    .send_to_conversation(ConversationSendParams {
                        conversation_id: conversation_id.to_owned(),
                        root: options.root.clone(),
                        messages: vec![ChatMessage::user(input)],
                        system_prompt: options.system_prompt.clone(),
                        allow_destructive: options.allow_destructive,
                        ..ConversationSendParams::default()
                    })
                    .await?;
                // WHY no follow: the message joined a running task and
                // started no turn of its own (I-063 S2).
                if let Some(task) = &started.joined_task {
                    println!("{}", joined_line(task));
                    continue;
                }
                seen.insert(started.session_id.clone());
                own_turns.push(started.session_id.clone());
                follow(gateway, &started.session_id, started.next_cursor, lines, true).await;
            }
            () = tokio::time::sleep(options.watch_every) => {
                let Some(turn) = gateway.latest_turn(conversation_id).await? else {
                    continue;
                };
                // WHY finished turns too: a quick turn can start and end
                // between two checks; attaching replays what is kept.
                if seen.insert(turn.session_id.clone()) {
                    prompted = false;
                    follow(gateway, &turn.session_id, turn.oldest_cursor, lines, false).await;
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
async fn follow(
    gateway: &(impl ChatAgentGateway + ConversationGateway),
    session_id: &str,
    cursor: u64,
    lines: &mut ForwardedLines,
    own_turn: bool,
) {
    let (tx, mut rx) = mpsc::channel(super::session::DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach_with_events(
        session_id,
        cursor,
        &[EVENT_USER_MESSAGE, EVENT_PROMPT_RESOLVED, EVENT_PROMPT],
        tx,
    );
    let render = render_deltas_as(gateway, session_id, &mut rx, lines, own_turn);
    let (attached, rendered) = tokio::join!(attach, render);
    if let Err(error) = rendered.and(attached) {
        eprintln!("\n{error}");
    }
    println!();
}

/// `/undo`: the daemon takes back the turn's files and its messages.
async fn undo_own_turn(
    gateway: &impl ChatAgentGateway,
    conversation_id: &str,
    own_turns: &mut Vec<String>,
) -> String {
    let Some(session_id) = own_turns.last().cloned() else {
        return "Nothing this terminal sent to undo.".into();
    };
    let params = ChatAgentUndoParams {
        conversation_id: conversation_id.to_owned(),
        session_id,
    };
    match gateway.undo_agent_turn(params).await {
        Ok(result) => {
            own_turns.pop();
            if result.reverted.is_empty() {
                "Took back the last turn; it changed no files.".into()
            } else {
                format!(
                    "Took back the last turn and restored {}.",
                    result.reverted.join(", ")
                )
            }
        }
        Err(error) => format!("Undo refused ({error}); nothing was undone."),
    }
}

/// The resumed conversation: its title and its last few messages.
fn print_resumed(stored: &ConversationGetResult) {
    let title = stored.summary.title.as_deref().unwrap_or("(untitled)");
    println!(
        "Resumed \"{title}\" · {} messages",
        stored.summary.message_count
    );
    for line in resumed_lines(&stored.messages) {
        println!("{line}");
    }
    if stored.summary.retry_available {
        println!("(its last turn did not finish; another client can retry it)");
    }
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
        ConversationListResult, ConversationSummary,
    };

    use super::*;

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
        sent: Mutex<Vec<ConversationSendParams>>,
        attached: Mutex<Vec<(String, u64, Vec<String>)>>,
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

    #[async_trait]
    impl ConversationGateway for FakeDaemon {
        async fn list_conversations(&self) -> CliResult<ConversationListResult> {
            Ok(ConversationListResult::default())
        }

        async fn read_conversation(&self, id: &str) -> CliResult<ConversationGetResult> {
            if !self.known {
                return Err(CliError::InvalidInput(format!(
                    "no conversation {id:?} is stored"
                )));
            }
            Ok(ConversationGetResult {
                summary: ConversationSummary {
                    conversation_id: id.into(),
                    title: Some("Fix the parser".into()),
                    created_at: String::new(),
                    updated_at: String::new(),
                    message_count: 2,
                    last_outcome: None,
                    retry_available: false,
                    unattended: None,
                    size_bytes: 0,
                    awaiting: None,
                },
                messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
                offset: 0,
                failed_turn: None,
            })
        }

        async fn send_to_conversation(
            &self,
            params: ConversationSendParams,
        ) -> CliResult<ChatSessionStartResult> {
            self.sent.lock().unwrap().push(params);
            Ok(ChatSessionStartResult {
                session_id: "own-1".into(),
                next_cursor: 0,
                status: ChatSessionStatus::Running,
                joined_task: None,
            })
        }

        async fn latest_turn(&self, _id: &str) -> CliResult<Option<LatestTurn>> {
            let mut calls = self.latest_calls.lock().unwrap();
            *calls += 1;
            Ok((*calls >= self.other_from).then(|| LatestTurn {
                session_id: "other-1".into(),
                running: self.other_running,
                oldest_cursor: 0,
            }))
        }

        async fn attach_with_events(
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
            for (cursor, event) in [(0, opening), (1, ChatAgentEvent::Done)] {
                let _ = deltas.send(delta(session_id, cursor, event)).await;
            }
            Ok(())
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
        async fn attach_session(
            &self,
            _: &str,
            _: u64,
            _: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            unreachable!("a resumed chat attaches asking for the shared events")
        }
        async fn confirm_agent_tool(
            &self,
            _: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            Ok(ChatAgentConfirmResult { delivered: true })
        }
        async fn cancel_turn(&self, _: &str) -> CliResult<()> {
            Ok(())
        }
        async fn undo_agent_turn(&self, _: ChatAgentUndoParams) -> CliResult<ChatAgentUndoResult> {
            Ok(ChatAgentUndoResult::default())
        }
    }

    fn options() -> ResumeOptions {
        ResumeOptions {
            root: "/project".into(),
            allow_destructive: false,
            system_prompt: None,
            watch_every: Duration::from_millis(10),
        }
    }

    #[tokio::test]
    async fn a_resumed_turn_sends_only_its_new_message() {
        let daemon = FakeDaemon::new(usize::MAX);
        let (typed, received) = mpsc::channel(4);
        typed.send("next question".into()).await.unwrap();
        typed.send("/exit".into()).await.unwrap();

        run_resumed_chat(&daemon, "c1", &options(), &mut ForwardedLines(received))
            .await
            .unwrap();

        let sent = daemon.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].conversation_id, "c1");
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
            let repl = run_resumed_chat(&daemon, "c1", &options, &mut lines);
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

        let error = run_resumed_chat(&daemon, "nope", &options(), &mut ForwardedLines(received))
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
