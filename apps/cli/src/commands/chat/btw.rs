//! `/btw` in `koteli-cli chat` (I-094, ADR-0022 Decisions 1 and 2): a side
//! question answered from the session, shown as a marked block apart from
//! the turns, and never added to its conversation.

use std::io::Write;

use koteli_protocol::{ChatStreamDelta, SideQuestionExchange};
use tokio::sync::mpsc;

use crate::gateway::SideQuestionGateway;

use super::interrupt::Interrupt;

/// How the answer's lines are set off from the turns.
const ANSWER_INDENT: &str = "  ";

/// What `input` asks of `/btw`: `None` when it is not `/btw`; else the
/// question, `None` for a bare `/btw`.
///
/// WHY the word alone: a message such as `/btwx` is not the command.
pub(super) fn btw_line(input: &str) -> Option<Option<String>> {
    let rest = input.strip_prefix("/btw")?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let question = rest.trim();
    Some((!question.is_empty()).then(|| question.to_owned()))
}

/// The line a bare `/btw` prints.
pub(super) const BTW_USAGE: &str =
    "Usage: /btw <question>: ask aside; the answer is not added to this conversation.";

/// The side questions asked since the last message sent to the session,
/// which a follow-up is sent with.
#[derive(Debug, Default)]
pub(super) struct SidePanel {
    exchanges: Vec<SideQuestionExchange>,
}

impl SidePanel {
    /// The session went on: a later side question starts a panel of its own.
    pub(super) fn close(&mut self) {
        self.exchanges.clear();
    }

    /// Ask `question` aside of `conversation_id`, writing the answer to `out`
    /// as it arrives, set off under a `btw ›` row; a refusal is written as
    /// one line, and the chat goes on either way. A press stops the question
    /// (I-101 N1): its request closes, which stops its model call
    /// (ADR-0022), and nothing is kept of it.
    pub(super) async fn ask(
        &mut self,
        gateway: &impl SideQuestionGateway,
        conversation_id: &str,
        question: String,
        out: &mut impl Write,
        interrupt: &Interrupt,
    ) {
        let _ = writeln!(out, "btw › {question}");
        let _ = out.flush();
        let (deltas, mut received) = mpsc::channel::<ChatStreamDelta>(64);
        let asked =
            gateway.side_question(conversation_id, &question, self.exchanges.clone(), deltas);
        let mut at_line_start = true;
        let mut streamed = String::new();
        let show = async {
            while let Some(delta) = received.recv().await {
                for ch in delta.content.chars() {
                    if at_line_start {
                        let _ = out.write_all(ANSWER_INDENT.as_bytes());
                    }
                    let mut buffer = [0; 4];
                    let _ = out.write_all(ch.encode_utf8(&mut buffer).as_bytes());
                    at_line_start = ch == '\n';
                }
                streamed.push_str(&delta.content);
                let _ = out.flush();
            }
        };
        let answered = tokio::select! {
            (answered, ()) = async { tokio::join!(asked, show) } => answered,
            () = interrupt.pressed() => {
                if !at_line_start {
                    let _ = writeln!(out);
                }
                let _ = writeln!(out, "{ANSWER_INDENT}Not answered: stopped.");
                let _ = out.flush();
                return;
            }
        };
        match answered {
            Ok(result) => {
                // WHY: a provider that sent no deltas still answered whole.
                if streamed.is_empty() && !result.answer.is_empty() {
                    for line in result.answer.lines() {
                        let _ = writeln!(out, "{ANSWER_INDENT}{line}");
                    }
                } else if !at_line_start {
                    let _ = writeln!(out);
                }
                self.exchanges.push(SideQuestionExchange {
                    question,
                    answer: result.answer,
                });
            }
            Err(error) => {
                if !at_line_start {
                    let _ = writeln!(out);
                }
                let _ = writeln!(out, "{ANSWER_INDENT}Not answered: {error}");
            }
        }
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    /// I-101 N6: the answer stays out of the conversation, in the words
    /// `/btw` is listed with.
    #[test]
    fn the_usage_line_says_the_answer_stays_out_of_the_conversation() {
        assert!(
            super::BTW_USAGE.ends_with("the answer is not added to this conversation."),
            "{}",
            super::BTW_USAGE
        );
    }

    use super::*;
    use crate::error::{CliError, CliResult};
    use koteli_protocol::SessionSideQuestionResult;

    /// A Ctrl+C nobody presses.
    fn unpressed() -> Interrupt {
        Interrupt::Test(std::sync::Arc::new(tokio::sync::Notify::new()))
    }

    /// Starts answering, then never finishes: a slow model.
    struct NeverDone;

    #[async_trait::async_trait]
    impl SideQuestionGateway for NeverDone {
        async fn side_question(
            &self,
            _id: &str,
            _question: &str,
            _history: Vec<SideQuestionExchange>,
            deltas: mpsc::Sender<ChatStreamDelta>,
        ) -> CliResult<SessionSideQuestionResult> {
            let _ = deltas
                .send(ChatStreamDelta {
                    content: "Looking at".into(),
                    ..Default::default()
                })
                .await;
            std::future::pending().await
        }
    }

    /// I-101 N1: Ctrl+C stops a side question still being answered: what
    /// it streamed ends on a line of its own, and nothing is kept of it.
    #[tokio::test]
    async fn ctrl_c_stops_a_side_question_and_keeps_nothing() {
        let press = std::sync::Arc::new(tokio::sync::Notify::new());
        let interrupt = Interrupt::Test(press.clone());
        let mut panel = SidePanel::default();
        let mut out = Vec::new();

        let asked = panel.ask(&NeverDone, "s1", "why?".into(), &mut out, &interrupt);
        let pressed = async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            press.notify_one();
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(asked, pressed)
        })
        .await
        .expect("a press ends the side question");

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "btw › why?\n  Looking at\n  Not answered: stopped.\n"
        );
        assert!(panel.exchanges.is_empty());
    }

    /// Streams its answer in two deltas, or refuses every question.
    struct Answering {
        refuse: bool,
    }

    #[async_trait::async_trait]
    impl SideQuestionGateway for Answering {
        async fn side_question(
            &self,
            _id: &str,
            _question: &str,
            history: Vec<SideQuestionExchange>,
            deltas: mpsc::Sender<ChatStreamDelta>,
        ) -> CliResult<SessionSideQuestionResult> {
            if self.refuse {
                return Err(CliError::Unsupported("this kotelid cannot answer".into()));
            }
            for part in ["src/a.rs\n", "and src/b.rs"] {
                let _ = deltas
                    .send(ChatStreamDelta {
                        content: part.into(),
                        ..Default::default()
                    })
                    .await;
            }
            Ok(SessionSideQuestionResult {
                answer: format!("src/a.rs\nand src/b.rs ({} earlier)", history.len()),
                token_usage: 1,
            })
        }
    }

    /// The answer is set off under its question, each line indented, and
    /// kept for a follow-up; a refusal is one line and keeps nothing.
    #[tokio::test]
    async fn the_answer_is_a_marked_block_and_a_refusal_one_line() {
        let mut panel = SidePanel::default();
        let mut out = Vec::new();

        panel
            .ask(
                &Answering { refuse: false },
                "s1",
                "which files?".into(),
                &mut out,
                &unpressed(),
            )
            .await;

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "btw › which files?\n  src/a.rs\n  and src/b.rs\n"
        );
        assert_eq!(panel.exchanges.len(), 1);

        let mut out = Vec::new();
        panel
            .ask(
                &Answering { refuse: true },
                "s1",
                "and now?".into(),
                &mut out,
                &unpressed(),
            )
            .await;
        let shown = String::from_utf8(out).unwrap();
        assert!(
            shown.starts_with("btw › and now?\n  Not answered: "),
            "{shown}"
        );
        assert_eq!(panel.exchanges.len(), 1, "a refusal keeps nothing");
        panel.close();
        assert!(panel.exchanges.is_empty());
    }

    #[test]
    fn btw_is_the_word_with_or_without_a_question() {
        assert_eq!(btw_line("/btw"), Some(None));
        assert_eq!(btw_line("/btw  "), Some(None));
        assert_eq!(
            btw_line("/btw which files?"),
            Some(Some("which files?".to_owned()))
        );
        assert_eq!(btw_line("/btwx"), None);
        assert_eq!(btw_line("btw which"), None);
    }
}
