//! A worker asking the human whose chat delegated its task (I-041).
//!
//! The worker's `ask_human` tool asks through an injected [`HumanAsker`],
//! because agents cannot reach the chat channel; the asker is built where
//! the delegating turn is known. What each attempt asked is collected in a
//! [`QuestionTally`] the runtime records with the attempt, whichever way it
//! ends (design: `docs/core/adaptive-orchestration.md`, "Asking the
//! delegating human mid-task").

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use koteli_shared::task::Task;

/// The worker tool's name, which is also the confirmation's name clients
/// show beside the question.
pub const ASK_HUMAN_TOOL: &str = "ask_human";

/// How one question ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HumanReply {
    /// The human wrote an answer.
    Answered(String),
    /// The human refused to answer.
    Declined,
    /// The human allowed the prompt without writing anything.
    Approved,
    /// Nobody answered in time, no client listened, or the turn ended.
    Unanswered,
}

impl HumanReply {
    /// The reply's kind as stored and shown: `answered`, `declined`,
    /// `approved`, or `unanswered`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Answered(_) => "answered",
            Self::Declined => "declined",
            Self::Approved => "approved",
            Self::Unanswered => "unanswered",
        }
    }
}

/// One question an attempt asked, as recorded with the attempt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AskedQuestion {
    /// The question as the worker asked it.
    pub question: String,
    /// `answered`, `declined`, `approved`, or `unanswered`
    /// ([`HumanReply::kind`]).
    pub reply: String,
    /// The answer's text, when the human wrote one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// How long the worker waited for the reply.
    pub waited: Duration,
}

impl AskedQuestion {
    /// The record of `question`, which `reply` ended after `waited`.
    pub fn new(question: String, reply: &HumanReply, waited: Duration) -> Self {
        Self {
            question,
            reply: reply.kind().to_owned(),
            answer: match reply {
                HumanReply::Answered(text) => Some(text.clone()),
                _ => None,
            },
            waited,
        }
    }
}

/// The questions one attempt asked, shared between its tool and the
/// runtime, which records them however the attempt ends.
#[derive(Debug, Clone, Default)]
pub struct QuestionTally {
    asked: Arc<Mutex<Vec<AskedQuestion>>>,
}

impl QuestionTally {
    /// Add one finished question.
    pub fn add(&self, question: AskedQuestion) {
        self.lock().push(question);
    }

    /// The questions so far, in the order asked.
    pub fn snapshot(&self) -> Vec<AskedQuestion> {
        self.lock().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<AskedQuestion>> {
        // WHY recover: the list holds plain values, and a panic elsewhere
        // must not lose what the attempt asked.
        self.asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Asks the human whose chat delegated a task.
#[async_trait]
pub trait HumanAsker: Send + Sync {
    /// Whether a human is there to ask about `task`.
    fn can_ask(&self, task: &Task) -> bool;

    /// Ask `question` about `task` and wait, bounded, for the reply.
    async fn ask(&self, task: &Task, question: &str) -> HumanReply;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_records_the_answer_only_when_the_human_wrote_one() {
        let answered = AskedQuestion::new(
            "seconds or ms?".into(),
            &HumanReply::Answered("seconds".into()),
            Duration::from_secs(3),
        );
        assert_eq!(answered.reply, "answered");
        assert_eq!(answered.answer.as_deref(), Some("seconds"));

        for (reply, kind) in [
            (HumanReply::Declined, "declined"),
            (HumanReply::Approved, "approved"),
            (HumanReply::Unanswered, "unanswered"),
        ] {
            let asked = AskedQuestion::new("q".into(), &reply, Duration::ZERO);
            assert_eq!(asked.reply, kind);
            assert_eq!(asked.answer, None, "{kind}");
        }
    }

    #[test]
    fn a_tally_keeps_questions_in_order_across_clones() {
        let tally = QuestionTally::default();
        let tool_side = tally.clone();
        tool_side.add(AskedQuestion::new(
            "first".into(),
            &HumanReply::Unanswered,
            Duration::ZERO,
        ));
        tool_side.add(AskedQuestion::new(
            "second".into(),
            &HumanReply::Declined,
            Duration::ZERO,
        ));
        let asked: Vec<String> = tally.snapshot().into_iter().map(|q| q.question).collect();
        assert_eq!(asked, ["first", "second"]);
    }
}
