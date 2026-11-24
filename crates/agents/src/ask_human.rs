//! `ask_human`: a worker asks the human whose chat delegated its task
//! (I-041, ADR-0013 AO6).
//!
//! The factory offers this tool only when a human is there to ask. The tool
//! enforces the limits the system owns, never the model: a few questions per
//! task, a bounded question, and a wait that runs on the attempt's wait
//! clock, so it is not charged to the task's deadline. A reply that is not
//! text ends the wait without failing anything: the worker goes on deciding
//! alone, as it would with no tool.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use async_trait::async_trait;
use koteli_core::human_question::{
    ASK_HUMAN_TOOL, AskedQuestion, HumanAsker, HumanReply, QuestionTally,
};
use koteli_core::message::WaitClock;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_shared::context::truncate_chars;
use koteli_shared::task::Task;
use serde_json::{Value, json};
use tracing::info;

/// Questions one task may ask across all its attempts.
///
/// WHY across attempts: a retry would otherwise ask the same thing again,
/// and each question can hold the task for the whole wait.
pub const MAX_QUESTIONS_PER_TASK: u32 = 2;

/// Longest question, in characters.
pub const MAX_QUESTION_CHARS: usize = 2_000;

/// Longest answer the worker receives, in characters: what a published
/// agent message may hold.
pub const MAX_ANSWER_CHARS: usize = 16 * 1024;

/// What a worker is told whenever it must decide alone.
const DECIDE: &str = "Decide yourself, and say what you assumed in your summary.";

/// Asks the delegating human one question and returns the reply.
pub struct AskHuman {
    task: Task,
    asker: Arc<dyn HumanAsker>,
    /// Questions the task asked so far, shared by all its attempts.
    asked: Arc<AtomicU32>,
    /// The attempt's wait clock and question tally, bound once the attempt
    /// runs (they belong to its mailbox).
    attempt: OnceLock<(WaitClock, QuestionTally)>,
}

impl AskHuman {
    /// The tool of the agent running `task`; `asked` counts the task's
    /// questions across its attempts.
    pub fn new(task: Task, asker: Arc<dyn HumanAsker>, asked: Arc<AtomicU32>) -> Self {
        Self {
            task,
            asker,
            asked,
            attempt: OnceLock::new(),
        }
    }

    /// Bind the attempt's wait clock and question tally; a second call
    /// keeps the first.
    pub fn bind(&self, clock: WaitClock, questions: QuestionTally) {
        // WHY a second bind is ignored: one tool serves one attempt, whose
        // mailbox binds it once; nothing is lost by keeping the first.
        if self.attempt.set((clock, questions)).is_err() {
            tracing::debug!(task = %self.task.id, "ask_human already bound");
        }
    }

    /// Take one of the task's questions, unless all are used.
    fn reserve(&self) -> bool {
        self.asked
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |asked| {
                (asked < MAX_QUESTIONS_PER_TASK).then_some(asked + 1)
            })
            .is_ok()
    }
}

/// What the worker reads back for `reply`.
fn result_text(reply: &HumanReply) -> String {
    match reply {
        HumanReply::Answered(answer) => format!(
            "The human answered: {}",
            truncate_chars(answer, MAX_ANSWER_CHARS)
        ),
        HumanReply::Declined => format!("The human declined to answer. {DECIDE}"),
        HumanReply::Approved => {
            format!("The human gave no answer, only approval to go on. {DECIDE}")
        }
        HumanReply::Unanswered => format!("No human answered in time. {DECIDE}"),
    }
}

#[async_trait]
impl Tool for AskHuman {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: ASK_HUMAN_TOOL.into(),
            description: format!(
                "Ask the human who delegated this task one question, only when its words \
                 allow two readings that would change the code you write and the repository \
                 cannot settle it. Not for permission, progress reports, or anything you can \
                 read yourself. The human may not answer within a few minutes; you then \
                 decide yourself. At most {MAX_QUESTIONS_PER_TASK} questions per task."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "question": {
                        "type": "string",
                        "description": "One short question, with the readings you are choosing between"
                    }
                },
                "required": ["question"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(question) = args
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|question| !question.is_empty())
        else {
            return ToolResult::Error("missing 'question' argument".into());
        };
        if question.chars().count() > MAX_QUESTION_CHARS {
            return ToolResult::Error(format!(
                "ask_human refused: the question is longer than {MAX_QUESTION_CHARS} characters"
            ));
        }
        if !self.reserve() {
            return ToolResult::Error(format!(
                "ask_human refused: this task already asked {MAX_QUESTIONS_PER_TASK} questions. \
                 {DECIDE}"
            ));
        }
        info!(task = %self.task.id, chars = question.chars().count(), "worker asked the delegating human");
        let started = Instant::now();
        let reply = {
            // WHY the wait clock: the human's time is not the worker's, so
            // the runtime moves the deadline out by the wait; the guard
            // ends the wait even if the attempt is cancelled meanwhile.
            let _waiting = self.attempt.get().map(|(clock, _)| clock.waiting());
            self.asker.ask(&self.task, question).await
        };
        let waited = started.elapsed();
        info!(task = %self.task.id, reply = reply.kind(), waited_ms = waited.as_millis() as u64, "the delegating human's reply");
        if let Some((_, questions)) = self.attempt.get() {
            questions.add(AskedQuestion::new(question.to_owned(), &reply, waited));
        }
        ToolResult::Text(result_text(&reply))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, TaskBudget, TaskState, ToolPermissions,
    };

    use super::*;

    /// Answers every question with `reply` after `delay`, recording what
    /// it was asked.
    struct RepliesWith {
        reply: HumanReply,
        delay: Duration,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl HumanAsker for RepliesWith {
        fn can_ask(&self, _task: &Task) -> bool {
            true
        }

        async fn ask(&self, _task: &Task, question: &str) -> HumanReply {
            self.asked.lock().unwrap().push(question.to_owned());
            tokio::time::sleep(self.delay).await;
            self.reply.clone()
        }
    }

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/session.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn tool(reply: HumanReply, delay: Duration) -> (AskHuman, Arc<RepliesWith>) {
        let asker = Arc::new(RepliesWith {
            reply,
            delay,
            asked: Mutex::new(Vec::new()),
        });
        let tool = AskHuman::new(task(), asker.clone(), Arc::new(AtomicU32::new(0)));
        (tool, asker)
    }

    fn ask(question: &str) -> Value {
        json!({ "question": question })
    }

    #[tokio::test]
    async fn an_answer_reaches_the_worker_and_the_attempt_records_it_off_the_clock() {
        let (tool, asker) = tool(
            HumanReply::Answered("seconds".into()),
            Duration::from_millis(30),
        );
        let clock = WaitClock::default();
        let questions = QuestionTally::default();
        tool.bind(clock.clone(), questions.clone());

        let result = tool.call(ask("seconds or milliseconds?")).await;

        assert!(
            matches!(&result, ToolResult::Text(text) if text == "The human answered: seconds"),
            "{result:?}"
        );
        assert_eq!(*asker.asked.lock().unwrap(), ["seconds or milliseconds?"]);
        assert!(
            clock.waited() >= Duration::from_millis(30),
            "{:?}",
            clock.waited()
        );
        assert!(!clock.is_waiting(), "the wait ended with the reply");
        let recorded = questions.snapshot();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].reply, "answered");
        assert_eq!(recorded[0].answer.as_deref(), Some("seconds"));
        assert!(recorded[0].waited >= Duration::from_millis(30));
    }

    #[tokio::test]
    async fn every_reply_without_text_tells_the_worker_to_decide_and_fails_nothing() {
        for (reply, opening) in [
            (HumanReply::Declined, "The human declined to answer."),
            (
                HumanReply::Approved,
                "The human gave no answer, only approval to go on.",
            ),
            (HumanReply::Unanswered, "No human answered in time."),
        ] {
            let (tool, _) = tool(reply.clone(), Duration::ZERO);
            let ToolResult::Text(text) = tool.call(ask("which one?")).await else {
                panic!("{reply:?} is not a tool failure");
            };
            assert!(text.starts_with(opening), "{text}");
            assert!(text.ends_with(DECIDE), "{text}");
        }
    }

    #[tokio::test]
    async fn a_task_asks_at_most_its_limit_across_attempts() {
        let asker = Arc::new(RepliesWith {
            reply: HumanReply::Unanswered,
            delay: Duration::ZERO,
            asked: Mutex::new(Vec::new()),
        });
        let asked = Arc::new(AtomicU32::new(0));
        let first_attempt = AskHuman::new(task(), asker.clone(), asked.clone());
        let retry = AskHuman::new(task(), asker.clone(), asked);

        assert!(matches!(
            first_attempt.call(ask("one?")).await,
            ToolResult::Text(_)
        ));
        assert!(matches!(retry.call(ask("two?")).await, ToolResult::Text(_)));
        let ToolResult::Error(refused) = retry.call(ask("three?")).await else {
            panic!("a third question is refused");
        };

        assert!(refused.contains("already asked 2 questions"), "{refused}");
        assert_eq!(
            asker.asked.lock().unwrap().len(),
            2,
            "the human is not asked a third time"
        );
    }

    #[tokio::test]
    async fn an_empty_or_over_long_question_is_refused_without_asking_or_using_one() {
        let (tool, asker) = tool(HumanReply::Unanswered, Duration::ZERO);

        let empty = tool.call(ask("  ")).await;
        let long = tool.call(ask(&"x".repeat(MAX_QUESTION_CHARS + 1))).await;

        assert!(
            matches!(empty, ToolResult::Error(ref e) if e.contains("missing")),
            "{empty:?}"
        );
        assert!(
            matches!(long, ToolResult::Error(ref e) if e.contains("longer than")),
            "{long:?}"
        );
        assert!(asker.asked.lock().unwrap().is_empty());
        assert_eq!(tool.asked.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_long_answer_is_cut_to_what_a_message_may_hold() {
        let (tool, _) = tool(
            HumanReply::Answered("a".repeat(MAX_ANSWER_CHARS + 10)),
            Duration::ZERO,
        );
        let ToolResult::Text(text) = tool.call(ask("why?")).await else {
            panic!("answered");
        };
        assert!(text.ends_with("..."), "cut with a marker");
        assert!(text.chars().count() < MAX_ANSWER_CHARS + 40);
    }
}
