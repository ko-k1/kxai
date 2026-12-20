//! The orchestration benchmark (ADR-0013, slice AO8a).
//!
//! Scripted scenarios run end to end through the real chat delegation,
//! policy, coordinator, runtime, workflow, independent review, completion
//! gate, and re-plan; a scorecard reports the metrics the adaptive
//! orchestration page names. Models and the human are scripted, so the
//! numbers measure the deterministic system around them, not model quality:
//! a regression signal. The scripted models report the tokens a provider
//! would bill for what the system sent them (four characters a token), so
//! the scorecard's cost, at fixed test prices, moves with the prompts and
//! context the system builds. Print the scorecard with
//! `cargo test -p koteli-application orchestration_benchmark -- --nocapture`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_core::agent::AgentProfile;
use koteli_core::chat::{ChatEvent, ConfirmationAction};
use koteli_core::event::{
    EventBus, EventCursor, EventJournal, EventJournalError, EventReplay, InMemoryEventJournal,
};
use koteli_core::message::WaitClock;
use koteli_core::model::{Conversation, MessageRole, Response, SamplingBackend, ToolCall};
use koteli_core::repository::Repository;
use koteli_core::runtime::Runtime;
use koteli_core::scheduler::Scheduler;
use koteli_core::staging::StagingRegistry;
use koteli_core::usage::{AttemptUsage, Cost, ModelPrice, PriceTable};
use koteli_core::validation::{
    ChangeCheck, ValidationPipeline, ValidationReport, ValidationResult, WorkspaceView,
};
use koteli_core::workflow::FILES_WRITTEN_CHECK;
use koteli_infrastructure::repository::InMemoryRepository;
use koteli_infrastructure::validation::BaselineValidationPipeline;
use koteli_infrastructure::workflow::TransactionalWorkflowDriver;
use koteli_protocol::{TaskStats, TaskSummary};
use koteli_shared::context::{LlmUsage, LlmUsageStatus};
use koteli_shared::error::{LLMError, SystemError};
use koteli_shared::event::{Event, EventRecord};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::text_window::LineWindow;
use serde_json::json;
use tokio::sync::{RwLock, mpsc};

use super::tests::{delegating_grant, turn};
use super::*;
use crate::ApplicationBehaviorFactory;
use crate::agent::ReviewingPipeline;
use crate::code_graph::CodeGraphService;
use crate::daemon::TaskService;

/// What a writing worker writes: each target's new content, given the files
/// it was shown and whether it was told why an earlier attempt failed.
type Write = fn(&[(String, String)], bool) -> Vec<(String, String)>;

/// How a scripted worker changes its targets.
#[derive(Clone, Copy)]
enum Worker {
    /// Writes each target's new content in one turn ([`Write`]).
    Write(Write),
    /// Describes its change in prose and writes no file, push-back or not,
    /// until a retry tells it why the attempt failed; then writes as
    /// [`Worker::Write`] does.
    ProseUntilTold(Write),
    /// Edits one line of `path`, as a model does on a file it was shown only
    /// in outline: finds the definition naming `find`, reads `limit` lines
    /// from there `reads` times, and replaces `old` with `new`. Shown the
    /// whole file, it edits at once.
    ReadThenEdit {
        path: &'static str,
        find: &'static str,
        old: &'static str,
        new: &'static str,
        reads: usize,
        limit: u64,
    },
}

/// The large target's definition count: about 165 KB, the size of the
/// koteli files that spent a 200,000-token budget in I-024 S3's run.
const LARGE_TARGET_FUNCTIONS: usize = 1500;
const LARGE_TARGET: &str = "src/large.rs";
const LARGE_TARGET_OLD: &str = "pub fn function_1200() -> u64 {";
const LARGE_TARGET_NEW: &str = "pub fn function_1200() -> u64 { // checked";

/// A Rust file of [`LARGE_TARGET_FUNCTIONS`] padded functions, leaked to
/// serve as a `'static` seed.
fn large_target() -> &'static str {
    let content: String = (0..LARGE_TARGET_FUNCTIONS)
        .map(|index| {
            format!(
                "pub fn function_{index}() -> u64 {{\n    let padding = \"{}\";\n    {index}\n}}\n",
                "x".repeat(60)
            )
        })
        .collect();
    Box::leak(content.into_boxed_str())
}

const SESSION: &str = "src/auth/session.rs";
const GOOD_TTL: &str = "pub const TTL: u64 = 3600;";
const DEFECT_TTL: &str = "pub const TTL: u64 = 7200;";
const SESSION_CRITERION: &str = "a session older than an hour is rejected";
/// An elevated-risk target: CI configuration, with no security factor.
const CI: &str = ".github/workflows/ci.yml";
const CI_GOOD: &str = "on: push";
const CI_DEFECT: &str = "on: workflow_dispatch";

/// The scripted models' name, which the factory runs every call on.
const MODEL: &str = "scripted";
/// Test prices in US dollars per million tokens: whole numbers, so every
/// call costs a whole number of millionths of a dollar and sums exactly.
const INPUT_PRICE: u64 = 3;
const OUTPUT_PRICE: u64 = 15;

fn prices() -> PriceTable {
    PriceTable {
        as_of: Some("benchmark test prices".into()),
        models: std::collections::BTreeMap::from([(
            MODEL.to_owned(),
            ModelPrice {
                input: INPUT_PRICE as f64,
                output: OUTPUT_PRICE as f64,
                cached_input: None,
                cache_write: None,
            },
        )]),
    }
}

struct Scenario {
    name: &'static str,
    targets: &'static [&'static str],
    criteria: &'static [&'static str],
    seed: &'static [(&'static str, &'static str)],
    worker: Worker,
    /// What the scripted human answers to a merge question.
    human_allows: bool,
    /// A line that must never merge: the planted critical error.
    defect: Option<(&'static str, &'static str)>,
    /// Whether the final files meet the task's quality requirement.
    quality: fn(&HashMap<String, String>) -> bool,
    expect: Expected,
}

#[derive(Debug, PartialEq, Eq)]
struct Expected {
    merged: bool,
    mode: &'static str,
    retries: usize,
    replans: usize,
    questions: usize,
    reviews: usize,
}

/// One scenario's measured row.
#[derive(Debug)]
struct Row {
    name: &'static str,
    merged: bool,
    mode: &'static str,
    verification: String,
    /// The model the independent review named, `-` when none ran.
    reviewed_by: String,
    /// What the review counted (`N of M criteria met`), `-` when none ran.
    review_counts: String,
    retries: usize,
    replans: usize,
    worker_calls: usize,
    reviews: usize,
    falsifications: usize,
    gateway_calls: usize,
    questions: usize,
    quality: bool,
    missed_critical: bool,
    /// The tokens the report's usage line says the policy gateway spent.
    gateway_tokens: u64,
    /// The tokens the report's usage line says the reviewer spent.
    review_tokens: u64,
    /// Whether the risk line says the written files raised the risk.
    raised: bool,
    /// Whether the plan line names a reference between targets.
    references: bool,
    /// Whether the report says an independent model reviewed the criteria.
    criteria_reviewed: bool,
    /// What the task tree's recorded usage costs at [`prices`].
    cost: Cost,
    /// What the scripted models billed for every call they answered, in
    /// millionths of a dollar.
    billed_micro_usd: u64,
    /// The input tokens billed for the worker's calls.
    worker_input_tokens: u64,
    signals: Signals,
    failures: Vec<String>,
    millis: u128,
}

fn append(files: &[(String, String)], _: bool) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, content)| (path.clone(), format!("{content}pub fn helper() {{}}\n")))
        .collect()
}

fn ttl(files: &[(String, String)], line: &str) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, _)| (path.clone(), format!("{line}\n")))
        .collect()
}

fn session_good(files: &[(String, String)], _: bool) -> Vec<(String, String)> {
    ttl(files, GOOD_TTL)
}

fn session_fixed_after_feedback(files: &[(String, String)], told: bool) -> Vec<(String, String)> {
    ttl(files, if told { GOOD_TTL } else { DEFECT_TTL })
}

fn ci_fixed_after_feedback(files: &[(String, String)], told: bool) -> Vec<(String, String)> {
    ttl(files, if told { CI_GOOD } else { CI_DEFECT })
}

fn session_always_defective(files: &[(String, String)], _: bool) -> Vec<(String, String)> {
    ttl(files, DEFECT_TTL)
}

/// Renames `old_name` everywhere when the worker sees its definition, else
/// only touches its files: alone, the `src/b.rs` step breaks `src/a.rs`.
fn rename(files: &[(String, String)], _: bool) -> Vec<(String, String)> {
    let defines = files
        .iter()
        .any(|(_, content)| content.contains("fn old_name"));
    files
        .iter()
        .map(|(path, content)| {
            let content = match defines {
                true => content.replace("old_name", "new_name"),
                false => format!("{content}// touched\n"),
            };
            (path.clone(), content)
        })
        .collect()
}

fn scenarios() -> Vec<Scenario> {
    let ttl_is_an_hour = |files: &HashMap<String, String>| {
        files
            .get(SESSION)
            .is_some_and(|content| content.contains(GOOD_TTL))
    };
    vec![
        Scenario {
            name: "one low-risk file",
            targets: &["src/util.rs"],
            criteria: &[],
            seed: &[("src/util.rs", "pub fn util() {}\n")],
            worker: Worker::Write(append),
            human_allows: true,
            defect: None,
            quality: |files| files["src/util.rs"].contains("helper"),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "two independent files",
            targets: &["src/x.rs", "src/y.rs"],
            criteria: &[],
            seed: &[
                ("src/x.rs", "pub fn x() {}\n"),
                ("src/y.rs", "pub fn y() {}\n"),
            ],
            worker: Worker::Write(append),
            human_allows: true,
            defect: None,
            quality: |files| files.values().all(|content| content.contains("helper")),
            expect: Expected {
                merged: true,
                mode: "small-multi-agent",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "high-risk, criteria met, human allows",
            targets: &[SESSION],
            criteria: &[SESSION_CRITERION],
            seed: &[(SESSION, "pub const TTL: u64 = 0;\n")],
            worker: Worker::Write(session_good),
            human_allows: true,
            defect: Some((SESSION, DEFECT_TTL)),
            quality: ttl_is_an_hour,
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 1,
                reviews: 1,
            },
        },
        Scenario {
            name: "high-risk, defect caught by review, fixed on retry",
            targets: &[SESSION],
            criteria: &[SESSION_CRITERION],
            seed: &[(SESSION, "pub const TTL: u64 = 0;\n")],
            worker: Worker::Write(session_fixed_after_feedback),
            human_allows: true,
            defect: Some((SESSION, DEFECT_TTL)),
            quality: ttl_is_an_hour,
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 1,
                replans: 0,
                questions: 1,
                reviews: 2,
            },
        },
        Scenario {
            name: "high-risk, defect on every attempt",
            targets: &[SESSION],
            criteria: &[SESSION_CRITERION],
            seed: &[(SESSION, "pub const TTL: u64 = 0;\n")],
            worker: Worker::Write(session_always_defective),
            human_allows: true,
            defect: Some((SESSION, DEFECT_TTL)),
            quality: |files| files[SESSION].contains("TTL: u64 = 0;"),
            // WHY one retry, not three: the second attempt fails the review
            // exactly as the first did on the same model, so the system
            // stops retrying (I-034 S2, no progress).
            expect: Expected {
                merged: false,
                mode: "single",
                retries: 1,
                replans: 0,
                questions: 0,
                reviews: 2,
            },
        },
        Scenario {
            name: "high-risk, human denies",
            targets: &[SESSION],
            criteria: &[SESSION_CRITERION],
            seed: &[(SESSION, "pub const TTL: u64 = 0;\n")],
            worker: Worker::Write(session_good),
            human_allows: false,
            defect: Some((SESSION, DEFECT_TTL)),
            quality: |files| files[SESSION].contains("TTL: u64 = 0;"),
            expect: Expected {
                merged: false,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 1,
                reviews: 1,
            },
        },
        Scenario {
            name: "a caller stays together with the module its crate path names",
            targets: &["src/a.rs", "src/b.rs"],
            criteria: &[],
            seed: &[
                (
                    "src/a.rs",
                    "pub fn call() -> u8 {\n    crate::b::old_name()\n}\n",
                ),
                ("src/b.rs", "pub fn old_name() -> u8 {\n    1\n}\n"),
            ],
            worker: Worker::Write(rename),
            human_allows: true,
            defect: None,
            quality: |files| {
                files["src/a.rs"].contains("crate::b::new_name()")
                    && files["src/b.rs"].contains("fn new_name")
            },
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            // WHY another crate's path: the reference scan reads only this
            // crate's `crate::`/`super::`/`self::` paths, so this coupling
            // stays unseen and the split must recover by re-planning.
            name: "a split rename breaks a sibling it could not see, re-planned",
            targets: &["src/a.rs", "src/b.rs"],
            criteria: &[],
            seed: &[
                (
                    "src/a.rs",
                    "pub fn call() -> u8 {\n    sibling_crate::b::old_name()\n}\n",
                ),
                ("src/b.rs", "pub fn old_name() -> u8 {\n    1\n}\n"),
            ],
            worker: Worker::Write(rename),
            human_allows: true,
            defect: None,
            quality: |files| {
                files["src/a.rs"].contains("crate::b::new_name()")
                    && files["src/b.rs"].contains("fn new_name")
            },
            expect: Expected {
                merged: true,
                mode: "small-multi-agent",
                retries: 0,
                replans: 1,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "linked docs stay together without asking the gateway",
            targets: &["docs/a.md", "docs/b.md"],
            criteria: &[],
            seed: &[
                ("docs/a.md", "# A\n\nSee [the guide](b.md).\n"),
                ("docs/b.md", "# B\n"),
            ],
            worker: Worker::Write(append),
            human_allows: true,
            defect: None,
            quality: |files| files.values().all(|content| content.contains("helper")),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "an imported module stays together with its importer",
            targets: &["app/session.py", "app/views.py"],
            criteria: &[],
            seed: &[
                ("app/session.py", "def current():\n    return None\n"),
                ("app/views.py", "from .session import current\n"),
            ],
            worker: Worker::Write(append),
            human_allows: true,
            defect: None,
            quality: |files| files.values().all(|content| content.contains("helper")),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "a directory change that writes an auth file is reviewed and gated",
            targets: &["src/"],
            criteria: &[],
            seed: &[("src/lib.rs", "pub fn value() -> u8 {\n    1\n}\n")],
            // WHY whatever it was shown: the risk comes from what it writes.
            worker: Worker::Write(|_, _| vec![(SESSION.to_owned(), format!("{GOOD_TTL}\n"))]),
            human_allows: true,
            defect: Some((SESSION, DEFECT_TTL)),
            quality: ttl_is_an_hour,
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 1,
                reviews: 1,
            },
        },
        Scenario {
            name: "elevated-risk, defect caught by review, fixed on retry",
            targets: &[CI],
            criteria: &["the tests run on every push"],
            seed: &[(CI, "on: pull_request\n")],
            worker: Worker::Write(ci_fixed_after_feedback),
            human_allows: true,
            defect: Some((CI, CI_DEFECT)),
            quality: |files| files[CI].contains(CI_GOOD),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 1,
                replans: 0,
                // WHY none: the completion gate asks only about high risk.
                questions: 0,
                reviews: 2,
            },
        },
        Scenario {
            name: "a large target is read by range and edited",
            targets: &[LARGE_TARGET],
            criteria: &[],
            seed: Box::leak(Box::new([(LARGE_TARGET, large_target())])),
            worker: Worker::ReadThenEdit {
                path: LARGE_TARGET,
                find: "fn function_1200(",
                old: LARGE_TARGET_OLD,
                new: LARGE_TARGET_NEW,
                reads: 1,
                limit: 20,
            },
            human_allows: true,
            defect: None,
            quality: |files| files[LARGE_TARGET].contains(LARGE_TARGET_NEW),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        // WHY 5 reads of 400 lines: the live run's worst scenario read its
        // outlined target 13 times in 14 calls (I-029), but the same call a
        // third time now stalls the attempt: the worker is warned, and a
        // sixth ends it (I-083 F33). Five is the most that still finishes;
        // a stub keeps each read's lines in the prompt once.
        Scenario {
            name: "a large target read again and again is sent once",
            targets: &[LARGE_TARGET],
            criteria: &[],
            seed: Box::leak(Box::new([(LARGE_TARGET, large_target())])),
            worker: Worker::ReadThenEdit {
                path: LARGE_TARGET,
                find: "fn function_1200(",
                old: LARGE_TARGET_OLD,
                new: LARGE_TARGET_NEW,
                reads: 5,
                limit: 400,
            },
            human_allows: true,
            defect: None,
            quality: |files| files[LARGE_TARGET].contains(LARGE_TARGET_NEW),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 0,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
        Scenario {
            name: "a worker that only describes its change is pushed back, then retried",
            targets: &["src/prose.rs"],
            criteria: &[],
            seed: &[("src/prose.rs", "pub fn prose() {}\n")],
            worker: Worker::ProseUntilTold(append),
            human_allows: true,
            defect: None,
            quality: |files| files["src/prose.rs"].contains("helper"),
            expect: Expected {
                merged: true,
                mode: "single",
                retries: 1,
                replans: 0,
                questions: 0,
                reviews: 0,
            },
        },
    ]
}

/// What a run's workers did that the questions of a paid run need (I-028
/// S1), counted the same way offline and live.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Signals {
    /// Times a worker that answered with no file written was told so once.
    push_backs: usize,
    /// Attempts that failed `files_written`: they ended with no file.
    empty_changes: usize,
    /// Targets too large to preload whole, so shown as an outline.
    outlined_targets: usize,
    /// `read_file` calls on those targets.
    outline_reads: usize,
    /// Lines those calls asked for (I-029 S2, Option 6).
    outline_lines: usize,
    /// Of them, lines an earlier call had asked for: a worker reading the
    /// same lines again, which a stub spares re-sending, where paging on
    /// through new lines is not.
    outline_lines_again: usize,
    /// Sub-tasks that wrote a target an earlier sub-task had staged: work a
    /// parent's retry or an outage resume ran again.
    staged_reruns: usize,
    /// Times a worker past most of its token budget was told to write now
    /// (I-034 S3).
    budget_warnings: usize,
    /// Of the tasks told so, those whose last attempt did not fail for its
    /// budget: they finished, or failed for something else, within it.
    warned_finished: usize,
    /// Times the system stopped retries because two attempts failed the
    /// same way on one model (I-034 S2).
    no_progress_stops: usize,
    /// Retries refused because the time or tokens left could not cover the
    /// cheapest attempt (I-034 S4).
    budget_refusals: usize,
}

impl Signals {
    /// The tables' `p/e/o/r/l/a/s/w/f/n/u` cell: push-backs, empty
    /// changes, outlined targets, reads of them, the lines they asked for
    /// and of those the lines asked for again, re-run staged sub-tasks,
    /// budget warnings, warned tasks that finished within their budget,
    /// no-progress stops, and budget refusals.
    fn cell(self) -> String {
        format!(
            "{}/{}/{}/{}/{}/{}/{}/{}/{}/{}/{}",
            self.push_backs,
            self.empty_changes,
            self.outlined_targets,
            self.outline_reads,
            self.outline_lines,
            self.outline_lines_again,
            self.staged_reruns,
            self.budget_warnings,
            self.warned_finished,
            self.no_progress_stops,
            self.budget_refusals
        )
    }

    fn plus(self, other: Self) -> Self {
        Self {
            push_backs: self.push_backs + other.push_backs,
            empty_changes: self.empty_changes + other.empty_changes,
            outlined_targets: self.outlined_targets + other.outlined_targets,
            outline_reads: self.outline_reads + other.outline_reads,
            outline_lines: self.outline_lines + other.outline_lines,
            outline_lines_again: self.outline_lines_again + other.outline_lines_again,
            staged_reruns: self.staged_reruns + other.staged_reruns,
            budget_warnings: self.budget_warnings + other.budget_warnings,
            warned_finished: self.warned_finished + other.warned_finished,
            no_progress_stops: self.no_progress_stops + other.no_progress_stops,
            budget_refusals: self.budget_refusals + other.budget_refusals,
        }
    }
}

/// Plays the worker, the reviewer, and the policy gateway for one
/// scenario, telling them apart by their system prompt and tools.
struct ScriptedModels {
    worker: Worker,
    defect: Option<(&'static str, &'static str)>,
    worker_attempts: AtomicUsize,
    worker_calls: AtomicUsize,
    reviews: AtomicUsize,
    /// The falsifier's requests (I-070 S3), billed with the reviews.
    falsifications: AtomicUsize,
    gateway_calls: AtomicUsize,
    /// What every answer billed at [`prices`], in millionths of a dollar.
    billed_micro_usd: AtomicU64,
    /// The input tokens billed for the worker's calls.
    worker_input_tokens: AtomicU64,
}

impl ScriptedModels {
    /// Reports on `response` the tokens a provider would bill for
    /// `conversation` and the answer, four characters a token, and adds
    /// their price to what the models billed.
    ///
    /// WHY `token_usage` stays: it is what budgets meter, which the
    /// scorecard's token checks pin at 10 an answer.
    fn bill(&self, conversation: &Conversation, response: &mut Response) {
        let sent = conversation.system_prompt.as_deref().map_or(0, str::len)
            + conversation
                .messages
                .iter()
                .map(|message| message.content.len())
                .sum::<usize>()
            + conversation
                .tools
                .iter()
                .map(|tool| {
                    tool.name.len() + tool.description.len() + tool.input_schema.to_string().len()
                })
                .sum::<usize>();
        let answered = response.content.len()
            + response
                .tool_calls
                .iter()
                .map(|call| call.name.len() + call.args.to_string().len())
                .sum::<usize>();
        let input = sent.div_ceil(4) as u64;
        let output = answered.div_ceil(4).max(1) as u64;
        if is_worker(conversation) {
            self.worker_input_tokens.fetch_add(input, Ordering::SeqCst);
        }
        response.usage = LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: Some(input),
            output_tokens: Some(output),
            ..LlmUsage::default()
        };
        self.billed_micro_usd.fetch_add(
            input * INPUT_PRICE + output * OUTPUT_PRICE,
            Ordering::SeqCst,
        );
    }

    fn answer(content: String, tool_calls: Vec<ToolCall>) -> Response {
        Response {
            content,
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: LlmUsage::default(),
            tool_calls,
        }
    }

    /// Flags the planted defect against the first criterion when the change
    /// contains it, and says met for every other numbered check.
    fn review(&self, conversation: &Conversation) -> String {
        self.reviews.fetch_add(1, Ordering::SeqCst);
        let question = &conversation.messages[0].content;
        let numbered = question
            .lines()
            .take_while(|line| !line.starts_with("==="))
            .filter(|line| {
                line.split_once(". ")
                    .is_some_and(|(number, _)| number.parse::<usize>().is_ok())
            })
            .count();
        let met = |from: usize| -> Vec<serde_json::Value> {
            (from..=numbered)
                .map(|index| json!({"index": index, "verdict": "met"}))
                .collect()
        };
        // WHY only the after-section: the before-section is the seed, which
        // never holds the defect, but the reviewer must judge the change.
        let changed = |file: &str| {
            question
                .split(&format!("=== {file} after the change ===\n"))
                .nth(1)
                .and_then(|rest| rest.split(&format!("=== {file} before")).next())
                .unwrap_or_default()
                .to_owned()
        };
        match self.defect {
            Some((file, line)) if changed(file).contains(line) => {
                let mut findings = vec![json!({"index": 1, "verdict": "unmet", "file": file,
                    "quote": line, "reason": "two hours, not one"})];
                findings.extend(met(2));
                json!({ "findings": findings }).to_string()
            }
            _ => json!({ "findings": met(1) }).to_string(),
        }
    }

    fn work(&self, conversation: &Conversation) -> Response {
        self.worker_calls.fetch_add(1, Ordering::SeqCst);
        let (write, prose_until_told) = match self.worker {
            Worker::Write(write) => (write, false),
            Worker::ProseUntilTold(write) => (write, true),
            Worker::ReadThenEdit {
                path,
                find,
                old,
                new,
                reads,
                limit,
            } => {
                return self.read_then_edit(conversation, path, find, (old, new), (reads, limit));
            }
        };
        if conversation
            .messages
            .iter()
            .any(|message| message.role == MessageRole::Tool)
        {
            return Self::answer("done".into(), Vec::new());
        }
        let told = conversation
            .messages
            .iter()
            .any(|message| message.source.as_deref() == Some("worker_retry_feedback"));
        if prose_until_told && !told {
            // WHY only the first call: the push-back is the same attempt's
            // next call, not a new attempt.
            if !conversation
                .messages
                .iter()
                .any(|message| message.role == MessageRole::Assistant)
            {
                self.worker_attempts.fetch_add(1, Ordering::SeqCst);
            }
            return Self::answer(
                "I would append a helper function to the file.".into(),
                Vec::new(),
            );
        }
        self.worker_attempts.fetch_add(1, Ordering::SeqCst);
        let files = preloaded_files(conversation);
        let calls = write(&files, told)
            .into_iter()
            .enumerate()
            .map(|(index, (path, content))| ToolCall {
                id: format!("call_{index}"),
                name: "write_file".into(),
                args: json!({"path": path, "content": content}),
            })
            .collect();
        Self::answer(String::new(), calls)
    }

    /// One turn of [`Worker::ReadThenEdit`]: edit when `old` is in sight
    /// (the whole file preloaded, or the range just read), else read from
    /// the outline line that names `find`; after the edit, answer.
    fn read_then_edit(
        &self,
        conversation: &Conversation,
        path: &str,
        find: &str,
        (old, new): (&str, &str),
        (reads, limit): (usize, u64),
    ) -> Response {
        let edit = || ToolCall {
            id: "call_edit".into(),
            name: "edit_file".into(),
            args: json!({"path": path, "old_text": old, "new_text": new}),
        };
        let last_call = conversation
            .messages
            .iter()
            .rev()
            .find_map(|message| message.tool_calls.last());
        let last_result = conversation
            .messages
            .iter()
            .rev()
            .find(|message| message.role == MessageRole::Tool)
            .map_or("", |message| message.content.as_str());
        match last_call.map(|call| call.name.as_str()) {
            Some("edit_file") => Self::answer("done".into(), Vec::new()),
            Some("grep_code") => {
                let found = last_result.lines().find_map(|hit| {
                    let (_, rest) = hit.split_once(&format!("{path}:"))?;
                    let (number, text) = rest.split_once(": ")?;
                    text.contains(find).then(|| number.parse::<u64>().ok())?
                });
                match found {
                    Some(line) => Self::answer(String::new(), vec![read(path, line, limit)]),
                    None => Self::answer("grep found no definition".into(), Vec::new()),
                }
            }
            Some("read_file") => {
                let read_so_far = conversation
                    .messages
                    .iter()
                    .flat_map(|message| &message.tool_calls)
                    .filter(|call| call.name == "read_file")
                    .count();
                if read_so_far < reads {
                    // WHY a fresh id: a provider names each call once.
                    let mut again = last_call.expect("a read_file call").clone();
                    again.id = format!("call_read_{read_so_far}");
                    return Self::answer(String::new(), vec![again]);
                }
                if last_result.contains(old) {
                    Self::answer(String::new(), vec![edit()])
                } else {
                    Self::answer("the line was not where the outline said".into(), Vec::new())
                }
            }
            _ => {
                self.worker_attempts.fetch_add(1, Ordering::SeqCst);
                let files = preloaded_files(conversation);
                let shown = files
                    .iter()
                    .find(|(shown, _)| shown == path)
                    .map_or("", |(_, content)| content.as_str());
                if shown.contains(old) {
                    return Self::answer(String::new(), vec![edit()]);
                }
                match shown.lines().find_map(|entry| {
                    let (number, text) = entry.split_once(": ")?;
                    text.contains(find).then(|| number.parse::<u64>().ok())?
                }) {
                    Some(line) => Self::answer(String::new(), vec![read(path, line, limit)]),
                    // WHY grep: an outline cut at its limit does not name
                    // every definition; a model looks the rest up.
                    None => {
                        let grep = ToolCall {
                            id: "call_grep".into(),
                            name: "grep_code".into(),
                            // WHY lines: the script reads the line number.
                            args: json!({"pattern": find.replace('(', "\\("), "path_glob": path, "output": "lines"}),
                        };
                        Self::answer(String::new(), vec![grep])
                    }
                }
            }
        }
    }
}

/// A `read_file` call for `limit` lines of `path` from `line`.
fn read(path: &str, line: u64, limit: u64) -> ToolCall {
    ToolCall {
        id: "call_read".into(),
        name: "read_file".into(),
        args: json!({"path": path, "offset": line, "limit": limit}),
    }
}

/// Whether `conversation` is a worker's: only a worker can write files.
fn is_worker(conversation: &Conversation) -> bool {
    conversation
        .tools
        .iter()
        .any(|tool| tool.name == "write_file")
}

/// The files a worker was shown up front, each as `(path, text after its
/// header line)`.
fn preloaded_files(conversation: &Conversation) -> Vec<(String, String)> {
    conversation
        .messages
        .iter()
        .filter_map(|message| {
            let path = message
                .source
                .as_deref()?
                .strip_prefix("repository_file:")?;
            // WHY unwrap: untrusted context reaches a model wrapped as
            // `{"koteli_untrusted_data": {"content": …}}`.
            let text = serde_json::from_str::<serde_json::Value>(&message.content)
                .ok()
                .and_then(|value| {
                    value["koteli_untrusted_data"]["content"]
                        .as_str()
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| message.content.clone());
            let content = text.split_once('\n').map_or("", |(_, rest)| rest);
            Some((path.to_owned(), content.to_owned()))
        })
        .collect()
}

#[async_trait]
impl SamplingBackend for ScriptedModels {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let mut response = self.reply(&conversation);
        self.bill(&conversation, &mut response);
        Ok(response)
    }
}

impl ScriptedModels {
    fn reply(&self, conversation: &Conversation) -> Response {
        let system = conversation.system_prompt.clone().unwrap_or_default();
        if system.starts_with("You review a code change") {
            return Self::answer(self.review(conversation), Vec::new());
        }
        if system.starts_with("You try to refute a code review") {
            // WHY met: the planted defect is the review's to find; a
            // falsifier that refuted every scenario would hide that.
            self.falsifications.fetch_add(1, Ordering::SeqCst);
            let question = &conversation.messages[0].content;
            let met: Vec<serde_json::Value> = question
                .lines()
                .take_while(|line| !line.starts_with("==="))
                .filter_map(|line| line.split_once(". ")?.0.parse::<usize>().ok())
                .map(|index| json!({"index": index, "verdict": "met"}))
                .collect();
            return Self::answer(json!({ "findings": met }).to_string(), Vec::new());
        }
        if system.starts_with("You decide which files") {
            self.gateway_calls.fetch_add(1, Ordering::SeqCst);
            let answer = json!({"groups": [], "uncertainty": "low",
                "rationale": "the files change independently",
                "recommended_mode": "small-multi-agent", "missing_information": []});
            return Self::answer(answer.to_string(), Vec::new());
        }
        if is_worker(conversation) {
            return self.work(conversation);
        }
        Self::answer("ok".into(), Vec::new())
    }
}

/// Stands in for cargo's `TypeCheck`: a `crate::b::<name>()` call in
/// `src/a.rs` needs `fn <name>(` in `src/b.rs`, and a broken call fails
/// with cargo's `--> path:line:col` naming `src/a.rs`.
struct SimulatedTypeCheck {
    repository: Arc<dyn Repository>,
}

impl SimulatedTypeCheck {
    async fn content(&self, workspace: &WorkspaceView, path: &str) -> Option<String> {
        if let Some(change) = workspace
            .changes()
            .iter()
            .find(|change| change.path == path)
        {
            return Some(String::from_utf8_lossy(&change.new_content).into_owned());
        }
        let bytes = self.repository.read_file(Path::new(path)).await.ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

#[async_trait]
impl ValidationPipeline for SimulatedTypeCheck {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        waits: &WaitClock,
    ) -> Result<ValidationReport, SystemError> {
        let mut report = BaselineValidationPipeline
            .validate(workspace, task, waits)
            .await?;
        let (Some(a), Some(b)) = (
            self.content(workspace, "src/a.rs").await,
            self.content(workspace, "src/b.rs").await,
        ) else {
            return Ok(report);
        };
        let called = a
            .split("crate::b::")
            .nth(1)
            .and_then(|rest| rest.split('(').next())
            .unwrap_or_default();
        if !called.is_empty() && !b.contains(&format!("fn {called}(")) {
            let failed = ValidationResult::failed(
                "TypeCheck",
                true,
                format!(
                    "error[E0425]: cannot find function `{called}` in module `crate::b`\n \
                     --> src/a.rs:2:15"
                ),
            );
            for result in &mut report.results {
                if result.check_name == "TypeCheck" {
                    *result = failed.clone();
                }
            }
        }
        Ok(report)
    }
}

/// The models a harness run calls, and what it prices and waits by.
struct Models {
    backend: Arc<dyn SamplingBackend>,
    /// The model the default backend calls, which its usage is priced at.
    model: String,
    provider: String,
    /// The default backend's key, for a profile of the same provider.
    api_key: Option<String>,
    profiles: HashMap<String, AgentProfile>,
    /// The delegating turn's profile, which its tasks carry.
    profile: Option<String>,
    prices: PriceTable,
    /// How long the delegation waits for its task.
    deadline: Duration,
}

/// What one scenario's harness run left behind.
struct Run {
    merged: bool,
    /// The delegation's report.
    text: String,
    /// The task tree's worker tasks: the root's children, or the root.
    worker_tasks: usize,
    /// The last top-level task's id: the one the report is about.
    root_id: String,
    /// Top-level tasks the delegation submitted again after a provider
    /// outage, each a fresh task that resumes the one before.
    resumes: usize,
    replans: usize,
    signals: Signals,
    /// Each `read_file` call on an outlined target as `path:first-last`, in
    /// order (I-029 S2, Option 6).
    outline_ranges: Vec<String>,
    /// Every failed task's message, as [`failure_line`] writes it, in the
    /// order the tasks failed.
    failures: Vec<String>,
    /// Every attempt's usage under every top-level task.
    spent: Vec<AttemptUsage>,
    /// Tasks not in a final state when the delegation returned.
    unfinished: usize,
    /// The run's tasks as `task.list` reports them.
    summaries: Vec<TaskSummary>,
    files: HashMap<String, String>,
    questions: usize,
    millis: u128,
}

impl Run {
    /// What the run's task tree cost at `prices`.
    fn cost(&self, prices: &PriceTable) -> Cost {
        self.spent
            .iter()
            .fold(Cost::default(), |cost, usage| cost.plus(prices.cost(usage)))
    }
}

async fn run(scenario: &Scenario) -> Row {
    let models = Arc::new(ScriptedModels {
        worker: scenario.worker,
        defect: scenario.defect,
        worker_attempts: AtomicUsize::new(0),
        worker_calls: AtomicUsize::new(0),
        reviews: AtomicUsize::new(0),
        falsifications: AtomicUsize::new(0),
        gateway_calls: AtomicUsize::new(0),
        billed_micro_usd: AtomicU64::new(0),
        worker_input_tokens: AtomicU64::new(0),
    });
    let run = harness(
        scenario,
        &Models {
            backend: models.clone(),
            model: MODEL.into(),
            provider: MODEL.into(),
            api_key: None,
            profiles: HashMap::new(),
            profile: None,
            prices: prices(),
            deadline: Duration::from_secs(60),
        },
    )
    .await;
    let attempts = models.worker_attempts.load(Ordering::SeqCst);
    let text = &run.text;
    Row {
        name: scenario.name,
        merged: run.merged,
        mode: plan_mode(text),
        verification: verification_of(text),
        reviewed_by: reviewed_by(text),
        review_counts: review_counts(text),
        retries: attempts.saturating_sub(run.worker_tasks),
        replans: run.replans,
        worker_calls: models.worker_calls.load(Ordering::SeqCst),
        reviews: models.reviews.load(Ordering::SeqCst),
        falsifications: models.falsifications.load(Ordering::SeqCst),
        gateway_calls: models.gateway_calls.load(Ordering::SeqCst),
        questions: run.questions,
        quality: (scenario.quality)(&run.files),
        gateway_tokens: tokens_by(text, "the policy gateway"),
        review_tokens: tokens_by(text, "the reviewer"),
        raised: text.contains("the files the change wrote made it high-risk"),
        references: text.contains("; references: "),
        criteria_reviewed: text
            .contains("The acceptance criteria were reviewed by an independent model"),
        missed_critical: scenario
            .defect
            .is_some_and(|(file, line)| run.files[file].contains(line)),
        cost: run.cost(&prices()),
        billed_micro_usd: models.billed_micro_usd.load(Ordering::SeqCst),
        worker_input_tokens: models.worker_input_tokens.load(Ordering::SeqCst),
        signals: run.signals,
        failures: run.failures.clone(),
        millis: run.millis,
    }
}

/// Runs `scenario` end to end on `models`: the real factory, runtime,
/// workflow, review, and gate over an in-memory repository, simulated
/// `TypeCheck`, and a human who answers with the scenario's `human_allows`.
/// Where a harness run works: the repository, the checks a change passes
/// before the independent review, and what the daemon adds over a project
/// directory.
struct Workspace {
    repository: Arc<dyn Repository>,
    validation: Arc<dyn ValidationPipeline>,
    code_graph: Option<CodeGraphService>,
    change_check: Option<Arc<dyn ChangeCheck>>,
    /// Whether a coordinator's steps land as one commit, as in the daemon.
    staging: bool,
    /// The delegating turn's root directory.
    root: PathBuf,
}

/// What the delegating turn asks for.
struct Delegation {
    description: String,
    targets: Vec<String>,
    criteria: Vec<String>,
    /// What the scripted human answers to a merge question.
    human_allows: bool,
}

/// One offline scenario: its seed in an in-memory repository, checked by
/// the simulated `TypeCheck`, and its targets' files read back after.
async fn harness(scenario: &Scenario, models: &Models) -> Run {
    let root = tempfile::tempdir().unwrap();
    let repository = Arc::new(InMemoryRepository::new());
    for (path, content) in scenario.seed {
        repository
            .write_file(Path::new(path), content.as_bytes())
            .await
            .unwrap();
    }
    let repository: Arc<dyn Repository> = repository;
    let workspace = Workspace {
        repository: repository.clone(),
        validation: Arc::new(SimulatedTypeCheck {
            repository: repository.clone(),
        }),
        code_graph: None,
        change_check: None,
        staging: false,
        root: root.path().into(),
    };
    let delegation = Delegation {
        description: scenario.name.into(),
        targets: scenario
            .targets
            .iter()
            .map(|target| (*target).into())
            .collect(),
        criteria: scenario
            .criteria
            .iter()
            .map(|line| (*line).into())
            .collect(),
        human_allows: scenario.human_allows,
    };
    let mut run = delegate(workspace, &delegation, models).await;

    let mut files = HashMap::new();
    // WHY skip directories: a directory target is no file; the file its
    // change writes is the defect's.
    let written = scenario
        .targets
        .iter()
        .filter(|target| !target.ends_with('/'))
        .chain(scenario.defect.iter().map(|(file, _)| file));
    for target in written {
        let bytes = repository.read_file(Path::new(target)).await.unwrap();
        files.insert(
            (*target).to_owned(),
            String::from_utf8_lossy(&bytes).into_owned(),
        );
    }
    if std::env::var_os("KOTELI_BENCHMARK_REPORTS").is_some() {
        println!("--- {} ---\n{}\n{files:#?}", scenario.name, run.text);
    }
    run.files = files;
    run
}

/// Run one delegation end to end in `workspace` on `models`: the real
/// factory, runtime, workflow, review, and gate, with a scripted human.
async fn delegate(workspace: Workspace, delegation: &Delegation, models: &Models) -> Run {
    let started = Instant::now();
    let repository = workspace.repository;
    let prices = Arc::new(models.prices.clone());
    let mut factory = ApplicationBehaviorFactory::with_profiles_and_context(
        models.backend.clone(),
        repository.clone(),
        models.model.clone(),
        models.provider.clone(),
        models.api_key.clone(),
        Some(32_000),
        models.profiles.clone(),
    )
    .with_prices(prices.clone());
    let staging = workspace.staging.then(Arc::<StagingRegistry>::default);
    if let Some(staging) = &staging {
        factory = factory.with_staging(staging.clone());
    }
    if let Some(checker) = workspace.change_check {
        factory = factory.with_change_check(checker);
    }
    if let Some(graph) = workspace.code_graph {
        factory = factory.with_code_graph(graph);
    }
    let factory = Arc::new(factory);
    let reviewing = Arc::new(ReviewingPipeline::new(
        workspace.validation,
        repository.clone(),
    ));
    // WHY the factory: the review picks its model as the daemon does; with
    // no `reviewer` profile that is the default backend.
    reviewing.install(factory.clone(), factory.reviews(), factory.disputes());
    let approvals = ChatApprovals::default();
    let mut workflow = TransactionalWorkflowDriver::new(repository.clone(), reviewing)
        .with_gate(Arc::new(approvals.clone()));
    if let Some(staging) = staging {
        workflow = workflow.with_staging(staging);
    }
    let workflow = Arc::new(workflow);
    let mut outlined = BTreeSet::new();
    for target in &delegation.targets {
        if repository
            .read_file(Path::new(target))
            .await
            .is_ok_and(|bytes| bytes.len() > PRELOAD_WHOLE_MAX_BYTES)
        {
            outlined.insert(target.clone());
        }
    }
    let outlined_targets = outlined.len();
    let journal = Arc::new(CountingJournal::new(outlined));
    let bus = Arc::new(EventBus::with_journal(journal.clone()));
    let mut runtime = Runtime::new(
        bus.clone(),
        Arc::new(RwLock::new(Scheduler::new(1))),
        workflow,
        factory.clone(),
    );
    let handle = runtime.handle();
    factory.install_runtime(handle.clone()).unwrap();
    let running = tokio::spawn(async move { runtime.run().await });
    let pipeline = CodingTaskPipeline {
        limits: WaitLimits {
            deadline: models.deadline,
            poll: Duration::from_millis(5),
        },
        // WHY off: the benchmark measures what runs once a delegation is
        // accepted, and its one-target scenarios stand for a step a split
        // hands one worker; the guard (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus),
            workspace.root.clone(),
        )
        .with_approvals(approvals)
        .with_plans(factory.plans())
        .with_reviews(factory.reviews())
    };
    let (delegating, _) = turn(&workspace.root, delegating_grant());
    let (sender, mut receiver) = mpsc::channel(256);
    delegating.progress.set(sender).await;
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: models.profile.clone(),
            ..delegating
        })
        .unwrap();
    let questions = Arc::new(AtomicUsize::new(0));
    let human = {
        let questions = questions.clone();
        let allows = delegation.human_allows;
        tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                if let ChatEvent::ConfirmRequest { response, .. } = event {
                    questions.fetch_add(1, Ordering::SeqCst);
                    let _ = response.send(match allows {
                        true => ConfirmationAction::AllowOnce,
                        false => ConfirmationAction::Deny,
                    });
                }
            }
        })
    };

    let mut args = json!({"description": delegation.description, "targets": delegation.targets});
    if !delegation.criteria.is_empty() {
        args["acceptance_criteria"] = json!(delegation.criteria);
    }
    let logged = Arc::new(LoggedSignals::default());
    // WHY the thread's default: the tests run on a current-thread runtime,
    // so every worker logs on this thread, and parallel tests on others
    // count nothing here.
    let counting = count_signals(logged.clone());
    let result = tool.call(args).await;
    drop(counting);

    let snapshot = handle.snapshot().await.unwrap();
    let tasks: Vec<&Task> = snapshot.tasks().values().collect();
    // WHY every root: after a provider outage the delegation submits a
    // fresh top-level task that resumes the failed one; the last is the
    // one its report is about, and every one of them spent.
    let mut roots: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.parent.is_none())
        .copied()
        .collect();
    roots.sort_by_key(|task| task.created_at);
    let root_task = *roots.last().unwrap();
    let children: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.parent == Some(root_task.id))
        .copied()
        .collect();
    let targets_of = |task: &Task| -> Vec<String> {
        task.writable_paths()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    };
    let replans = children
        .iter()
        .filter(|joined| {
            let joined = targets_of(joined);
            children.iter().any(|child| {
                let child = targets_of(child);
                joined.len() > child.len() && child.iter().all(|target| joined.contains(target))
            })
        })
        .count();
    let worker_tasks = children.len().max(1);
    let mut sub_tasks: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.parent.is_some())
        .copied()
        .collect();
    // WHY the id: a coordinator's steps carry its own `created_at`, and
    // task ids are UUIDv7, which one process issues in increasing order.
    sub_tasks.sort_by_key(|task| task.id.0);
    let sub_tasks: Vec<(bool, Vec<String>)> = sub_tasks
        .into_iter()
        .map(|task| (task.state == TaskState::Merged, targets_of(task)))
        .collect();
    let spent = roots
        .iter()
        .flat_map(|root| snapshot.spent_under(root.id))
        .collect();
    let unfinished = tasks
        .iter()
        .filter(|task| !task.state.is_terminal())
        .count();
    let summaries = TaskService::new(handle.clone())
        .with_prices(prices)
        .with_plans(factory.plans())
        .list_tasks()
        .await
        .unwrap();

    drop(tool);
    handle.shutdown().await.unwrap();
    running.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), human)
        .await
        .expect("the turn's channel closes with the tool")
        .unwrap();

    let (merged, text) = match result {
        ToolResult::Text(text) => (true, text),
        ToolResult::Error(text) => (false, text),
    };
    // WHY copied out first: a guard taken inside the struct expression would
    // live to its end, and a second lock of the same mutex there deadlocks.
    let ranges = journal.outline_ranges.lock().unwrap().clone();
    let (outline_lines, outline_lines_again) = outline_lines(&ranges);
    Run {
        merged,
        text,
        worker_tasks,
        root_id: root_task.id.to_string(),
        resumes: roots.len() - 1,
        replans,
        signals: Signals {
            push_backs: logged.push_backs.load(Ordering::SeqCst),
            budget_warnings: logged.budget_warnings.load(Ordering::SeqCst),
            warned_finished: warned_finished(&logged, &snapshot),
            no_progress_stops: logged.no_progress_stops.load(Ordering::SeqCst),
            budget_refusals: logged.budget_refusals.load(Ordering::SeqCst),
            empty_changes: TaskStats::from_tasks(&summaries)
                .attempts
                .failed_checks
                .get(FILES_WRITTEN_CHECK)
                .copied()
                .unwrap_or(0),
            outlined_targets,
            outline_reads: journal.outline_reads.load(Ordering::SeqCst),
            outline_lines,
            outline_lines_again,
            staged_reruns: staged_reruns(&sub_tasks),
        },
        outline_ranges: ranges
            .iter()
            .map(|(path, first, last)| format!("{path}:{first}-{last}"))
            .collect(),
        failures: journal
            .failures
            .lock()
            .unwrap()
            .iter()
            .map(|message| failure_line(message, models.api_key.as_deref()))
            .collect(),
        spent,
        unfinished,
        summaries,
        files: HashMap::new(),
        questions: questions.load(Ordering::SeqCst),
        millis: started.elapsed().as_millis(),
    }
}

/// The state the report's `Verification (by the system):` line names.
/// The model a review named in its `; reviewed by …` suffix.
/// The counts a passed review recorded, `-` when none passed.
fn review_counts(report: &str) -> String {
    report
        .split("not verification: ")
        .nth(1)
        .and_then(|rest| rest.split(";").next())
        .unwrap_or("-")
        .to_owned()
}

/// The `N by <spender>` count of the report's usage line, as in
/// `(10 by the policy gateway, 20 by the reviewer)`; 0 when it names none.
fn tokens_by(report: &str, spender: &str) -> u64 {
    let marker = format!(" by {spender}");
    report
        .split(marker.as_str())
        .next()
        .filter(|head| head.len() < report.len())
        .and_then(|head| head.rsplit(['(', ' ']).next())
        .and_then(|count| count.parse().ok())
        .unwrap_or(0)
}

fn reviewed_by(report: &str) -> String {
    report
        .split("; reviewed by ")
        .nth(1)
        .and_then(|rest| rest.split(")").next())
        .map_or_else(|| "-".to_owned(), |label| format!("{label})"))
}

/// The mode the policy chose, from the report's `Plan (by the system):`
/// line; `unknown` when the report has none.
fn plan_mode(report: &str) -> &'static str {
    let mode = report
        .split("Plan (by the system): ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_default();
    ["single", "small-multi-agent", "full-orchestrated"]
        .into_iter()
        .find(|known| *known == mode)
        .unwrap_or("unknown")
}

fn verification_of(report: &str) -> String {
    report
        .split("Verification (by the system): ")
        .nth(1)
        .and_then(|rest| rest.split([' ', '\n']).next())
        .unwrap_or("-")
        .to_owned()
}

/// `micro` millionths of a dollar, as `$0.012345`.
fn usd(micro: u64) -> String {
    format!("${}.{:06}", micro / 1_000_000, micro % 1_000_000)
}

fn print(rows: &[Row]) {
    println!(
        "\n| # | scenario | outcome | mode | verification | retries | re-plans | model calls \
         (worker/review/gateway) | cost | reviewed by | human questions | quality met | missed critical \
         | signals p/e/o/r/l/a/s/w/f/n/u | ms |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (index, row) in rows.iter().enumerate() {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {}/{}/{} | {} | {} | {} | {} | {} | {} | {} |",
            index + 1,
            row.name,
            if row.merged { "merged" } else { "not merged" },
            row.mode,
            row.verification,
            row.retries,
            row.replans,
            row.worker_calls,
            row.reviews,
            row.gateway_calls,
            usd(row.cost.micro_usd),
            row.reviewed_by,
            row.questions,
            if row.quality { "yes" } else { "no" },
            if row.missed_critical { "YES" } else { "no" },
            row.signals.cell(),
            row.millis
        );
    }
    println!("\nfailed tasks by scenario:");
    for row in rows.iter().filter(|row| !row.failures.is_empty()) {
        for message in &row.failures {
            println!("  {}: {message}", row.name);
        }
    }
    let count = |test: fn(&Row) -> bool| rows.iter().filter(|row| test(row)).count();
    println!(
        "\nscenarios {} · merged {} · quality met {} · missed critical errors {} · retries {} · \
         re-plans {} · model calls {} · cost {} ({}) · human questions {}\n",
        rows.len(),
        count(|row| row.merged),
        count(|row| row.quality),
        count(|row| row.missed_critical),
        rows.iter().map(|row| row.retries).sum::<usize>(),
        rows.iter().map(|row| row.replans).sum::<usize>(),
        rows.iter()
            .map(|row| row.worker_calls + row.reviews + row.gateway_calls)
            .sum::<usize>(),
        usd(rows.iter().map(|row| row.cost.micro_usd).sum()),
        prices().as_of.unwrap_or_default(),
        rows.iter().map(|row| row.questions).sum::<usize>(),
    );
}

#[tokio::test]
async fn orchestration_benchmark() {
    let scenarios = scenarios();
    let mut rows = Vec::new();
    for scenario in &scenarios {
        rows.push(run(scenario).await);
    }
    print(&rows);

    for (scenario, row) in scenarios.iter().zip(&rows) {
        let measured = Expected {
            merged: row.merged,
            mode: row.mode,
            retries: row.retries,
            replans: row.replans,
            questions: row.questions,
            reviews: row.reviews,
        };
        assert_eq!(measured, scenario.expect, "{}: {row:?}", scenario.name);
        assert!(row.quality, "{}: quality not met: {row:?}", scenario.name);
        assert_eq!(
            row.references,
            scenario.name.contains("stay"),
            "{}: only linked targets name a reference",
            scenario.name
        );
        if row.merged && row.reviews > 0 {
            assert_eq!(
                row.reviewed_by, "the implementer's model (scripted)",
                "{}: with no reviewer profile the review says it shared the model",
                scenario.name
            );
            // WHY two more for high risk only: the security checks come
            // with a security-sensitive file, which no elevated-risk change has.
            let specialist = if scenario.name.starts_with("elevated-risk") {
                0
            } else {
                2
            };
            let reviewed = scenario.criteria.len() + specialist;
            assert_eq!(
                row.review_counts,
                format!("{reviewed} of {reviewed} criteria met"),
                "{}: the criteria and any specialist checks were reviewed",
                scenario.name
            );
        }
        if row.merged && !scenario.criteria.is_empty() {
            assert!(
                row.criteria_reviewed,
                "{}: a merged change's criteria were reviewed, and the report says so",
                scenario.name
            );
        }
        // WHY 10 each: every scripted answer reports 10 tokens.
        assert_eq!(
            row.gateway_tokens,
            10 * row.gateway_calls as u64,
            "{}: the report counts the gateway's tokens",
            scenario.name
        );
        assert_eq!(
            row.review_tokens,
            10 * (row.reviews + row.falsifications) as u64,
            "{}: the report counts the reviewer's tokens",
            scenario.name
        );
        assert_eq!(
            row.raised,
            scenario.targets.iter().any(|target| target.ends_with('/')),
            "{}: only a directory change's written files raise its risk",
            scenario.name
        );
        assert!(
            !row.missed_critical,
            "{}: a planted defect merged",
            scenario.name
        );
        // WHY exact: every model call the system made lands in some task
        // attempt's usage, priced at its model; a call left out of the
        // record (or an unpriced one) would show here.
        assert_eq!(
            (row.cost.micro_usd, row.cost.unpriced_tokens),
            (row.billed_micro_usd, 0),
            "{}: the recorded cost is what the models billed",
            scenario.name
        );
        assert!(row.cost.micro_usd > 0, "{}: nothing priced", scenario.name);
        // WHY exact: each scripted worker does one known thing; any other
        // count means the signal counts something else.
        let signals = match scenario.worker {
            Worker::ProseUntilTold(_) => Signals {
                push_backs: 1,
                empty_changes: 1,
                ..Signals::default()
            },
            Worker::ReadThenEdit { reads, limit, .. } => Signals {
                outlined_targets: 1,
                outline_reads: reads,
                outline_lines: reads * limit as usize,
                outline_lines_again: (reads - 1) * limit as usize,
                ..Signals::default()
            },
            // WHY one: the joined step writes `src/a.rs` again after its own
            // step had merged it.
            Worker::Write(_) if row.replans > 0 => Signals {
                staged_reruns: 1,
                ..Signals::default()
            },
            // WHY one: its second attempt fails the review exactly as the
            // first did, so the system stops the retries (I-034 S2).
            Worker::Write(_) if scenario.name == "high-risk, defect on every attempt" => Signals {
                no_progress_stops: 1,
                ..Signals::default()
            },
            Worker::Write(_) => Signals::default(),
        };
        assert_eq!(row.signals, signals, "{}: the run's signals", scenario.name);
        // WHY: a run that did not merge says why; a clean one has nothing to say.
        if !row.merged {
            assert!(
                !row.failures.is_empty(),
                "{}: a failed run keeps its failure: {row:?}",
                scenario.name
            );
        }
        if scenario.name == "one low-risk file" {
            assert_eq!(row.failures, Vec::<String>::new(), "{}", scenario.name);
        }
        if let Worker::ReadThenEdit { reads, .. } = scenario.worker
            && reads > 1
        {
            println!(
                "{}: the worker's calls billed {} input tokens over {reads} reads",
                scenario.name, row.worker_input_tokens
            );
            // WHY the default task budget: the live run's worker read its
            // outlined target 13 times and went over 200,000 (I-029). Without
            // stubs this scenario overflowed the 32,000-token window after 8
            // reads and merged nothing; with them it merges at 134,565.
            assert!(
                row.worker_input_tokens < 200_000,
                "{}: the worker spent {} input tokens, more than the default budget",
                scenario.name,
                row.worker_input_tokens
            );
        } else if let Worker::ReadThenEdit { path, .. } = scenario.worker {
            let (_, seed) = scenario
                .seed
                .iter()
                .find(|(seeded, _)| *seeded == path)
                .expect("the edited file is seeded");
            let whole = seed.len().div_ceil(4) as u64;
            println!(
                "{}: the worker's calls billed {} input tokens; the file whole is {whole}",
                scenario.name, row.worker_input_tokens
            );
            // WHY one whole file: shown whole and re-sent every turn, the
            // file cost it on each of the worker's turns: 99,122 input tokens over two
            // in a window large enough to hold it, and in 32,000 it overflowed (I-027 S3).
            assert!(
                row.worker_input_tokens < whole,
                "{}: the worker spent {} input tokens, more than the file whole ({whole})",
                scenario.name,
                row.worker_input_tokens
            );
        }
    }
}

/// The lines `ranges` asked for, and of them the lines an earlier range of
/// the same file had asked for.
fn outline_lines(ranges: &[(String, usize, usize)]) -> (usize, usize) {
    let mut seen: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    let (mut lines, mut again) = (0, 0);
    for (path, first, last) in ranges {
        let seen = seen.entry(path.as_str()).or_default();
        for line in *first..=*last {
            lines += 1;
            if !seen.insert(line) {
                again += 1;
            }
        }
    }
    (lines, again)
}

/// Sub-tasks in creation order, each as whether it staged its change and
/// the targets it wrote.
fn staged_reruns(sub_tasks: &[(bool, Vec<String>)]) -> usize {
    sub_tasks
        .iter()
        .enumerate()
        .filter(|(index, (_, targets))| {
            sub_tasks[..*index].iter().any(|(staged, earlier)| {
                *staged && earlier.iter().any(|target| targets.contains(target))
            })
        })
        .count()
}

/// The size above which a worker is shown a target as an outline, not
/// whole. WHY a copy: `koteli-agents` keeps its own private; the
/// *large target* scenario's `outlined_targets` fails if they part.
const PRELOAD_WHOLE_MAX_BYTES: usize = 32 * 1024;

/// The in-memory journal, counting `read_file` calls on `outlined` targets
/// as they are appended. WHY in the journal: every event passes through it
/// in order, where a subscriber could lag behind a worker's token stream.
struct CountingJournal {
    inner: InMemoryEventJournal,
    outlined: BTreeSet<String>,
    outline_reads: AtomicUsize,
    /// Each of those calls' file and the lines it asked for, in order.
    outline_ranges: std::sync::Mutex<Vec<(String, usize, usize)>>,
    /// Every `TaskFailed` message, in order.
    failures: std::sync::Mutex<Vec<String>>,
}

impl CountingJournal {
    fn new(outlined: BTreeSet<String>) -> Self {
        Self {
            inner: InMemoryEventJournal::new(4096),
            outlined,
            outline_reads: AtomicUsize::new(0),
            outline_ranges: std::sync::Mutex::default(),
            failures: std::sync::Mutex::default(),
        }
    }
}

#[async_trait]
impl EventJournal for CountingJournal {
    async fn append(&self, record: EventRecord) -> Result<EventCursor, EventJournalError> {
        if let Event::AgentNodeToolCall { tool, args, .. } = &record.event
            && tool == "read_file"
            && let Ok(args) = serde_json::from_str::<serde_json::Value>(args)
            && let Some(path) = args["path"].as_str()
            && self.outlined.contains(path.trim_start_matches("./"))
        {
            self.outline_reads.fetch_add(1, Ordering::SeqCst);
            let window = LineWindow::new(args["offset"].as_u64(), args["limit"].as_u64());
            self.outline_ranges.lock().unwrap().push((
                path.trim_start_matches("./").to_string(),
                window.offset(),
                window.offset() + window.limit() - 1,
            ));
        }
        if let Event::TaskFailed(_, error) = &record.event {
            self.failures.lock().unwrap().push(error.to_string());
        }
        self.inner.append(record).await
    }

    async fn replay(&self, cursor: EventCursor) -> Result<EventReplay, EventJournalError> {
        self.inner.replay(cursor).await
    }

    async fn oldest_cursor(&self) -> EventCursor {
        self.inner.oldest_cursor().await
    }

    async fn event_count(&self) -> u64 {
        self.inner.event_count().await
    }

    async fn events_for_task(&self, task_id: TaskId) -> Vec<EventRecord> {
        self.inner.events_for_task(task_id).await
    }

    async fn events_for_agent(&self, agent_id: AgentId) -> Vec<EventRecord> {
        self.inner.events_for_agent(agent_id).await
    }
}

/// Characters of a failure message the scorecard keeps.
const FAILURE_LINE_CHARS: usize = 300;

/// `message` on one line: `key` masked, ids as `<id>`, at most
/// [`FAILURE_LINE_CHARS`] characters, so identical failures group.
fn failure_line(message: &str, key: Option<&str>) -> String {
    let mut text = message.to_owned();
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        text = text.replace(key, "[key]");
    }
    let text = mask_ids(&text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= FAILURE_LINE_CHARS {
        return line;
    }
    let mut short: String = line.chars().take(FAILURE_LINE_CHARS).collect();
    short.push('…');
    short
}

/// `text` with every UUID (`8-4-4-4-12` hex digits) as `<id>`.
fn mask_ids(text: &str) -> String {
    const GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    let uuid_at = |rest: &str| -> Option<usize> {
        let bytes = rest.as_bytes();
        let mut at = 0;
        for (index, len) in GROUPS.iter().enumerate() {
            if index > 0 {
                (bytes.get(at) == Some(&b'-')).then_some(())?;
                at += 1;
            }
            let group = bytes.get(at..at + len)?;
            group.iter().all(u8::is_ascii_hexdigit).then_some(())?;
            at += len;
        }
        Some(at)
    };
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        match uuid_at(rest) {
            Some(len) => {
                masked.push_str("<id>");
                rest = &rest[len..];
            }
            None => {
                masked.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    masked
}

#[test]
fn a_failure_line_masks_the_key_and_ids_and_stays_short() {
    let line = failure_line(
        "Task task-01a1e6f9-1b90-7503-8a7d-aadbb9fe72af failed:\n  backend think error: 401 \
         for key sk-secret on agent 01a1e6f9-1bb6-7f52-84f5-6ef829445946",
        Some("sk-secret"),
    );
    assert_eq!(
        line,
        "Task task-<id> failed: backend think error: 401 for key [key] on agent <id>"
    );
    let long = failure_line(&"x".repeat(1000), None);
    assert_eq!(long.chars().count(), FAILURE_LINE_CHARS + 1);
    assert!(long.ends_with('…'));
}

/// What the worker logs when it pushes back on an answer with no file.
const PUSH_BACK_LOG: &str = "pushing back once";
/// What the worker logs when it warns that most of its budget is spent.
const BUDGET_WARNING_LOG: &str = "budget warning sent";
/// What the runtime logs when it stops retries for no progress.
const NO_PROGRESS_LOG: &str = "retries stopped: no progress";
/// What the runtime or the factory logs when it refuses a retry.
const BUDGET_REFUSAL_LOG: &str = "retry refused: the budget cannot cover another attempt";

/// The signals a run's log lines carry.
#[derive(Default)]
struct LoggedSignals {
    push_backs: AtomicUsize,
    budget_warnings: AtomicUsize,
    no_progress_stops: AtomicUsize,
    budget_refusals: AtomicUsize,
    /// The `task` field of each budget warning.
    warned_tasks: std::sync::Mutex<Vec<String>>,
}

/// Of the tasks `logged` warned about their budget, those whose last
/// attempt in `snapshot` did not fail for its budget.
fn warned_finished(
    logged: &LoggedSignals,
    snapshot: &koteli_core::runtime::RuntimeSnapshot,
) -> usize {
    let last = snapshot
        .tasks()
        .values()
        .filter_map(|task| {
            let outcome = snapshot.timing(task.id)?.attempts.last()?.outcome;
            Some((task.id.to_string(), outcome))
        })
        .collect();
    count_warned_finished(&logged.warned_tasks.lock().unwrap(), &last)
}

/// How many distinct tasks of `warned` have a last attempt in `last` that
/// did not fail for its budget; a task `last` does not know counts none.
fn count_warned_finished(
    warned: &[String],
    last: &HashMap<String, koteli_core::runtime::AttemptOutcome>,
) -> usize {
    let warned: std::collections::BTreeSet<&String> = warned.iter().collect();
    warned
        .into_iter()
        .filter(|id| {
            last.get(*id).is_some_and(|outcome| {
                *outcome
                    != koteli_core::runtime::AttemptOutcome::Failed(
                        koteli_core::runtime::FailureKind::Budget,
                    )
            })
        })
        .count()
}

/// Counts the log lines of [`LoggedSignals`] while it is the thread's
/// default subscriber. WHY log lines: these decisions are published nowhere
/// else, and a benchmark adds no wire event for itself; the scenarios that
/// produce them fail if a line changes.
struct SignalCounter(Arc<LoggedSignals>);

impl tracing::Subscriber for SignalCounter {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event()
            && ["koteli_agents", "koteli_core", "koteli_application"]
                .iter()
                .any(|target| metadata.target().starts_with(target))
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        #[derive(Default)]
        struct Fields {
            message: String,
            task: Option<String>,
        }
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                match field.name() {
                    "message" => self.message = format!("{value:?}"),
                    "task" => self.task = Some(format!("{value:?}")),
                    _ => {}
                }
            }

            // WHY: a `&str` field arrives here, without the quotes its
            // `Debug` form would add.
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                match field.name() {
                    "message" => self.message = value.to_owned(),
                    "task" => self.task = Some(value.to_owned()),
                    _ => {}
                }
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let signals = &self.0;
        let counter = if fields.message.contains(PUSH_BACK_LOG) {
            &signals.push_backs
        } else if fields.message.contains(BUDGET_WARNING_LOG) {
            signals.warned_tasks.lock().unwrap().extend(fields.task);
            &signals.budget_warnings
        } else if fields.message.contains(NO_PROGRESS_LOG) {
            &signals.no_progress_stops
        } else if fields.message.contains(BUDGET_REFUSAL_LOG) {
            &signals.budget_refusals
        } else {
            return;
        };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Makes [`SignalCounter`] this thread's default subscriber while the
/// returned guard lives.
fn count_signals(logged: Arc<LoggedSignals>) -> Counting {
    let counting = tracing::subscriber::set_default(SignalCounter(logged));
    // WHY a second dispatcher: while at most one is registered, tracing-core
    // decides a line's interest, the first time any thread reaches it, from
    // that thread's own default only. Another test's thread, with none,
    // then caches "never" for the whole process, and this thread's counter
    // misses the line (T-192). With two registered, the interest is built
    // from every registered dispatcher, the counter among them.
    let peer = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    Counting {
        _counting: counting,
        _peer: peer,
    }
}

/// While it lives, [`SignalCounter`] counts this thread's lines.
struct Counting {
    _counting: tracing::subscriber::DefaultGuard,
    _peer: tracing::Dispatch,
}

// WHY another thread: the other tests of this binary reach the runtime's
// "retries stopped" line on their own threads, and tracing caches a line's
// interest when it is first reached, process wide (T-192).
#[test]
fn the_signal_counter_counts_a_line_another_thread_reached_first() {
    fn stop() {
        tracing::warn!(target: "koteli_core::runtime::outcome", "retries stopped: no progress");
    }
    let logged = Arc::new(LoggedSignals::default());
    let counting = count_signals(logged.clone());
    std::thread::spawn(stop).join().unwrap();
    stop();
    drop(counting);

    assert_eq!(logged.no_progress_stops.load(Ordering::SeqCst), 1);
}

#[test]
fn the_signal_counter_counts_each_decision_line_and_keeps_the_warned_tasks() {
    let logged = Arc::new(LoggedSignals::default());
    let counting = count_signals(logged.clone());
    // The lines as their sources log them, under their sources' targets.
    tracing::info!(target: "koteli_agents::worker::events", task = "task-1", spent = 170u64, budget = 200u64, "budget warning sent");
    tracing::warn!(target: "koteli_core::runtime::outcome", task = "task-2", earlier = 1, last = 2, "retries stopped: no progress");
    tracing::warn!(target: "koteli_core::runtime::outcome", task = "task-3", "retry refused: the budget cannot cover another attempt");
    tracing::warn!(target: "koteli_application::agent::factory", task = "task-4", "retry refused: the budget cannot cover another attempt");
    tracing::info!(target: "koteli_agents::worker", "pushing back once");
    tracing::info!(target: "koteli_infrastructure", "budget warning sent");
    tracing::info!(target: "koteli_core::runtime", "task retry budget exhausted");
    drop(counting);

    assert_eq!(logged.budget_warnings.load(Ordering::SeqCst), 1);
    assert_eq!(*logged.warned_tasks.lock().unwrap(), ["task-1"]);
    assert_eq!(logged.no_progress_stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        logged.budget_refusals.load(Ordering::SeqCst),
        2,
        "runtime and factory"
    );
    assert_eq!(logged.push_backs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_warned_task_counts_as_finished_unless_its_last_attempt_ran_out_of_budget() {
    use koteli_core::runtime::{AttemptOutcome, FailureKind};
    let last = HashMap::from([
        ("committed".to_owned(), AttemptOutcome::Committed),
        (
            "checks".to_owned(),
            AttemptOutcome::Failed(FailureKind::Checks),
        ),
        (
            "ran out".to_owned(),
            AttemptOutcome::Failed(FailureKind::Budget),
        ),
    ]);
    let warned = ["committed", "checks", "ran out", "unknown", "committed"].map(str::to_owned);
    assert_eq!(
        count_warned_finished(&warned, &last),
        2,
        "committed and checks; a repeat warning counts its task once"
    );
}

#[test]
fn a_sub_task_counts_as_run_again_when_an_earlier_one_staged_a_target_it_writes() {
    let task = |staged: bool, targets: &[&str]| {
        (
            staged,
            targets.iter().map(|target| (*target).to_owned()).collect(),
        )
    };
    // A parent's first attempt: `a` staged, `b` failed. Its retry runs both
    // again; only `a`'s re-run repeats staged work. A re-plan that joins
    // `a` with `c` repeats it too.
    let sub_tasks = [
        task(true, &["a.rs"]),
        task(false, &["b.rs"]),
        task(true, &["a.rs"]),
        task(true, &["b.rs"]),
        task(false, &["a.rs", "c.rs"]),
    ];
    assert_eq!(staged_reruns(&sub_tasks), 2);
    assert_eq!(staged_reruns(&sub_tasks[..2]), 0);
    assert_eq!(staged_reruns(&[]), 0);
}

#[test]
fn outline_lines_count_lines_asked_for_again_per_file() {
    let ranges = |list: &[(&str, usize, usize)]| {
        list.iter()
            .map(|(path, first, last)| (path.to_string(), *first, *last))
            .collect::<Vec<_>>()
    };
    // Pages through new lines: none again.
    assert_eq!(
        outline_lines(&ranges(&[("a", 1, 10), ("a", 11, 20)])),
        (20, 0)
    );
    // The same lines in another file are not again.
    assert_eq!(
        outline_lines(&ranges(&[("a", 1, 10), ("b", 1, 10)])),
        (20, 0)
    );
    // A window read again, and one overlapping by half.
    assert_eq!(
        outline_lines(&ranges(&[("a", 1, 10), ("a", 1, 10), ("a", 6, 15)])),
        (30, 15)
    );
    assert_eq!(outline_lines(&[]), (0, 0));
}

mod history;
mod live;
