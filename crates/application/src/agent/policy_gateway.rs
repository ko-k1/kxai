//! The conditional LLM gateway of the routing policy.
//!
//! Step 5 of adaptive orchestration's decision sequence (ADR-0013, slice
//! AO2b): when the rules leave a decision unresolved, one structured question
//! goes to a model, and its answer becomes input to the policy
//! (`koteli_core::task_policy::decide_with_answer`), never a decision.

use std::path::Path;
use std::time::Duration;

use koteli_core::model::{Conversation, Message, SamplingBackend};
use koteli_core::repository::Repository;
use koteli_core::task_policy::{ExecutionMode, GatewayAnswer, Uncertainty};
use koteli_shared::context::truncate_chars;
use koteli_shared::error::LLMError;
use koteli_shared::task::Task;
use serde::Deserialize;

/// How long the gateway may take before the question stays unresolved.
pub(super) const GATEWAY_WAIT: Duration = Duration::from_secs(20);

/// The most targets the gateway is asked about; a larger task stays
/// unresolved rather than send the model a question it cannot weigh.
pub(super) const MAX_TARGETS: usize = 12;

/// The longest answer asked for.
///
/// WHY this many: a model that reasons before it answers spends part of it
/// thinking, and at 1,024 a free reasoning model (Kilo's nemotron) was cut
/// off before its JSON every time; a cap is a ceiling, and only what the
/// answer spends counts against the task's budget.
const MAX_ANSWER_TOKENS: u64 = 8192;
const EXCERPT_CHARS: usize = 2048;

const SYSTEM_PROMPT: &str = "You decide which files of a coding task must change together. \
Files must change together when editing one without the other would leave the project \
inconsistent, for example a definition and its uses, or a document and the text that \
quotes it. Reply with one JSON object and nothing else: \
{\"groups\": [[\"<path>\", ...], ...], \"uncertainty\": \"low\" | \"medium\" | \"high\", \
\"rationale\": \"<one sentence>\", \
\"recommended_mode\": \"single\" | \"small-multi-agent\" | \"full-orchestrated\", \
\"missing_information\": [\"<what you would need to be sure>\", ...], \
\"before\": [[\"<path changed first>\", \"<path changed after it>\"], ...]}. \
List only the task's target paths, each in at most one group of two or more; leave a \
file that can change on its own out of every group. Use \"before\" only when one file's \
change must exist before another can be made, for example a definition before its first \
use; leave it empty otherwise. Say \"high\" when you cannot tell.";

#[derive(Debug, thiserror::Error)]
pub(super) enum GatewayError {
    #[error("no answer within {0:?}")]
    Timeout(Duration),
    #[error(transparent)]
    Provider(#[from] LLMError),
    #[error("malformed answer: {0}")]
    Malformed(String),
}

/// What one gateway question returned, and the tokens the provider says
/// it spent (zero when no response came back).
pub(super) struct Asked {
    pub(super) result: Result<GatewayAnswer, GatewayError>,
    pub(super) tokens: u64,
    /// What the provider reported the answer spent, for pricing it.
    pub(super) usage: koteli_shared::context::LlmUsage,
}

/// Ask `backend` which of `task`'s `targets` must change together.
///
/// The task's words reach the model as untrusted data; file excerpts are
/// added only when the task may read, so the gateway sees no more of the
/// repository than the task's own agent would.
pub(super) async fn ask(
    backend: &dyn SamplingBackend,
    repository: &dyn Repository,
    task: &Task,
    targets: &[String],
    history: Option<String>,
    wait: Duration,
) -> Asked {
    let question = question(repository, task, targets).await;
    let mut messages = vec![Message::untrusted_user(question, "policy_gateway")];
    // WHY after the question: it is context for the answer, compiled by
    // the Context Compiler with its header (I-065).
    messages.extend(history.map(|history| Message::untrusted_user(history, "gateway_context")));
    let conversation = Conversation::new(Some(SYSTEM_PROMPT.into()), messages, MAX_ANSWER_TOKENS);
    let response = match tokio::time::timeout(wait, backend.think(conversation)).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => return Asked::spending_nothing(GatewayError::Provider(error)),
        Err(_) => return Asked::spending_nothing(GatewayError::Timeout(wait)),
    };
    // WHY kept for a malformed answer too: the provider spent them either way.
    Asked {
        result: parse(&response.content),
        tokens: response.token_usage,
        usage: response.usage,
    }
}

impl Asked {
    fn spending_nothing(error: GatewayError) -> Self {
        Self {
            result: Err(error),
            tokens: 0,
            usage: Default::default(),
        }
    }
}

async fn question(repository: &dyn Repository, task: &Task, targets: &[String]) -> String {
    let mut question = format!("Task: {}\n", task.description);
    for (heading, items) in [
        ("Acceptance criteria", &task.brief.acceptance_criteria),
        ("Constraints", &task.brief.constraints),
    ] {
        if !items.is_empty() {
            question.push_str(&format!("{heading}:\n"));
            for item in items {
                question.push_str(&format!("- {item}\n"));
            }
        }
    }
    question.push_str("Targets:\n");
    for target in targets {
        question.push_str(&format!("- {target}\n"));
    }
    if task.tool_permissions.read {
        for target in targets {
            // WHY skip unreadable targets: a file the task creates has no
            // contents yet, and its path alone still informs the answer.
            if let Ok(bytes) = repository.read_file(Path::new(target)).await {
                let text = String::from_utf8_lossy(&bytes);
                question.push_str(&format!(
                    "\nStart of {target}:\n{}\n",
                    truncate_chars(&text, EXCERPT_CHARS)
                ));
            }
        }
    }
    question
}

#[derive(Deserialize)]
struct WireAnswer {
    groups: Vec<Vec<String>>,
    uncertainty: String,
    #[serde(default)]
    rationale: String,
    #[serde(default)]
    recommended_mode: Option<String>,
    #[serde(default)]
    missing_information: Vec<String>,
    /// Optional: pairs of paths, the first changed before the second.
    #[serde(default)]
    before: Vec<[String; 2]>,
}

fn parse(content: &str) -> Result<GatewayAnswer, GatewayError> {
    // WHY the outermost braces: models often wrap JSON in a code fence or a
    // sentence despite the instruction.
    let json = content
        .find('{')
        .zip(content.rfind('}'))
        .and_then(|(start, end)| content.get(start..=end))
        .ok_or_else(|| GatewayError::Malformed("no JSON object".into()))?;
    let wire: WireAnswer =
        serde_json::from_str(json).map_err(|error| GatewayError::Malformed(error.to_string()))?;
    let uncertainty = [Uncertainty::Low, Uncertainty::Medium, Uncertainty::High]
        .into_iter()
        .find(|level| level.as_str() == wire.uncertainty)
        .ok_or_else(|| {
            GatewayError::Malformed(format!("unknown uncertainty {:?}", wire.uncertainty))
        })?;
    let recommended_mode = wire
        .recommended_mode
        .map(|mode| {
            [
                ExecutionMode::Single,
                ExecutionMode::SmallMultiAgent,
                ExecutionMode::FullOrchestrated,
            ]
            .into_iter()
            .find(|known| known.as_str() == mode)
            .ok_or_else(|| GatewayError::Malformed(format!("unknown mode {mode:?}")))
        })
        .transpose()?;
    Ok(GatewayAnswer {
        groups: wire.groups,
        uncertainty,
        rationale: wire.rationale,
        recommended_mode,
        missing_information: wire.missing_information,
        before: wire
            .before
            .into_iter()
            .map(|[first, second]| (first, second))
            .collect(),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_core::model::Response;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_shared::context::{ContextTrust, LlmUsage};
    use koteli_shared::error::ProviderErrorKind;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, TaskBudget, TaskState, ToolPermissions,
    };

    use super::*;

    pub(crate) const GROUPED: &str = "Here you go:\n```json\n{\"groups\": [[\"docs/a.md\", \
\"docs/b.md\"]], \"uncertainty\": \"low\", \"rationale\": \"b quotes a\", \
\"recommended_mode\": \"single\", \"missing_information\": []}\n```";

    /// Records the question it was asked and answers with a fixed text.
    pub(crate) struct ScriptedBackend {
        pub(crate) seen: Mutex<Vec<Conversation>>,
        pub(crate) answer: Result<&'static str, LLMError>,
        pub(crate) delay: Duration,
        /// The `token_usage` each answer reports.
        pub(crate) tokens: u64,
        /// The structured usage each answer reports.
        pub(crate) usage: LlmUsage,
    }

    impl ScriptedBackend {
        pub(crate) fn answering(answer: &'static str) -> Self {
            Self {
                seen: Mutex::new(Vec::new()),
                answer: Ok(answer),
                delay: Duration::ZERO,
                tokens: 0,
                usage: LlmUsage::default(),
            }
        }
    }

    #[async_trait]
    impl SamplingBackend for ScriptedBackend {
        async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
            self.seen.lock().unwrap().push(conversation);
            tokio::time::sleep(self.delay).await;
            let content = self.answer.clone()?;
            Ok(Response {
                content: content.into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: self.tokens,
                usage: self.usage.clone(),
                tool_calls: Vec::new(),
            })
        }
    }

    fn task(read: bool) -> Task {
        Task {
            id: TaskId::new(),
            description: "rename the setting".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: ["docs/a.md", "docs/b.md"]
                .iter()
                .map(|path| ContextRef {
                    kind: ContextKind::File,
                    id: (*path).into(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions {
                read,
                ..ToolPermissions::default()
            },
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn targets() -> Vec<String> {
        vec!["docs/a.md".into(), "docs/b.md".into()]
    }

    async fn repository() -> Arc<dyn Repository> {
        let repository = InMemoryRepository::new();
        repository
            .write_file(Path::new("docs/a.md"), b"# The retry setting\n")
            .await
            .unwrap();
        Arc::new(repository)
    }

    #[tokio::test]
    async fn a_fenced_answer_parses_into_the_policy_input() {
        let backend = ScriptedBackend::answering(GROUPED);
        let repository = repository().await;

        let answer = ask(
            &backend,
            &*repository,
            &task(true),
            &targets(),
            None,
            GATEWAY_WAIT,
        )
        .await
        .result
        .unwrap();

        assert_eq!(
            answer,
            GatewayAnswer {
                groups: vec![targets()],
                uncertainty: Uncertainty::Low,
                rationale: "b quotes a".into(),
                recommended_mode: Some(ExecutionMode::Single),
                missing_information: Vec::new(),
                before: Vec::new(),
            }
        );
        // WHY at least 8192: a reasoning model thinks inside its answer, and
        // 1,024 cut a free one off before its JSON (seen live on Kilo).
        assert!(backend.seen.lock().unwrap()[0].max_tokens >= 8192);
    }

    #[tokio::test]
    async fn excerpts_reach_the_model_only_when_the_task_may_read() {
        let repository = repository().await;
        for (read, sees_contents) in [(true, true), (false, false)] {
            let backend = ScriptedBackend::answering(GROUPED);

            ask(
                &backend,
                &*repository,
                &task(read),
                &targets(),
                None,
                GATEWAY_WAIT,
            )
            .await
            .result
            .unwrap();

            let seen = backend.seen.lock().unwrap();
            let question = &seen[0].messages[0];
            assert!(question.content.contains("- docs/b.md"));
            assert_eq!(
                question.content.contains("# The retry setting"),
                sees_contents,
                "read {read}"
            );
            assert_eq!(
                question.trust,
                ContextTrust::UntrustedData,
                "the task's words are data"
            );
        }
    }

    #[tokio::test]
    async fn the_targets_history_follows_the_question_as_data_when_there_is_any() {
        let repository = repository().await;
        let backend = ScriptedBackend::answering(GROUPED);

        ask(
            &backend,
            &*repository,
            &task(true),
            &targets(),
            Some(
                "Compiled context at world v3: …\n\nProject memory:\n[failure] split apart".into(),
            ),
            GATEWAY_WAIT,
        )
        .await
        .result
        .unwrap();

        let seen = backend.seen.lock().unwrap();
        let messages = &seen[0].messages;
        assert_eq!(messages.len(), 2, "the question, then the history");
        assert_eq!(messages[1].source.as_deref(), Some("gateway_context"));
        assert!(messages[1].content.contains("[failure] split apart"));
        assert_eq!(messages[1].trust, ContextTrust::UntrustedData);
    }

    #[tokio::test]
    async fn an_answer_reports_its_tokens_even_when_malformed() {
        let repository = repository().await;
        for (answer, parsed) in [(GROUPED, true), ("I think they belong together.", false)] {
            let backend = ScriptedBackend {
                tokens: 1_234,
                ..ScriptedBackend::answering(answer)
            };

            let asked = ask(
                &backend,
                &*repository,
                &task(true),
                &targets(),
                None,
                GATEWAY_WAIT,
            )
            .await;

            assert_eq!(asked.result.is_ok(), parsed, "{answer}");
            assert_eq!(asked.tokens, 1_234, "{answer}");
        }
    }

    #[test]
    fn a_planner_answer_may_order_files_and_a_bad_pair_is_refused() {
        let answer = parse(
            "{\"groups\": [], \"uncertainty\": \"low\", \"before\": [[\"src/defs.md\", \"src/use.md\"]]}",
        )
        .unwrap();
        assert_eq!(
            answer.before,
            vec![("src/defs.md".to_owned(), "src/use.md".to_owned())]
        );
        let without = parse("{\"groups\": [], \"uncertainty\": \"low\"}").unwrap();
        assert!(without.before.is_empty(), "optional");
        assert!(matches!(
            parse(
                "{\"groups\": [], \"uncertainty\": \"low\", \"before\": [[\"a\", \"b\", \"c\"]]}"
            ),
            Err(GatewayError::Malformed(_))
        ));
    }

    #[tokio::test]
    async fn malformed_answers_are_refused() {
        let repository = repository().await;
        for answer in [
            "I think they belong together.",
            "{\"groups\": [], \"uncertainty\": \"none\"}",
            "{\"groups\": [], \"uncertainty\": \"low\", \"recommended_mode\": \"swarm\"}",
            "{\"uncertainty\": \"low\"}",
        ] {
            let backend = ScriptedBackend::answering(answer);

            let error = ask(
                &backend,
                &*repository,
                &task(true),
                &targets(),
                None,
                GATEWAY_WAIT,
            )
            .await
            .result
            .unwrap_err();

            assert!(
                matches!(error, GatewayError::Malformed(_)),
                "{answer}: {error}"
            );
        }
    }

    #[tokio::test]
    async fn a_provider_error_or_a_slow_model_leaves_no_answer() {
        let repository = repository().await;
        let failing = ScriptedBackend {
            answer: Err(LLMError::provider_error(
                "test",
                ProviderErrorKind::Network,
                None,
                None,
                "down",
            )),
            ..ScriptedBackend::answering(GROUPED)
        };
        let slow = ScriptedBackend {
            delay: Duration::from_secs(5),
            ..ScriptedBackend::answering(GROUPED)
        };

        assert!(matches!(
            ask(
                &failing,
                &*repository,
                &task(true),
                &targets(),
                None,
                GATEWAY_WAIT
            )
            .await
            .result,
            Err(GatewayError::Provider(_))
        ));
        assert!(matches!(
            ask(
                &slow,
                &*repository,
                &task(true),
                &targets(),
                None,
                Duration::from_millis(10)
            )
            .await
            .result,
            Err(GatewayError::Timeout(_))
        ));
    }
}
