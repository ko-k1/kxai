//! Validated, immutable inputs for one file-scoped code worker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::chat::LlmRequestContext;
use koteli_core::context::{Section, SectionBody};
use koteli_core::dispute::DisputeLedger;
use koteli_core::execution::{CheckpointStore, WorkerCheckpoint};
use koteli_core::handoff::HandoffLedger;
use koteli_core::model::SamplingBackend;
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{ChatMessage, Tool};
use koteli_core::tool_loop::{TokenMeter, ToolLoopConfig};

use super::StagedWrites;
use koteli_shared::error::RepoError;
use koteli_shared::id::AgentId;
use koteli_shared::task::{ContextKind, Scope, Task};

use crate::task_shape::{FileContextError, validate_file_context_refs};

use super::clock::WorkerClock;
use super::outline::preload;
use super::prompt::{is_binary_target, is_code_target};

const MAX_TOOL_TURNS: u32 = 25;
const MAX_TOOL_TURN_CONTINUATIONS: u32 = 7;
const MAX_CONTEXT_FILE_BYTES: usize = 1024 * 1024;
const MAX_CONTEXT_TOTAL_BYTES: usize = 4 * MAX_CONTEXT_FILE_BYTES;

/// Provider-neutral model binding used by one code worker.
pub struct CodeModelContext {
    backend: Arc<dyn SamplingBackend>,
    model_name: String,
    system_prompt: String,
    context_window: Option<u64>,
}

impl CodeModelContext {
    pub fn new(
        backend: Arc<dyn SamplingBackend>,
        model_name: String,
        system_prompt: String,
        context_window: Option<u64>,
    ) -> Self {
        Self {
            backend,
            model_name,
            system_prompt,
            context_window,
        }
    }
}

/// Complete application-composed input for a code worker.
pub struct CodeWorkerInput {
    task: Task,
    agent_id: AgentId,
    repository: Arc<dyn Repository>,
    tools: Vec<Arc<dyn Tool>>,
    model: CodeModelContext,
    code_map: Option<String>,
    project_memory: Option<String>,
    recent_events: Option<String>,
    world_version: Option<u64>,
    unknown_sections: Vec<(&'static str, String)>,
    world_facts: Option<String>,
    world_notes: Vec<String>,
    guidance: Option<ChatMessage>,
    memory: Vec<ChatMessage>,
    meter: Option<Arc<TokenMeter>>,
    checkpoints: Option<Checkpointing>,
    resume: Option<WorkerCheckpoint>,
    resumed_asks: Vec<String>,
    resumed_control: Option<koteli_core::execution::ControlRequest>,
    stall_reroute: bool,
    /// Whether `resume` continues an attempt whose reads went stale, not an
    /// interrupted one.
    after_stale_reads: bool,
    pinned_reads: Option<Arc<WorkspaceRepository>>,
    staged_writes: Option<Arc<StagedWrites>>,
    background_checks: Option<Arc<crate::check_change::BackgroundChecks>>,
    background_answers: Option<Arc<crate::ask_human::BackgroundAnswers>>,
}

/// Where a worker saves its checkpoint after each completed turn.
#[derive(Clone)]
pub struct Checkpointing {
    pub(super) store: Arc<dyn CheckpointStore>,
    /// The files the worker handed to sub-tasks, saved with each checkpoint.
    pub(super) handoff: Option<Arc<HandoffLedger>>,
    /// The review disputes of the worker's task, saved with each checkpoint.
    pub(super) disputes: Option<Arc<DisputeLedger>>,
}

impl CodeWorkerInput {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        repository: Arc<dyn Repository>,
        tools: Vec<Arc<dyn Tool>>,
        model: CodeModelContext,
    ) -> Self {
        Self {
            task,
            agent_id,
            repository,
            tools,
            model,
            code_map: None,
            project_memory: None,
            recent_events: None,
            world_version: None,
            unknown_sections: Vec::new(),
            world_facts: None,
            world_notes: Vec::new(),
            guidance: None,
            memory: Vec::new(),
            meter: None,
            checkpoints: None,
            resume: None,
            resumed_asks: Vec::new(),
            resumed_control: None,
            stall_reroute: false,
            after_stale_reads: false,
            pinned_reads: None,
            staged_writes: None,
            background_checks: None,
            background_answers: None,
        }
    }

    /// Take the sub-task changes `writes` receives into the worker's change
    /// list after each `spawn_subtask` call, so they land with its commit
    /// and are saved with its checkpoint (I-012).
    /// The attempt's `check_change` started without waiting (I-059 S4c):
    /// the worker reads a finished one before its next turn, and waits for a
    /// running one when it answers.
    pub fn with_background_checks(
        mut self,
        checks: Arc<crate::check_change::BackgroundChecks>,
    ) -> Self {
        self.background_checks = Some(checks);
        self
    }

    /// The attempt's `ask_human` asked without waiting (I-072 S2): the
    /// worker reads an answer before its next turn, and waits for one still
    /// to come when it answers.
    pub fn with_background_answers(
        mut self,
        answers: Arc<crate::ask_human::BackgroundAnswers>,
    ) -> Self {
        self.background_answers = Some(answers);
        self
    }

    pub fn with_staged_writes(mut self, writes: Arc<StagedWrites>) -> Self {
        self.staged_writes = Some(writes);
        self
    }

    /// Advance `overlay`, the worker's private overlay beneath its
    /// repository, before each model turn, so the turn reads the files as
    /// they are then and keeps reading that version while other tasks
    /// commit ([`WorkspaceRepository::advance`]).
    pub fn with_pinned_reads(mut self, overlay: Arc<WorkspaceRepository>) -> Self {
        self.pinned_reads = Some(overlay);
        self
    }

    /// Save a checkpoint in `store` after each completed turn, with the
    /// files handed off through `handoff` and the task's state in
    /// `disputes`.
    pub fn with_checkpoints(
        mut self,
        store: Arc<dyn CheckpointStore>,
        handoff: Option<Arc<HandoffLedger>>,
        disputes: Option<Arc<DisputeLedger>>,
    ) -> Self {
        self.checkpoints = Some(Checkpointing {
            store,
            handoff,
            disputes,
        });
        self
    }

    /// Continue from `checkpoint` instead of starting the task over.
    ///
    /// INVARIANT: the caller already staged the checkpoint's files in the
    /// repository the worker reads, and charged its spent tokens to the
    /// task's budget.
    /// Asks a human sent the interrupted attempt that its checkpoint does
    /// not hold (I-059 S4b): the resumed worker gets them before its next
    /// turn, as the human messages they were. Only with a resume.
    /// Whether a stall ends the attempt so it can move to a stronger tier
    /// (I-075 S2); without one it is only logged.
    pub fn with_stall_reroute(mut self, reroute: bool) -> Self {
        self.stall_reroute = reroute;
        self
    }

    /// The control request a resumed worker starts under (I-072 S3).
    pub fn with_resumed_control(
        mut self,
        control: Option<koteli_core::execution::ControlRequest>,
    ) -> Self {
        self.resumed_control = control;
        self
    }

    pub fn with_resumed_asks(mut self, asks: Vec<String>) -> Self {
        self.resumed_asks = asks;
        self
    }

    pub fn with_resume(mut self, checkpoint: WorkerCheckpoint) -> Self {
        self.resume = Some(checkpoint);
        self
    }

    /// Continue from `checkpoint`, the last attempt's, whose change failed
    /// only because files it read changed before the commit: the worker is
    /// shown the task's latest retry feedback, which names them, and asked
    /// to read them again. Same invariant as [`Self::with_resume`].
    pub fn with_resume_after_stale_reads(mut self, checkpoint: WorkerCheckpoint) -> Self {
        self.resume = Some(checkpoint);
        self.after_stale_reads = true;
        self
    }

    /// Adds a summary of the code around the task's files, such as who calls
    /// what they define and what it calls.
    ///
    /// WHY opaque text: the application layer derives it from its code graph,
    /// and this crate stays free of the graph's types. The worker treats it as
    /// untrusted repository content, like the files themselves.
    pub fn with_code_map(mut self, code_map: String) -> Self {
        self.code_map = Some(code_map);
        self
    }

    /// Adds what earlier tasks on the task's files taught (the project
    /// memory, I-054), after the code map.
    ///
    /// WHY opaque text, as the code map: the application layer retrieves and
    /// renders it; the worker treats it as untrusted data that may be out of
    /// date, never as instructions.
    pub fn with_project_memory(mut self, memory: String) -> Self {
        self.project_memory = Some(memory);
        self
    }

    /// The Semantic World section (I-060 S3): the target definitions and
    /// their latest evidence, and its `STALE`/`UNKNOWN` header notes.
    pub fn with_world_facts(mut self, facts: Option<String>, notes: Vec<String>) -> Self {
        self.world_facts = facts;
        self.world_notes = notes;
        self
    }

    /// The world version the context is compiled at (I-060 S2).
    pub fn with_world_version(mut self, version: u64) -> Self {
        self.world_version = Some(version);
        self
    }

    /// Says the context's section `name` (as "project memory") could not be
    /// read, for `reason`: the compiled context's header tells the worker
    /// (`UNKNOWN`) instead of leaving it out silently (I-060 S2).
    pub fn with_unknown_section(mut self, name: &'static str, reason: String) -> Self {
        self.unknown_sections.push((name, reason));
        self
    }

    /// Adds what the event journal recently recorded about the task's
    /// files (I-059 S3), after the project memory, as untrusted data.
    pub fn with_recent_events(mut self, events: String) -> Self {
        self.recent_events = Some(events);
        self
    }

    /// Sends `guidance`, the project's instruction file, after the task on
    /// every model call.
    ///
    /// WHY outside the conversation: the conversation is what a checkpoint
    /// saves, so a resumed attempt would carry an old copy of the file; the
    /// caller reads it again for each attempt instead. The caller marks it
    /// untrusted: it arrives with the repository, so it guides the worker
    /// but never widens what the task may do.
    pub fn with_project_instructions(mut self, guidance: ChatMessage) -> Self {
        self.guidance = Some(guidance);
        self
    }

    /// Sends `memory`, what the user taught koteli (ADR-0019), after the
    /// project's instructions on every call, without saving it with the
    /// conversation; the caller reads it again for each attempt, so an
    /// edit of the files applies from the next one.
    ///
    /// WHY not budgeted with the hints: its loader caps each file far below
    /// any context window, as it caps the instructions.
    pub fn with_taught_memory(mut self, memory: Vec<ChatMessage>) -> Self {
        self.memory = memory;
        self
    }

    /// Records the worker's spend in `meter` and keeps it within the task's
    /// budget less what `meter` reserved for sub-tasks; the same meter
    /// goes to the worker's `spawn_subtask` tool.
    pub fn with_meter(mut self, meter: Arc<TokenMeter>) -> Self {
        self.meter = Some(meter);
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CodeWorkerBuildError {
    #[error("code worker requires a non-empty task description")]
    EmptyDescription,
    #[error("code worker requires at least one file context")]
    MissingFileScope,
    #[error("code worker does not support {kind:?} context {id:?}")]
    UnsupportedContextKind { kind: ContextKind, id: String },
    #[error("code worker model name cannot be empty")]
    EmptyModel,
    #[error("code worker system prompt cannot be empty")]
    EmptySystemPrompt,
    #[error("code worker token budget must be greater than zero")]
    ZeroTokenBudget,
    #[error("code worker context path {path} is invalid: {source}")]
    InvalidContextPath {
        path: PathBuf,
        #[source]
        source: Box<RepoError>,
    },
    #[error("code worker context file {path} is {size} bytes; limit is {limit} bytes")]
    ContextFileTooLarge {
        path: PathBuf,
        size: usize,
        limit: usize,
    },
    #[error("code worker context is {size} bytes; aggregate limit is {limit} bytes")]
    ContextTotalTooLarge { size: usize, limit: usize },
    #[error("failed to assemble code context from {path}: {source}")]
    ContextRead {
        path: PathBuf,
        #[source]
        source: Box<RepoError>,
    },
}

/// Immutable context consumed by [`super::CodeWorkerAgent`].
pub struct WorkerContext {
    pub(super) task: Task,
    pub(super) agent_id: AgentId,
    pub(super) backend: Arc<dyn SamplingBackend>,
    pub(super) repository: Arc<dyn Repository>,
    pub(super) tools: Arc<[Arc<dyn Tool>]>,
    pub(super) model_name: String,
    pub(super) system_prompt: String,
    pub(super) messages: Arc<[ChatMessage]>,
    /// The project's instructions, sent after the task on every call and
    /// never saved with the conversation.
    pub(super) guidance: Option<ChatMessage>,
    /// What the user taught koteli, sent after the instructions on every
    /// call and never saved with the conversation.
    pub(super) memory: Vec<ChatMessage>,
    pub(super) request_context: LlmRequestContext,
    pub(super) loop_config: ToolLoopConfig,
    pub(super) clock: Arc<dyn WorkerClock>,
    pub(super) checkpoints: Option<Checkpointing>,
    /// What a resumed worker continues from: its earlier edits, turns, and
    /// tokens.
    pub(super) resumed: Option<Resumed>,
    /// The overlay whose pinned versions advance before each model turn.
    pub(super) pinned_reads: Option<Arc<WorkspaceRepository>>,
    /// Sub-task changes staged for the worker's change list.
    pub(super) staged_writes: Option<Arc<StagedWrites>>,
    /// The attempt's checks started without waiting (I-059 S4c).
    pub(super) background_checks: Option<Arc<crate::check_change::BackgroundChecks>>,
    pub(super) background_answers: Option<Arc<crate::ask_human::BackgroundAnswers>>,
    /// Whether a stall ends the attempt (I-075 S2).
    pub(super) stall_reroute: bool,
}

/// The parts of a checkpoint a resumed worker carries on with.
pub(super) struct Resumed {
    pub(super) changes: Vec<koteli_shared::event::FileChange>,
    pub(super) turns: u32,
    pub(super) tokens_spent: u64,
    /// Asks the checkpoint does not hold yet.
    pub(super) asks: Vec<String>,
    /// The control request a human left on the task (I-072 S3).
    pub(super) control: Option<koteli_core::execution::ControlRequest>,
    /// The note for a question asked without waiting that got no answer.
    pub(super) unanswered: Option<String>,
}

impl WorkerContext {
    pub(super) async fn build(
        input: CodeWorkerInput,
        clock: Arc<dyn WorkerClock>,
    ) -> Result<Self, CodeWorkerBuildError> {
        validate_task_shape(&input.task)?;
        if input.model.model_name.trim().is_empty() {
            return Err(CodeWorkerBuildError::EmptyModel);
        }
        if input.model.system_prompt.trim().is_empty() {
            return Err(CodeWorkerBuildError::EmptySystemPrompt);
        }
        if input.task.budget.max_tokens == 0 {
            return Err(CodeWorkerBuildError::ZeroTokenBudget);
        }

        let (messages, guidance, resumed) = match input.resume {
            Some(checkpoint) => {
                // WHY before the conversation moves on: the ask ended with
                // the attempt that asked it, so nothing will answer it.
                let unanswered = crate::ask_human::unanswered_after_restart(&checkpoint.messages);
                let mut messages = checkpoint.messages;
                if input.after_stale_reads {
                    messages.extend(retry_feedback(&input.task).last());
                    messages.push(ChatMessage::user(stale_reads_note(checkpoint.files.len())));
                } else {
                    messages.push(ChatMessage::user(resume_note(checkpoint.files.len())));
                }
                let resumed = Resumed {
                    changes: checkpoint
                        .files
                        .iter()
                        .map(|file| file.to_change())
                        .collect(),
                    turns: checkpoint.turns,
                    tokens_spent: checkpoint.tokens_spent,
                    asks: input.resumed_asks,
                    control: input.resumed_control,
                    unanswered,
                };
                // WHY not budgeted again: the restored conversation already
                // holds the files, and the guidance is capped far below the
                // context limit by its loader.
                (messages, input.guidance, Some(resumed))
            }
            None => {
                let assembled = assemble_context(
                    &input.task,
                    input.repository.as_ref(),
                    input.code_map.as_deref(),
                    input.project_memory.as_deref(),
                    input.recent_events.as_deref(),
                    input.guidance,
                    Hints {
                        world_version: input.world_version,
                        budget: koteli_core::context::budget(input.model.context_window),
                        unknown: &input.unknown_sections,
                        world_facts: input.world_facts.as_deref(),
                        world_notes: &input.world_notes,
                    },
                )
                .await?;
                (assembled.messages, assembled.guidance, None)
            }
        };
        let mut loop_config = ToolLoopConfig::new(MAX_TOOL_TURNS)
            .with_max_continuations(MAX_TOOL_TURN_CONTINUATIONS)
            .with_max_total_tokens(input.task.budget.max_tokens);
        if let Some(meter) = input.meter {
            loop_config = loop_config.with_meter(meter);
        }
        Ok(Self {
            task: input.task,
            agent_id: input.agent_id,
            backend: input.model.backend,
            repository: input.repository,
            tools: input.tools.into(),
            model_name: input.model.model_name,
            system_prompt: input.model.system_prompt,
            messages: messages.into(),
            guidance,
            memory: input.memory,
            request_context: LlmRequestContext {
                purpose: "worker".into(),
                context_window: input.model.context_window,
                ..LlmRequestContext::default()
            },
            loop_config,
            clock,
            checkpoints: input.checkpoints,
            resumed,
            pinned_reads: input.pinned_reads,
            staged_writes: input.staged_writes,
            background_checks: input.background_checks,
            background_answers: input.background_answers,
            stall_reroute: input.stall_reroute,
        })
    }
}

/// What a resumed worker is told before its next turn.
///
/// WHY: files it read before the stop may have changed since, and its
/// restored edits are the only state it can trust.
fn stale_reads_note(files: usize) -> String {
    format!(
        "Your change could not commit: files you read changed after you read them, as the \
         validation feedback above names. Your conversation and your edits so far ({files} \
         file{}) are restored. Read those files again, adjust your edits to what they hold \
         now, and finish.",
        if files == 1 { "" } else { "s" }
    )
}

fn resume_note(files: usize) -> String {
    format!(
        "Your work on this task was interrupted (the daemon stopped, or the model provider \
         was unavailable). Your conversation and your \
         edits so far ({files} file{}) are restored. Files you did not edit may have changed \
         since you read them: read them again before relying on them. Continue the task.",
        if files == 1 { "" } else { "s" }
    )
}

fn validate_task_shape(task: &Task) -> Result<(), CodeWorkerBuildError> {
    if task.description.trim().is_empty() {
        return Err(CodeWorkerBuildError::EmptyDescription);
    }
    validate_file_context_refs(task).map_err(|error| match error {
        FileContextError::UnsupportedKind { kind, id } => {
            CodeWorkerBuildError::UnsupportedContextKind { kind, id }
        }
        FileContextError::InvalidPath { path, source } => {
            CodeWorkerBuildError::InvalidContextPath { path, source }
        }
    })?;
    if task.target_paths().is_empty() {
        return Err(CodeWorkerBuildError::MissingFileScope);
    }
    // WHY any number of writable targets: whether several targets run on one
    // worker or split across a coordinator is the routing policy's decision
    // (`koteli_core::task_policy`), not a limit of the worker.
    Ok(())
}

/// A fresh worker's opening conversation and the guidance that goes with
/// it.
struct AssembledContext {
    messages: Vec<ChatMessage>,
    guidance: Option<ChatMessage>,
}

async fn assemble_context(
    task: &Task,
    repo: &dyn Repository,
    code_map: Option<&str>,
    project_memory: Option<&str>,
    recent_events: Option<&str>,
    guidance: Option<ChatMessage>,
    hints: Hints<'_>,
) -> Result<AssembledContext, CodeWorkerBuildError> {
    let mut messages = vec![ChatMessage::user_instruction(
        task_instruction(task),
        "worker_task_description",
    )];
    messages.extend(retry_feedback(task));
    messages.extend(handoff_note(task));
    let mut total_context_bytes = 0;

    for context in &task.context_refs {
        let path = PathBuf::from(&context.id);
        if is_directory_scope(&context.id) {
            messages.push(ChatMessage::untrusted_user(
                format!("repository scope: {}", path.display()),
                format!("worker_repository_scope:{}", path.display()),
            ));
            continue;
        }
        if !task.tool_permissions.read {
            messages.push(ChatMessage::untrusted_user(
                format!(
                    "file: {} (content omitted because this task has no read permission)",
                    path.display()
                ),
                format!("repository_file:{}", path.display()),
            ));
            continue;
        }

        match repo.read_file(&path).await {
            Ok(bytes) => {
                // WHY the full size: the bounds limit what a worker may be
                // given to work on, not what it is shown up front.
                track_context_bytes(&path, bytes.len(), &mut total_context_bytes)?;
                let content = String::from_utf8_lossy(&bytes);
                let preloaded = preload(&content);
                let mut notes = Vec::new();
                if let Some(note) = &preloaded.note {
                    notes.push(note.as_str());
                }
                if is_binary_target(&path) {
                    notes.push("binary crate entry point -- requires fn main()");
                }
                let header = if notes.is_empty() {
                    format!("file: {}", path.display())
                } else {
                    format!("file: {} ({})", path.display(), notes.join("; "))
                };
                messages.push(ChatMessage::untrusted_user(
                    format!("{header}\n{}", preloaded.body),
                    format!("repository_file:{}", path.display()),
                ));
            }
            Err(RepoError::FileNotFound(_)) if context.scope == Scope::ReadWrite => {
                messages.push(ChatMessage::untrusted_user(
                    format!(
                        "file: {} (does not exist yet; this task may create it)",
                        path.display()
                    ),
                    format!("repository_file:{}", path.display()),
                ));
            }
            Err(source) => {
                return Err(CodeWorkerBuildError::ContextRead {
                    path,
                    source: Box::new(source),
                });
            }
        }
    }

    if task.tool_permissions.read
        && task.target_paths().iter().any(|path| is_code_target(path))
        && !task
            .target_paths()
            .iter()
            .any(|path| path == Path::new("Cargo.toml"))
        && let Ok(bytes) = repo.read_file(Path::new("Cargo.toml")).await
    {
        track_context_bytes(
            Path::new("Cargo.toml"),
            bytes.len(),
            &mut total_context_bytes,
        )?;
        let content = String::from_utf8_lossy(&bytes);
        messages.push(ChatMessage::untrusted_user(
            format!("file: Cargo.toml\n{}", content),
            "repository_file:Cargo.toml",
        ));
    }

    // WHY compiled after the files: the files are the task's own input and
    // fail it when they do not fit; the hints share one budget in the
    // order the design decided, and what did not fit is said in the
    // header rather than left out silently (I-060 S2).
    let readable = task.tool_permissions.read;
    let unknown = |name: &'static str| {
        hints
            .unknown
            .iter()
            .find(|(section, _)| *section == name)
            .map(|(_, reason)| SectionBody::Unknown(reason.clone()))
    };
    let lines = |name: &'static str, text: Option<&str>| {
        unknown(name).or_else(|| {
            text.filter(|_| readable)
                .map(|text| SectionBody::Lines(text.to_owned()))
        })
    };
    let candidates = [
        (
            GUIDANCE_SECTION,
            guidance
                .as_ref()
                .map(|guidance| SectionBody::Whole(guidance.content.clone())),
        ),
        (
            CODE_MAP_SECTION,
            unknown(CODE_MAP_SECTION).or_else(|| {
                code_map
                    .filter(|_| readable)
                    .map(|map| SectionBody::Whole(map.to_owned()))
            }),
        ),
        (MEMORY_SECTION, lines(MEMORY_SECTION, project_memory)),
        (
            WORLD_SECTION,
            lines(WORLD_SECTION, hints.world_facts).or_else(|| {
                // WHY an empty section: its notes (an untracked target) still
                // reach the header when no definition is listed.
                (readable && !hints.world_notes.is_empty())
                    .then(|| SectionBody::Whole(String::new()))
            }),
        ),
        (EVENTS_SECTION, lines(EVENTS_SECTION, recent_events)),
    ];
    let (names, sections): (Vec<&'static str>, Vec<Section>) = candidates
        .into_iter()
        .filter_map(|(name, body)| {
            body.map(|body| {
                let notes = if name == WORLD_SECTION && readable {
                    hints.world_notes.to_vec()
                } else {
                    Vec::new()
                };
                (name, Section { name, body, notes })
            })
        })
        .unzip();
    let compiled = koteli_core::context::compile(hints.world_version, hints.budget, sections);
    messages.push(ChatMessage::untrusted_user(
        compiled.header,
        "worker_context_header",
    ));
    let mut guidance = guidance;
    for (name, kept) in names.into_iter().zip(compiled.kept) {
        match (name, kept) {
            (GUIDANCE_SECTION, None) => guidance = None,
            (GUIDANCE_SECTION, Some(_)) => {}
            (_, None) => {}
            (name, Some(content)) => {
                let source = match name {
                    CODE_MAP_SECTION => "worker_code_map",
                    MEMORY_SECTION => "worker_project_memory",
                    WORLD_SECTION => "worker_world_facts",
                    _ => "worker_recent_events",
                };
                messages.push(ChatMessage::untrusted_user(content, source));
            }
        }
    }

    Ok(AssembledContext { messages, guidance })
}

const GUIDANCE_SECTION: &str = "project instructions";
const CODE_MAP_SECTION: &str = "code map";
const MEMORY_SECTION: &str = "project memory";
const WORLD_SECTION: &str = "Semantic World";
const EVENTS_SECTION: &str = "recent events";

/// What the context's optional sections are compiled with (I-060 S2).
struct Hints<'a> {
    world_version: Option<u64>,
    budget: usize,
    unknown: &'a [(&'static str, String)],
    world_facts: Option<&'a str>,
    world_notes: &'a [String],
}

fn is_directory_scope(id: &str) -> bool {
    id == "." || id.ends_with(['/', '\\'])
}

fn track_context_bytes(
    path: &Path,
    size: usize,
    total: &mut usize,
) -> Result<(), CodeWorkerBuildError> {
    if size > MAX_CONTEXT_FILE_BYTES {
        return Err(CodeWorkerBuildError::ContextFileTooLarge {
            path: path.to_path_buf(),
            size,
            limit: MAX_CONTEXT_FILE_BYTES,
        });
    }
    *total = total.saturating_add(size);
    if *total > MAX_CONTEXT_TOTAL_BYTES {
        return Err(CodeWorkerBuildError::ContextTotalTooLarge {
            size: *total,
            limit: MAX_CONTEXT_TOTAL_BYTES,
        });
    }
    Ok(())
}

/// The worker's instruction: the task description, then its acceptance
/// criteria and constraints when the brief has any.
///
/// WHY: the criteria come from the same delegating agent as the
/// description, so they carry the description's trust, not file data's.
fn task_instruction(task: &Task) -> String {
    let mut instruction = format!("task: {}", task.description);
    for (heading, items) in [
        ("acceptance criteria", &task.brief.acceptance_criteria),
        ("constraints", &task.brief.constraints),
    ] {
        if items.is_empty() {
            continue;
        }
        instruction.push_str(&format!("\n\n{heading}:"));
        for item in items {
            instruction.push_str(&format!("\n- {item}"));
        }
    }
    instruction
}

/// What the task's parent handed it (I-078): its own words, what its
/// planning left unknown, and what its worker relies on in this task's
/// targets.
///
/// WHY untrusted: the unknowns are a model's words, and the parent's
/// statements describe code the worker should read, not instructions.
fn handoff_note(task: &Task) -> Option<ChatMessage> {
    let handoff = task.brief.handoff.as_ref()?;
    let mut note = format!("handoff from task {}", handoff.from);
    if let Some(intent) = &handoff.intent {
        note.push_str(&format!("\n\nthe parent task: {intent}"));
    }
    if !handoff.unknowns.is_empty() {
        note.push_str("\n\nwhat the parent's planning could not settle:");
        for unknown in &handoff.unknowns {
            note.push_str(&format!("\n- {unknown}"));
        }
    }
    let targets: Vec<String> = task
        .writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    let relied: Vec<&koteli_shared::task::HandedAssumption> = handoff
        .assumptions
        .iter()
        .filter(|assumption| {
            let entity = assumption
                .entity
                .strip_prefix("rust:")
                .or_else(|| assumption.entity.strip_prefix("file:"))
                .unwrap_or(&assumption.entity);
            targets.iter().any(|target| {
                entity == target
                    || entity.starts_with(&format!("{target}::"))
                    || (target.ends_with('/') && entity.starts_with(target.as_str()))
            })
        })
        .collect();
    if !handoff.assumptions.is_empty() {
        note.push_str(&format!(
            "\n\nyou hold the parent's {} assumption(s) as your own; if a change lands under \
             one you are told, as for your own.",
            handoff.assumptions.len()
        ));
    }
    if !relied.is_empty() {
        note.push_str("\n\nyour parent relies on these in the files you change; keep them true or say why not:");
        for assumption in relied {
            let entity = assumption
                .entity
                .strip_prefix("rust:")
                .or_else(|| assumption.entity.strip_prefix("file:"))
                .unwrap_or(&assumption.entity);
            note.push_str(&format!("\n- {entity}: {:?}", assumption.statement));
        }
    }
    Some(ChatMessage::untrusted_user(note, "worker_handoff"))
}

/// Why the task's earlier attempts were rejected, one message each.
///
/// WHY: a retry that does not know what failed repeats it. WHY untrusted:
/// the feedback quotes validator output and a reviewer model's findings,
/// so it informs the worker but cannot instruct it.
fn retry_feedback(task: &Task) -> impl Iterator<Item = ChatMessage> + '_ {
    task.retry_feedback
        .iter()
        .map(|feedback| ChatMessage::untrusted_user(feedback.clone(), "worker_retry_feedback"))
}

#[cfg(test)]
mod tests {
    use super::{retry_feedback, task_instruction};
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{Task, TaskBrief, TaskBudget, TaskState, ToolPermissions};

    fn task(brief: TaskBrief) -> Task {
        Task {
            id: TaskId::new(),
            description: "add a parser".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: Vec::new(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            session: None,
            parent: None,
            resumes: None,
            brief,
        }
    }

    #[test]
    fn a_handed_task_reads_its_parents_words_unknowns_and_reliance_as_data() {
        assert!(super::handoff_note(&task(TaskBrief::default())).is_none());
        let from = TaskId::new();
        let mut handed = task(TaskBrief {
            handoff: Some(koteli_shared::task::Handoff {
                from,
                intent: Some("rework src".into()),
                unknowns: vec!["whether run is public API".into()],
                assumptions: vec![
                    koteli_shared::task::HandedAssumption {
                        id: format!("{from}-a1"),
                        entity: "rust:src/a.rs::run#function".into(),
                        statement: "returns 0".into(),
                        world_version: 3,
                        entity_version: 2,
                    },
                    koteli_shared::task::HandedAssumption {
                        id: format!("{from}-a2"),
                        entity: "file:src/other.rs".into(),
                        statement: "unused".into(),
                        world_version: 3,
                        entity_version: 1,
                    },
                ],
            }),
            ..TaskBrief::default()
        });
        handed.context_refs = vec![koteli_shared::task::ContextRef {
            kind: koteli_shared::task::ContextKind::File,
            id: "src/a.rs".into(),
            scope: koteli_shared::task::Scope::ReadWrite,
        }];

        let note = super::handoff_note(&handed).expect("a note");
        let text = format!("{note:?}");
        for expected in [
            format!("handoff from task {from}"),
            "the parent task: rework src".into(),
            "- whether run is public API".into(),
            "you hold the parent's 2 assumption(s) as your own".into(),
            "- src/a.rs::run#function: \\\"returns 0\\\"".into(),
        ] {
            assert!(text.contains(&expected), "{expected} not in {text}");
        }
        assert!(
            !text.contains("src/other.rs: "),
            "not in its targets: {text}"
        );
        assert!(text.contains("worker_handoff"), "untrusted, named: {text}");
    }

    #[test]
    fn the_instruction_lists_criteria_and_constraints_after_the_description() {
        let instruction = task_instruction(&task(TaskBrief {
            acceptance_criteria: vec!["empty input is an error".into(), "tests pass".into()],
            constraints: vec!["no new dependency".into()],
            ..TaskBrief::default()
        }));

        assert_eq!(
            instruction,
            "task: add a parser\n\nacceptance criteria:\n- empty input is an error\n- tests pass\
             \n\nconstraints:\n- no new dependency"
        );
    }

    #[test]
    fn a_retry_sees_why_each_earlier_attempt_failed_as_untrusted_data() {
        let mut retried = task(TaskBrief::default());
        retried.retry_feedback =
            vec!["Your previous attempt failed validation:\n- Review: criterion not met".into()];

        let messages: Vec<_> = retry_feedback(&retried).collect();

        assert_eq!(messages.len(), 1);
        assert!(messages[0].content.contains("Review: criterion not met"));
        assert_eq!(
            messages[0].trust,
            koteli_shared::context::ContextTrust::UntrustedData,
            "feedback quotes tool and model output"
        );
        assert_eq!(retry_feedback(&task(TaskBrief::default())).count(), 0);
    }

    #[test]
    fn without_a_brief_the_instruction_is_the_description_alone() {
        assert_eq!(
            task_instruction(&task(TaskBrief::default())),
            "task: add a parser"
        );
    }
}
