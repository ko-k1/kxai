//! How each chat event reaches the terminal.
//!
//! WHY: the REPL loop owns input/turn scheduling while this module owns
//! per-event terminal rendering; retry delays and confirmation prompts change
//! for UX reasons, turn scheduling changes for protocol reasons.

use koteli_protocol::{ChatAgentEvent, ChatConfirmationAction, PromptKind};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use koteli_protocol::wording::{slash, undo};

use super::composer::SlashCommand;
use super::transcript::ChatView;
use crate::error::{CliError, CliResult};

/// A decision the daemon is still holding open, addressed by `confirmation_id`.
///
/// WHY: the reply channel lives in the daemon beside the paused tool call, so
/// rendering cannot answer directly. Returning the answer keeps this module
/// free of the gateway, and keeps the REPL the only place that talks to it.
pub(super) struct ConfirmationAnswer {
    pub(super) confirmation_id: String,
    pub(super) action: ChatConfirmationAction,
}

/// The commands the input box lists and completes as they are typed, and
/// `/help` lists. A command the TUI or the GUI also has takes their words
/// ([`slash`], I-101 N7).
pub(super) const COMMANDS: &[SlashCommand] = &[
    SlashCommand::new("/help", "", slash::HELP),
    SlashCommand::new("/undo", "", slash::UNDO),
    SlashCommand::new(
        "/thinking",
        "",
        "Show the model's thinking in full, or fold it to one row (also /details)",
    ),
    SlashCommand::new("/skills", "", slash::SKILLS),
    SlashCommand::new("/mcp", "", slash::MCP),
    SlashCommand::new("/plugins", "", slash::PLUGINS),
    SlashCommand::new("/memory", "", slash::MEMORY),
    SlashCommand::new("/btw", "<question>", slash::BTW),
    SlashCommand::new("/fork", "[request]", slash::FORK),
    SlashCommand::new("/exit", "", slash::EXIT),
];

/// The REPL's commands. A resumed chat's `/exit` leaves a session the daemon
/// keeps.
pub(super) fn commands(resumed: bool) -> Vec<SlashCommand> {
    COMMANDS
        .iter()
        .map(|command| match command.name {
            "/exit" if resumed => SlashCommand {
                about: "Leave koteli; the session stays in the daemon",
                ..*command
            },
            _ => *command,
        })
        .collect()
}

/// `/help`: the REPL's commands.
pub(super) fn help_text(resumed: bool) -> String {
    commands(resumed)
        .iter()
        .map(|command| format!("{:<22}{}", command.usage(), command.about))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The line `/undo` prints once the daemon took a turn back, in the words
/// the TUI shows (I-101 M1).
pub(super) fn undo_line(result: &koteli_protocol::ChatAgentUndoResult) -> String {
    let mut line = undo::taken_back(&result.reverted);
    if result.delegated_kept {
        line.push(' ');
        line.push_str(undo::DELEGATED_KEPT);
    }
    // WHY named (ADR-0025 Decision 3, I-098 S7): the user should not take a
    // change for undone that no snapshot held.
    for note in &result.not_taken_back {
        line.push('\n');
        line.push_str(&undo::not_taken_back(note));
    }
    line
}

/// Whether `/undo` of a turn a stop dropped took nothing back, so the turn
/// before it is the one to take back (I-101 S5).
///
/// WHY files, a delegation, and notes only: the daemon keeps a turn's undo
/// record only when the turn changed files, delegated, or left a note, and
/// answers an undo without one with none of them (`UndoStore::undo`). The
/// conversation it trims to the turn's start, as the store marks every turn
/// as it starts, held nothing of a dropped turn, so that trim changed
/// nothing.
pub(super) fn left_nothing(result: &koteli_protocol::ChatAgentUndoResult) -> bool {
    result.reverted.is_empty() && !result.delegated_kept && result.not_taken_back.is_empty()
}

/// The line `/undo` prints when the daemon refused it or was not reached:
/// a daemon too old to undo is named as the TUI names it.
pub(super) fn undo_refused_line(error: &crate::error::CliError) -> String {
    match error {
        crate::error::CliError::Unsupported(_) => undo::UNSUPPORTED.to_owned(),
        error => undo::refused(&error.to_string(), &[]),
    }
}

/// The line a provider retry shows.
///
/// WHY shown: a turn waiting out a provider outage can sit for minutes, and
/// silence reads as a hang.
pub(crate) fn retry_line(status: &koteli_protocol::ChatRetryStatus) -> String {
    format!(
        "retrying {}/{} in {} · {}",
        status.attempt,
        status.max_attempts,
        format_retry_delay(status.delay_ms),
        status.message
    )
}

fn format_retry_delay(delay_ms: u64) -> String {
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

    /// Whether the turn these answers are for was stopped (I-101 N1): an
    /// answer read after is not sent, for no prompt waits on it.
    fn stopped(&self) -> bool {
        false
    }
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

/// Read the answer to the question just asked. A read the stop cut short
/// leaves the line open: the terminal echoed `^C`, not an Enter, so the
/// next row starts below the question.
async fn read_answer<W: std::io::Write>(
    view: &mut ChatView<W>,
    input: &mut (impl AnswerInput + ?Sized),
) -> std::io::Result<String> {
    let answer = input.read_answer().await?;
    if !input.stopped() {
        view.answered(&answer)?;
    }
    Ok(answer)
}

/// Render one agent step, reading a confirmation answer from `input` when the
/// step asks for one.
///
/// `input` is the REPL's own reader: a second reader over the same stdin would
/// buffer lines the other never sees.
pub(super) async fn render_chat_event<W: std::io::Write>(
    event: ChatAgentEvent,
    view: &mut ChatView<W>,
    input: &mut impl AnswerInput,
) -> CliResult<Option<ConfirmationAnswer>> {
    match event {
        ChatAgentEvent::Retry(status) => {
            if status.reset_partial {
                view.discard_partial();
                view.warn("[discarded partial output]")?;
            }
            view.warn(&retry_line(&status))?;
        }
        ChatAgentEvent::Token { text } => view.token(&text)?,
        ChatAgentEvent::ThoughtDelta { text } => view.thought_delta(&text)?,
        ChatAgentEvent::ThoughtCompleted { text, .. } => view.thought_completed(&text)?,
        ChatAgentEvent::ToolCallMade { id, name, args } => view.tool_call(&id, &name, args)?,
        ChatAgentEvent::ToolSuccess { id, output } => view.tool_success(&id, &output)?,
        ChatAgentEvent::ToolError { id, name, error } => view.tool_error(&id, &name, &error)?,
        // WHY no task label for an agent's step: an agent is no task, and
        // its lines already name it (`agent 2: …`) where several run.
        ChatAgentEvent::ToolProgress {
            task_id,
            text,
            call_id,
        } => {
            let line = match call_id {
                Some(call) if view.runs_agent(&call) => text,
                _ => crate::output::format::progress_line(&task_id, &text),
            };
            view.progress(&line)?;
        }
        // The live block is a TUI design; the CLI shows the result's row.
        ChatAgentEvent::ToolOutput { .. } => {}
        ChatAgentEvent::ConfirmRequest { id, details, .. } => {
            view.ask(&id, "", &details, CONFIRMATION_HINT)?;
            let answer = read_answer(view, input).await?;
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
            view.ask(&id, &title, &details, prompt_hint(&kind))?;
            let answer = read_answer(view, input).await?;
            return Ok(Some(ConfirmationAnswer {
                confirmation_id: id,
                action: prompt_answer(&kind, &answer),
            }));
        }
        ChatAgentEvent::TokenUsage { tokens } => view.token_usage(tokens),
        ChatAgentEvent::LlmCallCompleted(_) => {}
        ChatAgentEvent::ContextWarning {
            estimated_tokens,
            percent,
        } => view.warn(&format!(
            "warning: context at {percent}% ({estimated_tokens} estimated tokens)"
        ))?,
        // History is the REPL's concern, not the terminal's.
        ChatAgentEvent::Transcript { .. } => {}
        ChatAgentEvent::Done => view.done()?,
        // WHY not here: whether to show them depends on whose turn and whose
        // answer it was, which the REPL knows (`session.rs`).
        ChatAgentEvent::UserMessage { .. } | ChatAgentEvent::PromptResolved { .. } => {}
        // WHY ignored: the CLI neither sends into a running turn nor asks
        // for the event, so the daemon never sends it one.
        ChatAgentEvent::MessageJoined { .. } => {}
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
    /// I-101 S5: no command the box lists, nor an alias a chat takes, runs a
    /// skill of its name, and `/skills` says the command keeps the name.
    #[test]
    fn every_chat_command_keeps_its_name_over_a_skills() {
        use crate::commands::skills::{CHAT_COMMANDS, render, skill_of};
        let names = super::COMMANDS
            .iter()
            .map(|command| command.name)
            .chain(["/details", "/quit"]);
        for name in names {
            assert_eq!(
                skill_of(&format!("{name} now"), CHAT_COMMANDS),
                None,
                "{name}"
            );
            let skill = koteli_protocol::SkillSummary {
                name: name[1..].into(),
                scope: "user".into(),
                folder: format!("/home/u/.agents/skills/{}", &name[1..]),
                description: "A skill.".into(),
                model_invocable: true,
            };
            let listing = koteli_protocol::SkillsListResult {
                skills: vec![skill],
                ..Default::default()
            };
            let shown = render(&listing, CHAT_COMMANDS);
            let kept = format!("(the command {name} keeps the name)");
            assert!(shown.contains(&kept), "{name}: {shown}");
        }
    }

    /// I-098 S7: `/undo` names each change it could not take back.
    #[test]
    fn the_undo_line_names_what_it_could_not_take_back() {
        let result = koteli_protocol::ChatAgentUndoResult {
            reverted: vec!["src/lib.rs".into()],
            not_taken_back: vec![
                "what its commands changed, as git is not on the PATH".into(),
                "what its commands did to files .gitignore or the agent policy hides, such as .env or target/".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            super::undo_line(&result),
            "Took back the last turn and restored src/lib.rs.\n\
             Not taken back: what its commands changed, as git is not on the PATH.\n\
             Not taken back: what its commands did to files .gitignore or the agent policy hides, such as .env or target/."
        );
    }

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

    /// ADR-0024 Decision 7: an agent's steps show under its `agent` call,
    /// which names its prompt, with no task label; a delegated task's
    /// lines keep theirs.
    #[tokio::test]
    async fn an_agents_steps_show_under_its_call_without_a_task_label() {
        use koteli_shared::id::TaskId;

        let mut view = ChatView::plain(Vec::new());
        let mut input: &[u8] = b"";
        let events = [
            ChatAgentEvent::ToolCallMade {
                id: "call-1".into(),
                name: "agent".into(),
                args: serde_json::json!({"kind": "explore", "prompt": "where is the count kept?"}),
            },
            ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "read_file src/count.rs".into(),
                call_id: Some("call-1".into()),
            },
            ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "worker thinking".into(),
                call_id: Some("call-2".into()),
            },
            ChatAgentEvent::ToolSuccess {
                id: "call-1".into(),
                output: "The count is kept in src/count.rs.".into(),
            },
        ];
        for event in events {
            render_chat_event(event, &mut view, &mut input)
                .await
                .unwrap();
        }

        let written = String::from_utf8(view.written().clone()).unwrap();
        assert!(
            written.contains("  … read_file src/count.rs\n"),
            "{written}"
        );
        assert!(written.contains("  … [task …"), "{written}");
        assert!(
            written.contains("agent where is the count kept?"),
            "{written}"
        );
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
            &mut ChatView::plain(Vec::new()),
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
        let allowed = render_chat_event(request(), &mut ChatView::plain(Vec::new()), &mut yes)
            .await
            .unwrap()
            .expect("a confirm request must produce an answer");
        let mut closed: &[u8] = b"";
        let denied = render_chat_event(request(), &mut ChatView::plain(Vec::new()), &mut closed)
            .await
            .unwrap()
            .expect("a closed input still answers");

        assert_eq!(allowed.confirmation_id, "c1");
        assert_eq!(allowed.action, ChatConfirmationAction::AllowOnce);
        // Exactly one line consumed: the rest belongs to the REPL.
        assert_eq!(yes, b"left for the next prompt\n");
        assert_eq!(denied.action, ChatConfirmationAction::Deny);
    }

    /// I-101 N1: a question the stop cut short was never answered, so the
    /// terminal echoed `^C`, not an Enter: the stop's line starts its own
    /// row instead of following the question.
    #[tokio::test]
    async fn a_question_the_stop_cut_short_leaves_its_line_open() {
        use super::super::interrupt::{Stop, StoppableAnswers, Stopped};

        let stop = Stop::default();
        stop.raise();
        let mut typed: &[u8] = b"y\n";
        let mut answers = StoppableAnswers::new(&mut typed, stop);
        let mut view = ChatView::on_terminal(Vec::new(), 80);

        render_chat_event(
            ChatAgentEvent::ConfirmRequest {
                id: "c1".into(),
                name: "bash".into(),
                details: "ls".into(),
            },
            &mut view,
            &mut answers,
        )
        .await
        .unwrap();
        view.note(&Stopped::Dropped.line()).unwrap();

        let written = String::from_utf8(view.written().clone()).unwrap();
        assert!(
            written.lines().any(|line| line.starts_with("Stopped ")),
            "the stop's line follows the question: {written:?}"
        );
        assert_eq!(typed, b"y\n", "a stopped turn reads no answer");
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
