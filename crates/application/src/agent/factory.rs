//! Composition root for code-worker and coordinator behavior.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use koteli_agents::coordinator::{CoordinatorAgent, CoordinatorBuildError};
use koteli_agents::{
    AskHuman, CodeBehaviorFactory, CodeModelContext, CodeWorkerBuildError, CodeWorkerInput,
    DisputeReview, SpawnSubtask, StagedWrites, build_code_system_prompt,
};
use koteli_core::agent::{
    AgentBehavior, AgentProfile, BehaviorCreationError, BehaviorFactory, BudgetRefusal,
};
use koteli_core::authority::Authority;
use koteli_core::dispute::DisputeLedger;
use koteli_core::event::EventBus;
use koteli_core::execution::StoredRoute;
use koteli_core::execution_plan::{self, ExecutionPlan};
use koteli_core::human_question::HumanAsker;
use koteli_core::message::Mailbox;
use koteli_core::model::SamplingBackend;
use koteli_core::reference_coupling::{self, RustCrate};
use koteli_core::repository::Repository;
use koteli_core::runtime::RuntimeHandle;
use koteli_core::staging::StagingRegistry;
use koteli_core::task_complexity::{self, Complexity, ComplexityInputs, ModelTier};
use koteli_core::task_policy::{CallEdge, Coupling, ExecutionShape, GatewayAnswer};
use koteli_core::tool_loop::TokenMeter;
use koteli_core::usage::{AttemptUsage, Cost, ModelCall, ModelPrice, PriceTable};
use koteli_core::validation::ChangeCheck;
use koteli_protocol::ProviderStatus;
use koteli_shared::event::ReadDependency;
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::reasoning::ReasoningEffort;
use koteli_shared::task::{RiskLevel, Task, ToolPermissions};
use tracing::{info, warn};

use super::backend_registry::{BackendRegistry, BackendResolutionError};
use super::non_rust_structure::{self, NON_RUST_EXTENSIONS, NonRustStructure};
use super::plan_log::{PLAN_LOG_CAPACITY, PlanLog, PlanRecord};
use super::policy_gateway::{self, GATEWAY_WAIT, MAX_TARGETS};
use super::profile_resolver::{AgentProfileResolver, ProfileResolutionError};
use super::repository_scope::{PreparedCodeRepository, prepare_code_repository};
use super::resumes::Resumes;
use super::reviewer::ReviewSpend;
use super::spend::TaskSpend;
use crate::code_graph::CodeGraphService;

/// The profile whose provider and model run delegated tasks of `level`,
/// when `agents.toml` declares it.
pub(crate) const fn risk_profile(level: RiskLevel) -> &'static str {
    match level {
        RiskLevel::Low => "low-risk",
        RiskLevel::Elevated => "elevated-risk",
        RiskLevel::High => "high-risk",
    }
}

/// Model selection used by the daemon's conversational chat boundary.
pub struct ResolvedChatBackend {
    pub backend: Arc<dyn SamplingBackend>,
    pub model: String,
    pub prompt: Option<String>,
    pub context_window: Option<u64>,
    /// Tools the profile grants, or `None` when no profile was named and
    /// the caller decides its own default.
    pub permissions: Option<ToolPermissions>,
    /// Whether the answering provider runs locally (I-083 F31).
    pub local: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatBackendResolutionError {
    #[error(transparent)]
    Profile(#[from] ProfileResolutionError),
    #[error(transparent)]
    Backend(#[from] BackendResolutionError),
    #[error(
        "agent profile {profile:?} does not declare reasoning level {level}; add it to the profile's `reasoning` in agents.toml"
    )]
    UndeclaredReasoning {
        profile: String,
        level: ReasoningEffort,
    },
    #[error("model {model:?} cannot be used: {message}")]
    Model { model: String, message: String },
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeInstallError {
    #[error("application behavior factory runtime is already installed")]
    AlreadyInstalled,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplicationBehaviorCreationError {
    #[error("coordinator behavior requires an installed runtime")]
    RuntimeNotInstalled,
    #[error(transparent)]
    ChatBackend(#[from] ChatBackendResolutionError),
    #[error(transparent)]
    Coordinator(#[from] CoordinatorBuildError),
    #[error(transparent)]
    CodeWorker(#[from] CodeWorkerBuildError),
    #[error("the policy gateway spent the task's token budget ({gateway} of {budget} tokens)")]
    SpentBudget { gateway: u64, budget: u64 },
    #[error("the interrupted attempt's checkpoint could not be restored: {0}")]
    Resume(String),
    #[error(
        "the spend budget has {} left, less than another attempt on {model} would cost \
         (about {}, from the last attempt's spend), so it was not started",
        usd(*left_micro_usd),
        usd(*estimate_micro_usd)
    )]
    CannotAffordRetry {
        left_micro_usd: u64,
        estimate_micro_usd: u64,
        model: String,
    },
    #[error(
        "{}, with this attempt's planning, spent {} budget: {} of {} at the daemon's prices{}",
        spenders(*holder),
        budget_owner(*holder),
        usd(*spent_micro_usd),
        usd(*budget_micro_usd),
        unpriced_note(*unpriced_tokens)
    )]
    SpentMoney {
        /// The task above this one whose profile set the budget; `None`
        /// for this task's own profile.
        holder: Option<TaskId>,
        spent_micro_usd: u64,
        budget_micro_usd: u64,
        unpriced_tokens: u64,
    },
}

fn spenders(holder: Option<TaskId>) -> String {
    match holder {
        None => "this task's attempts and the tasks under it".to_owned(),
        Some(task) => format!("task {task}, which this task is under, and the tasks under it"),
    }
}

fn budget_owner(holder: Option<TaskId>) -> &'static str {
    if holder.is_some() {
        "that task's profile's"
    } else {
        "its profile's"
    }
}

/// `error` as the runtime takes it: a spent spend budget as a
/// [`BudgetRefusal`], so the attempt is recorded as failed for its budget.
fn creation_error(error: ApplicationBehaviorCreationError) -> BehaviorCreationError {
    match error {
        ApplicationBehaviorCreationError::SpentMoney { .. }
        | ApplicationBehaviorCreationError::CannotAffordRetry { .. } => {
            Box::new(BudgetRefusal(Box::new(error)))
        }
        error => Box::new(error),
    }
}

/// `micro` millionths of a dollar, as `$0.0123`.
fn usd(micro: u64) -> String {
    format!("${:.4}", micro as f64 / 1_000_000.0)
}

fn unpriced_note(tokens: u64) -> String {
    if tokens == 0 {
        String::new()
    } else {
        format!(", with {tokens} tokens no price covers")
    }
}

/// The largest target the reference scan reads; a bigger one is skipped.
const REFERENCE_SCAN_MAX_BYTES: usize = 256 * 1024;
/// The budget of a chat turn's compiled context (I-062 S1: fixed, since
/// the conversation already fills the window).
const CHAT_CONTEXT_BYTES: usize = koteli_core::context::MIN_BUDGET_BYTES;

/// The most files the non-Rust dependents scan reads (I-053 S5).
const NON_RUST_SCAN_MAX_FILES: usize = 2_000;

/// How a task's targets depend on one another, as its execution plan reads
/// them.
///
/// WHY a trait: the delegation guard (I-087 S3) reads the plan's coupling
/// before any task exists, and a test of the guard scripts it.
#[async_trait]
pub(crate) trait TargetCoupling: Send + Sync {
    /// The coupling of `targets`: distinct, `/`-separated, and relative to
    /// the task repository root. Never fails: what cannot be analyzed is
    /// left out, and the coupling is then not complete.
    async fn coupling(&self, targets: &[String]) -> Coupling;
}

#[async_trait]
impl TargetCoupling for ApplicationBehaviorFactory {
    async fn coupling(&self, targets: &[String]) -> Coupling {
        self.coupling_and_references(targets).await.0
    }
}

/// Application-owned composition of profiles, providers, repositories, and
/// agent-owned behavior factories.
pub struct ApplicationBehaviorFactory {
    profiles: AgentProfileResolver,
    backends: BackendRegistry,
    repository: Arc<dyn Repository>,
    code_behaviors: CodeBehaviorFactory,
    runtime: OnceLock<RuntimeHandle>,
    /// The code graph of `repository`'s files, when they are on disk.
    code_graph: Option<CodeGraphService>,
    /// This node and where each worker's signed grant is kept (I-058 S2).
    node: Option<(
        koteli_infrastructure::node_identity::NodeIdentity,
        crate::grants::GrantRegistry,
    )>,
    /// The project memory workers are told from (I-054 S3).
    memory: Option<Arc<dyn koteli_core::memory::MemoryStore>>,
    /// Compiles a worker's edits on demand, when the project has a warm
    /// build slot.
    change_check: Option<Arc<dyn ChangeCheck>>,
    /// Interrupted workers' checkpoints: where workers save theirs, and the
    /// ones retries resume.
    resumes: Resumes,
    /// Each task's latest compiled plan.
    plans: PlanLog,
    /// What each task's independent reviews spent, charged to its next
    /// attempt.
    reviews: ReviewSpend,
    /// The implementers' disputes of review findings, read by the review.
    disputes: Arc<DisputeLedger>,
    /// What each task's worker attempts used, read by the parent that gave
    /// the task its share.
    spend: TaskSpend,
    /// The prices a profile's `budget-usd` is measured at.
    prices: Arc<PriceTable>,
    /// Where workers' repositories record refused operations for the audit
    /// trail; none records nothing.
    events: Option<Arc<EventBus>>,
    /// The world's version, which compiled worker context states (I-060 S2).
    world_clock: Option<Arc<dyn koteli_core::world::WorldClock>>,
    /// The world whose entities and evidence workers are told (I-060 S3).
    world: Option<crate::world::WorldService>,
    /// Where an implementer's sub-tasks stage their change for it instead
    /// of committing (I-012); the workflow driver must stage through the
    /// same registry. None: sub-tasks commit on their own.
    staging: Option<Arc<StagingRegistry>>,
    /// The directory whose `AGENTS.md` code workers receive; none sends
    /// them no project instructions.
    instructions_root: Option<PathBuf>,
    /// What the user taught koteli (ADR-0019), given to every code worker
    /// after the instructions; none gives them nothing.
    taught_memory: Option<crate::taught_memory::TaughtMemory>,
    /// Asks the human whose chat delegated a task; none offers workers no
    /// `ask_human` (I-041).
    asker: Option<Arc<dyn HumanAsker>>,
    /// Questions each task asked, across its attempts.
    questions_asked: Arc<Mutex<HashMap<TaskId, Arc<AtomicU32>>>>,
    /// The larger-window profile each task's continued attempt runs on,
    /// after an attempt filled its context window (I-053 S2).
    context_routes: Arc<std::sync::Mutex<HashMap<TaskId, StoredRoute>>>,
    /// The rejected attempts, by count, after which each task's retry moved
    /// one more link up its escalation chain for what it spent (I-053 S4).
    spend_escalations: Arc<std::sync::Mutex<HashMap<TaskId, BTreeSet<usize>>>>,
    /// The providers a task's own `model` is called through, the ones a
    /// chat turn naming `provider/model` uses; none runs every task on its
    /// profile's model.
    models: Option<Arc<crate::daemon::ModelCatalogService>>,
}

impl ApplicationBehaviorFactory {
    /// Construct a factory with one default backend and no named profiles.
    pub fn new(
        default_backend: Arc<dyn SamplingBackend>,
        repository: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
    ) -> Self {
        Self::with_profiles_and_context(
            default_backend,
            repository,
            default_model,
            default_provider,
            default_api_key,
            None,
            HashMap::new(),
        )
    }

    /// Construct a factory with named profiles.
    pub fn with_profiles(
        default_backend: Arc<dyn SamplingBackend>,
        repository: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
        profiles: HashMap<String, AgentProfile>,
    ) -> Self {
        Self::with_profiles_and_context(
            default_backend,
            repository,
            default_model,
            default_provider,
            default_api_key,
            None,
            profiles,
        )
    }

    /// Construct a factory with profiles and a default model context window.
    pub fn with_profiles_and_context(
        default_backend: Arc<dyn SamplingBackend>,
        repository: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
        default_context_window: Option<u64>,
        profiles: HashMap<String, AgentProfile>,
    ) -> Self {
        let backends = BackendRegistry::new(
            default_backend,
            default_model,
            default_provider,
            default_api_key,
            &profiles,
        );
        let reviews = ReviewSpend::default();
        Self {
            profiles: AgentProfileResolver::new(profiles, default_context_window),
            backends,
            repository,
            code_behaviors: CodeBehaviorFactory::default(),
            runtime: OnceLock::new(),
            code_graph: None,
            node: None,
            memory: None,
            change_check: None,
            resumes: Resumes::default(),
            plans: PlanLog::default(),
            spend: TaskSpend::new(reviews.clone()),
            reviews,
            prices: Arc::default(),
            events: None,
            world_clock: None,
            world: None,
            disputes: Arc::new(DisputeLedger::new(PLAN_LOG_CAPACITY)),
            staging: None,
            context_routes: Arc::default(),
            spend_escalations: Arc::default(),
            instructions_root: None,
            taught_memory: None,
            asker: None,
            questions_asked: Arc::default(),
            models: None,
        }
    }

    /// The plans this factory compiled, for the delegation that reports
    /// them.
    pub fn plans(&self) -> PlanLog {
        self.plans.clone()
    }

    /// The tokens independent reviews spent, for the reviewer that records
    /// them and the delegation that reports them.
    pub fn reviews(&self) -> ReviewSpend {
        self.reviews.clone()
    }

    /// The ledger implementers file disputes in, for the reviewer that
    /// weighs them.
    pub fn disputes(&self) -> Arc<DisputeLedger> {
        self.disputes.clone()
    }

    /// Give each code worker a code map of its files from `code_graph`,
    /// which must index the files `repository` serves.
    ///
    /// WHY opt-in: a worker over an in-memory repository edits files the
    /// graph has never seen, and a map of other files would mislead it.
    pub fn with_code_graph(mut self, code_graph: CodeGraphService) -> Self {
        self.code_graph = Some(code_graph);
        self
    }

    /// Sign each code worker's grants as `node` and keep them in `grants`
    /// (I-058 S2).
    pub fn with_node(
        mut self,
        node: koteli_infrastructure::node_identity::NodeIdentity,
        grants: crate::grants::GrantRegistry,
    ) -> Self {
        self.node = Some((node, grants));
        self
    }

    /// Tell each code worker what earlier tasks on its files taught, from
    /// `memory` (I-054 S3).
    pub fn with_memory(mut self, memory: Arc<dyn koteli_core::memory::MemoryStore>) -> Self {
        self.memory = Some(memory);
        self
    }

    /// Give each code worker the `AGENTS.md` at `root`, the directory the
    /// factory's repository serves, as untrusted guidance.
    ///
    /// WHY opt-in, like the code graph: a worker over an in-memory
    /// repository edits files no directory holds, and another project's
    /// conventions would mislead it.
    pub fn with_project_instructions(mut self, root: PathBuf) -> Self {
        self.instructions_root = Some(root);
        self
    }

    /// Give each code worker what the user taught koteli for `project_root`
    /// and for every project, kept under `koteli_home` (ADR-0019).
    ///
    /// WHY opt-in, like the instructions: a runtime with no home keeps no
    /// memory between runs, so there is none to give.
    pub fn with_taught_memory(
        mut self,
        koteli_home: &std::path::Path,
        project_root: &std::path::Path,
    ) -> Self {
        self.taught_memory = Some(crate::taught_memory::TaughtMemory::new(
            koteli_home,
            project_root,
        ));
        self
    }

    /// Give each worker that writes a `check_change` tool backed by
    /// `checker`, which must build the files `repository` serves.
    ///
    /// WHY no shell grant is needed: validation runs the same check on the
    /// finished change of every task that writes; the tool only runs it
    /// earlier, on the edits so far.
    pub fn with_change_check(mut self, checker: Arc<dyn ChangeCheck>) -> Self {
        self.change_check = Some(checker);
        self
    }

    /// Measure each profile's `budget-usd` at `prices`.
    pub fn with_prices(mut self, prices: Arc<PriceTable>) -> Self {
        self.prices = prices;
        self
    }

    /// Record each worker's refused repository operations on `events`.
    /// The world whose version compiled worker context states (I-060 S2).
    pub fn with_world_clock(mut self, clock: Arc<dyn koteli_core::world::WorldClock>) -> Self {
        self.world_clock = Some(clock);
        self
    }

    /// The world's version now, when a world is kept.
    pub(crate) fn world_version(&self) -> Option<u64> {
        self.world_clock.as_ref().map(|clock| clock.version())
    }

    /// The world workers' compiled context states the version of and
    /// lists the target definitions' evidence from (I-060 S2, S3).
    /// Run a task that names a `model` on it, through the providers
    /// `catalog` reads (I-082 F21).
    pub fn with_models(mut self, catalog: Arc<crate::daemon::ModelCatalogService>) -> Self {
        self.models = Some(catalog);
        self
    }

    pub fn with_world(mut self, world: crate::world::WorldService) -> Self {
        self.world_clock = Some(Arc::new(world.clone()));
        self.world = Some(world);
        self
    }

    pub fn with_events(mut self, events: Arc<EventBus>) -> Self {
        self.events = Some(events);
        self
    }

    /// Have implementers' sub-tasks stage their accepted change through
    /// `registry`, the one the workflow driver stages through, so it lands
    /// with the implementer's commit (I-012).
    /// Offer workers `ask_human` through `asker` when it can reach their
    /// task's delegating human.
    pub fn with_asker(mut self, asker: Arc<dyn HumanAsker>) -> Self {
        self.asker = Some(asker);
        self
    }

    pub fn with_staging(mut self, registry: Arc<StagingRegistry>) -> Self {
        self.staging = Some(registry);
        self
    }

    /// Save each worker's checkpoint after every completed turn in
    /// `resumes`' store, and resume the workers of retries it prepared.
    pub fn with_resumes(mut self, resumes: Resumes) -> Self {
        self.resumes = resumes;
        self
    }

    /// The checkpoints retries resume, for the task service that prepares
    /// them.
    pub fn resumes(&self) -> Resumes {
        self.resumes.clone()
    }

    /// Install the runtime used to submit coordinator child tasks.
    ///
    /// Installation is intentionally one-shot: replacing a live runtime would
    /// split parent and child tasks across different runtime state.
    pub fn install_runtime(&self, runtime: RuntimeHandle) -> Result<(), RuntimeInstallError> {
        self.runtime
            .set(runtime)
            .map_err(|_| RuntimeInstallError::AlreadyInstalled)
    }

    /// Return the immutable configured profile map.
    pub fn profiles(&self) -> &HashMap<String, AgentProfile> {
        self.profiles.profiles()
    }

    /// Capture readiness snapshots for all named profiles.
    pub async fn profile_statuses(&self) -> HashMap<String, ProviderStatus> {
        self.backends.profile_statuses().await
    }

    /// Resolve a conversational profile without constructing agent behavior.
    pub async fn resolve_chat_backend(
        &self,
        profile_name: Option<&str>,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        self.resolve_chat_backend_for(profile_name, None, None)
            .await
    }

    /// [`resolve_chat_backend`](Self::resolve_chat_backend) with the model of
    /// `model_profile` when one is named: its backend, model, and context
    /// window answer, while prompt and tool permissions stay
    /// `profile_name`'s. `reasoning` must be `off` or a level the answering
    /// profile declares.
    ///
    /// WHY permissions from the role: picking a model is a choice of who
    /// answers, never of what the turn may do (I-043, approved boundary).
    pub async fn resolve_chat_backend_for(
        &self,
        profile_name: Option<&str>,
        model_profile: Option<&str>,
        reasoning: Option<ReasoningEffort>,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        let role = self.profiles.resolve(profile_name)?;
        let answering = match model_profile {
            Some(name) => self.profiles.resolve(Some(name))?,
            None => role.clone(),
        };
        if let Some(level) = reasoning
            && level != ReasoningEffort::Off
            && !answering
                .profile
                .is_some_and(|profile| profile.reasoning.contains(&level))
        {
            return Err(ChatBackendResolutionError::UndeclaredReasoning {
                profile: answering.name.unwrap_or("default").to_string(),
                level,
            });
        }
        let backend = self
            .backends
            .resolve(answering.name, answering.profile)
            .await?;
        let provider = answering
            .profile
            .map_or(self.backends.default_provider(), |profile| {
                profile.provider.as_str()
            });
        Ok(ResolvedChatBackend {
            backend: backend.backend,
            model: backend.model,
            prompt: role.prompt.map(str::to_owned),
            context_window: answering.context_window,
            permissions: role.profile.map(|profile| profile.tool_permissions),
            local: koteli_infrastructure::model::provider::provider_runs_locally(provider),
        })
    }

    /// [`resolve_chat_backend_for`](Self::resolve_chat_backend_for) answered
    /// by `model` of the provider `endpoint` names (I-082 S9): prompt and
    /// tool permissions stay `profile_name`'s.
    ///
    /// WHY built per turn and not cached: a login or key that changed since
    /// the last turn takes effect at once, and building a backend makes no
    /// call.
    pub async fn resolve_chat_backend_on_model(
        &self,
        profile_name: Option<&str>,
        endpoint: &koteli_infrastructure::model::provider::ModelListRequest,
        model: &str,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        let role = self.profiles.resolve(profile_name)?;
        let model_id = format!("{}/{model}", endpoint.provider);
        let (backend, model) = koteli_infrastructure::model::provider::create_backend_with_retries(
            &endpoint.provider,
            endpoint.api_key.clone(),
            Some(model),
            endpoint.base_url.as_deref(),
            None,
            koteli_infrastructure::model::RetryPolicy::default(),
        )
        .map_err(|error| ChatBackendResolutionError::Model {
            model: model_id,
            message: error.to_string(),
        })?;
        Ok(ResolvedChatBackend {
            backend: Arc::from(backend),
            model,
            prompt: role.prompt.map(str::to_owned),
            // The daemon's, never the role's: that one sizes another model.
            context_window: self.profiles.resolve(None)?.context_window,
            permissions: role.profile.map(|profile| profile.tool_permissions),
            local: koteli_infrastructure::model::provider::provider_runs_locally(
                &endpoint.provider,
            ),
        })
    }

    /// The profile whose model a task's own calls run on when it is not the
    /// task's own: start at the profile named for its risk
    /// ([`risk_profile`]) when one is declared, else at the profile named
    /// for the tier its latest plan's complexity selects (`fast`,
    /// `balanced`, `powerful`) when one is declared, else at the task's
    /// profile, then follow `escalate` one link per rejected attempt (one
    /// `retry_feedback` entry each), stopping at the end of the chain or
    /// where it would loop.
    ///
    /// WHY risk first: a high-risk task keeps the model its risk routes it
    /// to however simple its structure looks (I-002, approved boundary).
    pub(crate) fn model_profile<'a>(&'a self, task: &'a Task) -> Option<&'a str> {
        let last = *self.route(task)?.chain.last()?;
        (Some(last) != task.agent_profile.as_deref()).then_some(last)
    }

    /// The profiles [`model_profile`](Self::model_profile) walks for
    /// `task`, and whether it started at a risk profile; `None` when the
    /// task has no profile and none is declared for its risk or tier.
    fn route<'a>(&'a self, task: &'a Task) -> Option<Route<'a>> {
        let profiles = self.profiles();
        let risk = risk_profile(task.brief.risk.level);
        let tier = self.tier(task).map(ModelTier::as_str);
        // WHY first: a Tester's job is its own, whatever the risk that asked
        // for it (I-052 S2).
        let (start, by_risk) = if is_tester_step(task) && profiles.contains_key(TESTER_PROFILE) {
            (TESTER_PROFILE, false)
        } else if let Some((name, _)) = profiles.get_key_value(risk) {
            (name.as_str(), true)
        } else if let Some((name, _)) = tier.and_then(|tier| profiles.get_key_value(tier)) {
            (name.as_str(), false)
        } else {
            (task.agent_profile.as_deref()?, false)
        };
        let mut chain = vec![start];
        for _ in 0..task.retry_feedback.len() + self.spend_escalations_of(task.id) {
            let current = chain[chain.len() - 1];
            let Some(next) = profiles
                .get(current)
                .and_then(|profile| profile.escalate.as_deref())
            else {
                break;
            };
            if chain.contains(&next) {
                warn!(
                    task = %task.id,
                    profile = current,
                    escalate = next,
                    "escalation stops: the chain loops"
                );
                break;
            }
            chain.push(next);
        }
        Some(Route { chain, by_risk })
    }

    /// The tier the complexity of `task`'s latest plan selects, once the
    /// factory compiled one.
    fn tier(&self, task: &Task) -> Option<ModelTier> {
        self.plans
            .get(task.id)
            .and_then(|plan| plan.complexity)
            .map(|complexity| complexity.tier)
    }

    /// The model a task's own calls run on: its [`model_profile`]'s
    /// provider and model when it has one, else its profile's. The prompt
    /// and tools stay the task profile's; the context window follows the
    /// model.
    ///
    /// WHY no fallback to the task profile's model when that profile cannot
    /// be built: a high-risk change, or a retry meant for a stronger model,
    /// quietly made on the model it was routed away from is the outcome the
    /// routing exists to prevent.
    ///
    /// [`model_profile`]: Self::model_profile
    pub(crate) async fn resolve_task_backend(
        &self,
        task: &Task,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        self.resolve_attempt_backend(task, None).await
    }

    /// `task`'s own `model` (`provider/model`), prompt and tools staying its
    /// profile's.
    ///
    /// WHY an error and never the profile's model: a task delegated from a
    /// turn on a chosen model that quietly ran on the daemon's startup
    /// model (`mock`) failed for a reason the user could not see (F21).
    async fn resolve_on_task_model(
        &self,
        task: &Task,
        model: &str,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        let failed = |message: String| ChatBackendResolutionError::Model {
            model: model.to_owned(),
            message,
        };
        let (provider, model_id) = koteli_protocol::split_model_id(model)
            .ok_or_else(|| failed("it is not provider/model".to_owned()))?;
        let catalog = self
            .models
            .as_ref()
            .ok_or_else(|| failed("this daemon runs tasks on their profiles only".to_owned()))?;
        let endpoint = catalog.endpoint(provider).map_err(failed)?;
        let resolved = self
            .resolve_chat_backend_on_model(task.agent_profile.as_deref(), &endpoint, model_id)
            .await?;
        info!(task = %task.id, model, "task runs on the model its turn chose");
        Ok(resolved)
    }

    /// The model an attempt of `task` runs on: the cheaper profile `cost`
    /// names when its spend budget routed it down, else
    /// [`resolve_task_backend`](Self::resolve_task_backend)'s.
    ///
    /// WHY no fallback here either: a cheaper profile that cannot be built
    /// fails the attempt, as a tier profile does.
    async fn resolve_attempt_backend(
        &self,
        task: &Task,
        cost: Option<&StoredRoute>,
    ) -> Result<ResolvedChatBackend, ChatBackendResolutionError> {
        let routed = cost
            .map(|route| route.profile.as_str())
            .or_else(|| self.model_profile(task));
        let mut resolved = match (routed, task.model.as_deref()) {
            // WHY only when no declared profile routes it: risk, tier,
            // escalation, and cost profiles are the user's standing choice
            // for such work and win over the turn's model.
            (None, Some(model)) => return self.resolve_on_task_model(task, model).await,
            // WHY: the turn answered on this profile's model, so its work
            // runs there too, with the task's own role (I-083 R1).
            (None, None) if task.model_profile.is_some() => {
                return self
                    .resolve_chat_backend_for(
                        task.agent_profile.as_deref(),
                        task.model_profile.as_deref(),
                        None,
                    )
                    .await;
            }
            _ => {
                self.resolve_chat_backend(task.agent_profile.as_deref())
                    .await?
            }
        };
        let Some(routed) = routed else {
            return Ok(resolved);
        };
        let profile = self.profiles.resolve(Some(routed))?;
        let backend = self.backends.resolve(profile.name, profile.profile).await?;
        info!(
            task = %task.id,
            risk = task.brief.risk.level.as_str(),
            tier = self.tier(task).map_or("none", ModelTier::as_str),
            rejected_attempts = task.retry_feedback.len(),
            profile = routed,
            routed_down_from = cost.map_or("none", |route| route.from.as_str()),
            model = %backend.model,
            "task model routed"
        );
        resolved.backend = backend.backend;
        resolved.model = backend.model;
        resolved.context_window = profile.context_window;
        Ok(resolved)
    }

    /// Refuse an attempt of `task` once a `budget-usd` that covers it is
    /// spent, and otherwise cap `charged`'s tokens at what the least of the
    /// rests buys at the attempt model's dearest token price. When that cap
    /// is below the attempt's limit and `may_route`, the attempt may run on
    /// a cheaper declared profile instead ([`cheaper_profile`]), returned
    /// as its route, and is capped at that model's price.
    ///
    /// A budget covers its task and every task under it: the task's own
    /// profile's and each budget of a task above it count, and each is
    /// charged what was spent under its task (attempts still running
    /// included) and this attempt's gateway question.
    ///
    /// WHY a token cap: the tool loop already stops at a token limit, and at
    /// the dearest price the tokens under the cap cannot cost more than the
    /// dollars left. The loop checks after each answer, so the call that
    /// passes the cap is still paid for: a task may end over its budget by
    /// that one call, and a tree by one call per agent running at once. A
    /// model the prices leave out gets no cap; its spend is unpriced and the
    /// check between attempts counts only what is priced.
    ///
    /// WHY routing and the cap in one place: the cap must be computed for
    /// the model the attempt really runs on.
    ///
    /// [`cheaper_profile`]: Self::cheaper_profile
    async fn charge_spend_budget(
        &self,
        task: &Task,
        gateway: &GatewayOutcome,
        charged: &mut Task,
        may_route: bool,
    ) -> Result<Option<StoredRoute>, ApplicationBehaviorCreationError> {
        let budget_of = |name: &str| {
            self.profiles()
                .get(name)
                .and_then(|profile| profile.budget_usd)
        };
        // WHY only then: a task with no budget of its own and none above it
        // has nothing to charge, and a snapshot copies every task.
        let may_be_budgeted =
            task.parent.is_some() || task.agent_profile.as_deref().and_then(budget_of).is_some();
        let snapshot = match self.runtime.get() {
            Some(runtime) if may_be_budgeted => match runtime.snapshot().await {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    warn!(task = %task.id, %error, "earlier spend is unknown: the runtime gave no snapshot");
                    None
                }
            },
            _ => None,
        };
        let holders = budget_holders(
            task,
            |id| snapshot.as_ref().and_then(|snapshot| snapshot.task(id)),
            budget_of,
        );
        if holders.is_empty() {
            return Ok(None);
        }
        let planning = self.prices.cost(&AttemptUsage {
            gateway_tokens: gateway.tokens(),
            gateway_call: gateway.call(),
            ..AttemptUsage::default()
        });
        self.escalate_for_spend(task, snapshot.as_ref(), &holders, planning)
            .await?;
        let model = self
            .resolve_task_backend(task)
            .await
            .ok()
            .map(|resolved| resolved.model);
        let price = model
            .as_deref()
            .and_then(|model| self.prices.models.get(model));
        let spent_under = |holder: &BudgetHolder| {
            snapshot
                .iter()
                .flat_map(|snapshot| snapshot.spent_under(holder.task_id))
                .fold(planning, |cost, usage| cost.plus(self.prices.cost(&usage)))
        };
        let limit = charged.budget.max_tokens;
        match tightest_cap(&holders, spent_under, price)? {
            Some((cap, holder, spent)) if cap < limit => {
                let cheaper = match (may_route, price) {
                    (true, Some(price)) => {
                        self.cheaper_profile(task, price, cap, limit, |price| {
                            // WHY ignored: a holder with too little for one
                            // cheaper token has already refused the routed
                            // model above.
                            tightest_cap(&holders, spent_under, Some(price))
                                .ok()
                                .flatten()
                                .map(|(cap, ..)| cap)
                        })
                        .await
                    }
                    _ => None,
                };
                let left = usd(holder.budget_micro_usd.saturating_sub(spent.micro_usd));
                let Some(cheaper) = cheaper else {
                    info!(
                        task = %task.id,
                        budget_of = %holder.task_id,
                        spent = %usd(spent.micro_usd),
                        budget = %usd(holder.budget_micro_usd),
                        tokens = cap,
                        "capping the attempt at what its spend budget has left"
                    );
                    charged.budget.max_tokens = cap;
                    return Ok(None);
                };
                let from = self
                    .model_profile(task)
                    .or(task.agent_profile.as_deref())
                    .unwrap_or("default")
                    .to_owned();
                let routed_model = model.as_deref().unwrap_or("unknown");
                let cheaper_tokens = cheaper
                    .cap
                    .map_or_else(|| "no cap".to_owned(), |cap| format!("{cap} tokens"));
                let route = StoredRoute {
                    profile: cheaper.profile,
                    from,
                    reason: format!(
                        "{left} left of {}: {cap} tokens on {routed_model}, {cheaper_tokens} on {}",
                        usd(holder.budget_micro_usd),
                        cheaper.model
                    ),
                };
                info!(
                    task = %task.id,
                    budget_of = %holder.task_id,
                    profile = %route.profile,
                    routed_down_from = %route.from,
                    reason = %route.reason,
                    "routing the attempt down to a cheaper model its spend budget affords"
                );
                if let Some(cheaper_cap) = cheaper.cap.filter(|cheaper_cap| *cheaper_cap < limit) {
                    charged.budget.max_tokens = cheaper_cap;
                }
                Ok(Some(route))
            }
            Some(_) => Ok(None),
            None => {
                warn!(
                    task = %task.id,
                    model = model.as_deref().unwrap_or("unknown"),
                    "the spend budget cannot cap this attempt: the daemon has no price for its model"
                );
                Ok(None)
            }
        }
    }

    /// The cheaper profile an attempt of `task` runs on when its spend
    /// budget caps the routed model, at `price`, at `cap` tokens, below
    /// `limit`; `cap_on` gives the cap at another price (`None` for none).
    ///
    /// Candidates are the profiles named for a tier and the task's own,
    /// when declared, priced, and cheaper by dearest token price. Of those,
    /// the dearest whose cap covers `limit`, else the one with the largest
    /// cap when it is larger than `cap`; else `None`.
    ///
    /// WHY no candidate for a risk route: a high-risk task keeps the model
    /// its risk routes it to (I-002). WHY not a profile on the escalate
    /// chain: a retry must not go back down to a model it escalated away
    /// from. WHY only priced ones: an unknown cost is not free.
    async fn cheaper_profile(
        &self,
        task: &Task,
        price: &ModelPrice,
        cap: u64,
        limit: u64,
        cap_on: impl Fn(&ModelPrice) -> Option<u64>,
    ) -> Option<Cheaper> {
        let route = self.route(task);
        if route.as_ref().is_some_and(|route| route.by_risk) {
            return None;
        }
        let visited = route.map(|route| route.chain).unwrap_or_default();
        let routed = dearest(price);
        let mut names: Vec<&str> = Vec::new();
        for name in [ModelTier::Fast, ModelTier::Balanced, ModelTier::Powerful]
            .map(ModelTier::as_str)
            .into_iter()
            .chain(task.agent_profile.as_deref())
        {
            if !visited.contains(&name) && !names.contains(&name) {
                names.push(name);
            }
        }
        let mut best: Option<Cheaper> = None;
        for name in names {
            let Ok(profile) = self.profiles.resolve(Some(name)) else {
                continue;
            };
            let Ok(backend) = self.backends.resolve(profile.name, profile.profile).await else {
                continue;
            };
            let Some(candidate_price) = self.prices.models.get(&backend.model) else {
                continue;
            };
            let candidate_dearest = dearest(candidate_price);
            if candidate_dearest >= routed {
                continue;
            }
            let candidate = Cheaper {
                profile: name.to_owned(),
                model: backend.model,
                cap: cap_on(candidate_price),
                dearest: candidate_dearest,
            };
            if best
                .as_ref()
                .is_none_or(|best| candidate.better_than(best, limit))
            {
                best = Some(candidate);
            }
        }
        best.filter(|best| best.covers(limit) || best.cap.is_some_and(|best| best > cap))
    }

    async fn create_application_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, ApplicationBehaviorCreationError> {
        self.build_behavior(task, agent_id, false).await
    }

    /// The behavior for an attempt of `task`; `after_stale_reads` continues
    /// the last attempt from its checkpoint when its restored files are
    /// untouched (see [`BehaviorFactory::continue_behavior`]).
    async fn build_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
        after_stale_reads: bool,
    ) -> Result<Box<dyn AgentBehavior>, ApplicationBehaviorCreationError> {
        let (plan, gateway, references, pairs) = self.execution_plan_and_coupling(task).await;
        let complexity = self.complexity(task, pairs).await;
        let decision = &plan.decision;
        info!(
            task = %task.id,
            mode = decision.mode.as_str(),
            runs_as = decision.runs_as.as_str(),
            steps = %join(&plan.steps, |step| step.writes.join(", ")),
            reasons = %join(&decision.reasons, ToString::to_string),
            unresolved = %join(&decision.unresolved, |item| item.as_str().to_owned()),
            gateway = %gateway,
            gateway_tokens = gateway.tokens(),
            references = %join(&references, |edge| format!("{} -> {}", edge.caller, edge.callee)),
            complexity = %complexity.score(),
            tier = complexity.tier.as_str(),
            factors = %join(&complexity.factors, ToString::to_string),
            "execution plan compiled"
        );
        self.plans.record(
            task.id,
            PlanRecord {
                mode: decision.mode.as_str().to_owned(),
                runs_as: decision.runs_as.as_str().to_owned(),
                steps: plan.steps.iter().map(|step| step.writes.clone()).collect(),
                after: plan.steps.iter().map(|step| step.after.clone()).collect(),
                reasons: decision.reasons.iter().map(ToString::to_string).collect(),
                unresolved: decision
                    .unresolved
                    .iter()
                    .map(|item| item.as_str().to_owned())
                    .collect(),
                gateway: gateway.to_string(),
                gateway_tokens: gateway.tokens(),
                references: references
                    .iter()
                    .map(|edge| format!("{} → {}", edge.caller, edge.callee))
                    .collect(),
                complexity: Some(complexity),
                routed: None,
            },
        );
        // WHY a whole token budget per attempt, earlier attempts and
        // reviews not charged (I-083 S3, the user's choice A, 2026-12-01):
        // charged across attempts, one greenfield attempt on a real model
        // spent 158 544 of 200 000 tokens and no retry ever fit, so a task
        // never got the second try its failed checks asked for. A task may
        // now spend up to its budget times its attempts; a profile's dollar
        // `budget-usd` still counts every attempt (`charge_spend_budget`).
        let earlier = self.spend.attempts_used(task.id);
        if earlier > 0 {
            info!(task = %task.id, earlier, "a retry starts on the whole token budget");
        }
        let mut charged = charged(task, gateway.tokens())?;
        // WHY taken here, before the shape is known: a checkpoint resumes
        // one attempt only, and a task that now runs as a coordinator has no
        // worker to resume.
        let mut resume = if after_stale_reads {
            self.resumes.own(task.id).await
        } else {
            self.resumes.take(task.id)
        };
        if let Some(checkpoint) = &resume {
            let remaining = resumed_budget(charged.budget.max_tokens, checkpoint.tokens_spent);
            if remaining == 0 {
                warn!(task = %task.id, spent = checkpoint.tokens_spent, "the interrupted attempt spent the budget; starting over");
                resume = None;
            } else {
                // WHY: the resumed attempt continues the interrupted one, so
                // it gets what that attempt left.
                charged.budget.max_tokens = remaining;
            }
        }
        // WHY not for a resumed attempt or a coordinator: the first continues
        // the interrupted attempt's model, and the second calls no model.
        let may_route = resume.is_none() && plan.runs_as() != ExecutionShape::Coordinator;
        let routed = self
            .charge_spend_budget(task, &gateway, &mut charged, may_route)
            .await?;
        // WHY over the cost route: the attempt cannot fit the routed model's
        // window at all, whatever it would cost (I-053 S2).
        let routed = match self.context_route(task.id) {
            Some(route) => Some(route),
            // WHY over the cost route: a model that cannot do what the task
            // needs is no saving (I-053 S3).
            None => self
                .capability_route(task, routed.as_ref())
                .await
                .or(routed),
        };
        self.plans.route(task.id, routed.clone());
        let task = &charged;
        // WHY the factory: it is the system policy's composition root, so
        // the grants come from the plan, never from the agent itself.
        let authority = Authority::compile(task, &plan, agent_id);
        if plan.runs_as() == ExecutionShape::Coordinator {
            let runtime = self
                .runtime
                .get()
                .cloned()
                .ok_or(ApplicationBehaviorCreationError::RuntimeNotInstalled)?;
            let mut coordinator = CoordinatorAgent::new(task.clone(), &plan, agent_id, runtime)?;
            // WHY handed down: the gateway said what it would need to be
            // sure of, and each step faces the same (I-078 decision 3).
            if let GatewayOutcome::Answered(answer, _) = &gateway
                && !answer.missing_information.is_empty()
            {
                coordinator = coordinator.with_unknowns(answer.missing_information.clone());
            }
            if let Some(registry) = &self.staging {
                coordinator = coordinator.with_staging(registry.clone());
            }
            // WHY recorded: a retry of the task is charged what this attempt
            // and the children it starts spend.
            self.spend.record_coordinator(task.id, gateway.tokens());
            return Ok(Box::new(Authorized {
                inner: Box::new(coordinator),
                authority,
                change_check: None,
                ask_human: None,
                assumptions: None,
                workspace: None,
                gateway_tokens: gateway.tokens(),
                gateway_call: gateway.call(),
            }));
        }

        let resolved = self.resolve_attempt_backend(task, routed.as_ref()).await?;
        let recorder = self
            .events
            .clone()
            .map(koteli_core::audit::DecisionRecorder::new);
        // WHY a staged base: a step of a split task that waits for earlier
        // steps must read what they changed, which waits in staging until
        // the split task's one commit (I-051 S4b).
        let base: Arc<dyn Repository> = match &self.staging {
            Some(registry) => {
                let staged = registry.staged_for(task.id, &task.dependencies);
                if staged.is_empty() {
                    self.repository.clone()
                } else {
                    info!(task = %task.id, files = staged.len(), "worker reads the changes its earlier steps staged");
                    Arc::new(koteli_core::repository::StagedBase::new(
                        self.repository.clone(),
                        &staged,
                    ))
                }
            }
            _ => self.repository.clone(),
        };
        // WHY signed here: this is where the worker's authority becomes its
        // repository's limits, and the grant must say exactly those (I-058).
        let signed = self.node.as_ref().map(|(node, grants)| {
            let grant = koteli_core::authority::SignedGrant::issue(
                &authority,
                &node.node_id,
                node.key(),
                chrono::Utc::now(),
            );
            grants.record(task.id, grant.token());
            (grant, node.clone())
        });
        let prepared = prepare_code_repository(base, task, &authority, recorder, signed);
        if let Some(checkpoint) = &resume {
            restore_into(&prepared, checkpoint).await?;
            // WHY before the tools: whether `dispute_review` is offered
            // depends on what the review left open before the restart.
            if let Some(disputes) = checkpoint.disputes.clone() {
                self.disputes.restore(task.id, disputes);
            }
        }
        let system_prompt = resolved
            .prompt
            .unwrap_or_else(|| build_code_system_prompt(&task.target_paths()));
        let model = CodeModelContext::new(
            resolved.backend,
            resolved.model,
            system_prompt,
            resolved.context_window,
        );
        let mut tools = self.worker_tools(task, &prepared);
        let change_check = self.change_check_tool(task, &prepared);
        if let Some(tool) = &change_check {
            tools.push(tool.clone());
        }
        // WHY one meter for the loop and the tool: sub-tasks get only what
        // the worker has not spent, and the worker may not spend what they
        // got. With no sub-task nothing is reserved, so the loop's limit is
        // the task's budget as before.
        let meter = Arc::new(TokenMeter::default());
        // WHY recorded: a parent that gave this task its share gets back what
        // the task's attempts leave of it.
        self.spend.record(task.id, meter.clone(), gateway.tokens());
        if let Some(parent) = task.parent {
            self.spend.link_child(parent, task.id);
        }
        // WHY only with a world: an assumption is bound to entity versions,
        // and without a world there are none to bind it to (I-077).
        let assumptions = self
            .world
            .as_ref()
            .map(|world| koteli_agents::AssumptionTools::new(Arc::new(world.clone())));
        // WHY only with a ledger: the repository refuses the parent's writes
        // to what it handed off only when it checks them against one.
        let mut staged_writes = None;
        if let (Some(ledger), Some(runtime)) = (&prepared.handoff, self.runtime.get()) {
            let mut spawn = SpawnSubtask::new(
                task.clone(),
                agent_id,
                Arc::new(runtime.clone()),
                ledger.clone(),
                meter.clone(),
                Arc::new(self.spend.clone()),
            );
            if let Some(registry) = &self.staging {
                let writes = Arc::new(StagedWrites::default());
                spawn = spawn.with_staging(
                    registry.clone(),
                    prepared.workspace.clone(),
                    writes.clone(),
                );
                staged_writes = Some(writes);
            }
            if let Some(pair) = &assumptions {
                spawn = spawn.with_assumptions(pair.clone());
            }
            tools.push(Arc::new(spawn));
        }
        // WHY only then: the tool can do nothing until a review found a
        // criterion unmet, and every other attempt would carry it for nothing.
        if self.disputes.has_open(task.id) {
            tools.push(Arc::new(DisputeReview::new(
                task.clone(),
                self.disputes.clone(),
            )));
        }
        // WHY only with a human to ask: a worker with nobody behind the tool
        // would wait for no one; with one, the tool is how it stops guessing
        // (I-041). A human who controls the worker approves the call itself.
        let ask_human = self.ask_human_tool(task);
        if let Some(tool) = &ask_human {
            tools.push(tool.clone());
        }
        if let Some(pair) = &assumptions {
            tools.extend(pair.tools());
        }
        let workspace = prepared.workspace.clone();
        let mut input =
            CodeWorkerInput::new(task.clone(), agent_id, prepared.repository, tools, model)
                .with_stall_reroute(self.stall_may_move(task))
                .with_meter(meter)
                .with_pinned_reads(workspace.clone());
        if let Some(writes) = staged_writes {
            input = input.with_staged_writes(writes);
        }
        if let Some(store) = self.resumes.store() {
            input = input.with_checkpoints(
                store,
                prepared.handoff.clone(),
                Some(self.disputes.clone()),
            );
        }
        if let Some(checkpoint) = resume {
            let asks = self.untaken_asks(&checkpoint, task.id).await;
            if after_stale_reads {
                info!(task = %task.id, turns = checkpoint.turns, files = checkpoint.files.len(), "continuing an attempt whose reads went stale");
                input = input.with_resume_after_stale_reads(checkpoint);
            } else {
                info!(task = %task.id, turns = checkpoint.turns, files = checkpoint.files.len(), asks = asks.len(), "resuming an interrupted worker");
                input = input.with_resume(checkpoint);
            }
            input = input.with_resumed_asks(asks);
            if let Some(store) = self.resumes.store() {
                input = input.with_resumed_control(
                    super::resumes::control_for_attempt(store.as_ref(), task.id).await,
                );
            }
        }
        let input = match self.code_map(task).await {
            Some(code_map) => input.with_code_map(code_map),
            None => input,
        };
        // WHY for every attempt: a retry is told what its own earlier
        // attempts are not, failures of other tasks on these files.
        // WHY an unreadable source is passed on: the compiled context's
        // header tells the worker it is missing (I-060 S2).
        let input = match self.project_memory(task).await {
            Ok(Some(memory)) => input.with_project_memory(memory),
            Ok(None) => input,
            Err(reason) => input.with_unknown_section("project memory", reason),
        };
        let input = match self.recent_events(task).await {
            Ok(Some(events)) => input.with_recent_events(events),
            Ok(None) => input,
            Err(reason) => input.with_unknown_section("recent events", reason),
        };
        // WHY before the version is read: an edit made outside koteli to a
        // target since the last commit must count, so older evidence reads
        // STALE (I-061 S2).
        if let Some(world) = self.world.as_ref().filter(|_| task.tool_permissions.read)
            && let Err(error) = world.observe(&relative_targets(task)).await
        {
            warn!(task = %task.id, %error, "edits made outside koteli to a task's targets could not be observed");
        }
        let input = match &self.world_clock {
            Some(clock) => input.with_world_version(clock.version()),
            None => input,
        };
        let input = match self.world_facts(task).await {
            Ok(Some(facts)) => input.with_world_facts(facts.text, facts.notes),
            Ok(None) => input,
            Err(reason) => input.with_unknown_section("Semantic World", reason),
        };
        // WHY read here, for every attempt: a resumed or retried attempt
        // follows the file as it is now, not as an earlier attempt saw it.
        let input = match self
            .instructions_root
            .as_deref()
            .and_then(crate::project_instructions::project_instructions)
        {
            Some(guidance) => input.with_project_instructions(guidance),
            None => input,
        };
        // WHY read here too: an item the user removed is gone from the next
        // attempt, and one a turn kept reaches it.
        let input = match &self.taught_memory {
            Some(memory) => input.with_taught_memory(memory.guidance()),
            None => input,
        };
        let input = match &change_check {
            Some(tool) => input.with_background_checks(tool.background()),
            None => input,
        };
        let input = match &ask_human {
            Some(tool) => input.with_background_answers(tool.background()),
            None => input,
        };
        Ok(Box::new(Authorized {
            inner: Box::new(self.code_behaviors.create(input).await?),
            authority,
            change_check,
            ask_human,
            assumptions,
            workspace: Some(workspace),
            gateway_tokens: gateway.tokens(),
            gateway_call: gateway.call(),
        }))
    }

    /// `ask_human` for `task`'s worker, when the asker can reach the human
    /// whose chat delegated it.
    fn ask_human_tool(&self, task: &Task) -> Option<Arc<AskHuman>> {
        let asker = self.asker.as_ref().filter(|asker| asker.can_ask(task))?;
        let asked = self
            .questions_asked
            .lock()
            // WHY recover: the map holds counters only, and a panic elsewhere
            // must not stop every later attempt from building.
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(task.id)
            .or_default()
            .clone();
        Some(Arc::new(AskHuman::new(task.clone(), asker.clone(), asked)))
    }

    /// `task`'s rule-based complexity, with its dependents counted through
    /// the code graph when one is configured.
    ///
    /// WHY no refresh wait: a stale index only misses dependents, which
    /// lowers the score; it never holds the attempt back.
    async fn complexity(&self, task: &Task, coupled_pairs: usize) -> Complexity {
        let targets: Vec<String> = task
            .writable_paths()
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        let (rust_dependents, public_api, untested) = match &self.code_graph {
            Some(graph) => (
                graph
                    .file_dependents(&targets)
                    .await
                    .into_iter()
                    .map(|edge| edge.path)
                    .filter(|path| !targets.contains(path))
                    .collect::<BTreeSet<_>>(),
                graph.other_package_dependents(&targets).await,
                graph.untested_targets(&targets).await,
            ),
            None => (BTreeSet::new(), 0, 0),
        };
        // WHY a scan of their own: the code graph indexes Rust; other
        // languages' imports are read by the reference scanner (I-053 S5).
        let other = self.non_rust_structure(&targets).await;
        let dependents = rust_dependents.union(&other.dependents).count();
        // WHY from the plan log: a retry is scored by what its rejected
        // attempt changed; a first attempt has nothing there.
        let retry = self.plans.retry_measure(task.id);
        task_complexity::score(
            task,
            &ComplexityInputs {
                dependents,
                coupled_pairs,
                public_api: public_api + other.public_api,
                untested: untested + other.untested,
                lines_changed: retry.lines_changed,
                public_api_break: retry.public_api_break,
            },
        )
    }

    /// [`Self::execution_plan_and_coupling`] without the coupled pairs.
    #[cfg(test)]
    async fn execution_plan(&self, task: &Task) -> (ExecutionPlan, GatewayOutcome, Vec<CallEdge>) {
        let (plan, gateway, references, _) = self.execution_plan_and_coupling(task).await;
        (plan, gateway, references)
    }

    /// The execution plan for `task`, with its targets' coupling taken from
    /// the code graph when one is configured, and how many distinct target
    /// pairs that coupling found.
    ///
    /// WHY regardless of the task's read grant: the system analyzes the
    /// structure to decide how the task runs; nothing of it reaches the agent.
    async fn execution_plan_and_coupling(
        &self,
        task: &Task,
    ) -> (ExecutionPlan, GatewayOutcome, Vec<CallEdge>, usize) {
        let targets: Vec<String> = task
            .writable_paths()
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let (coupling, references) = self.coupling_and_references(&targets).await;
        let pairs = coupled_pairs(&coupling.edges);
        // WHY never the gateway: a Domain Lead plans its area from the
        // analysis alone, so it cannot split what its parent kept together
        // (I-052 S4).
        if task.parent.is_some()
            && self
                .staging
                .as_ref()
                .is_some_and(|registry| registry.leads(task.id))
        {
            let plan = execution_plan::compile_area_step(task, &coupling);
            return (plan, GatewayOutcome::NotAsked, references, pairs);
        }
        let plan = execution_plan::compile(task, &coupling);
        if plan.decision.unresolved.is_empty() {
            return (plan, GatewayOutcome::NotAsked, references, pairs);
        }
        if targets.len() > MAX_TARGETS {
            return (
                plan,
                GatewayOutcome::TooManyTargets(targets.len()),
                references,
                pairs,
            );
        }
        let (answer, spent) = self.ask_gateway(task, &targets).await;
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                return (
                    plan,
                    GatewayOutcome::Failed(error, spent),
                    references,
                    pairs,
                );
            }
        };
        (
            execution_plan::compile_with_answer(task, &coupling, Some(&answer)),
            GatewayOutcome::Answered(answer, spent),
            references,
            pairs,
        )
    }

    /// How `targets` (distinct, `/`-separated, repository-relative) depend
    /// on one another: the code graph's calls between them when one is
    /// configured, with their references added; also those references alone.
    ///
    /// WHY one function: the execution plan and the delegation guard
    /// (I-087 S3) read the same coupling, so a delegation the guard accepts
    /// as separate groups is the one the plan splits.
    async fn coupling_and_references(&self, targets: &[String]) -> (Coupling, Vec<CallEdge>) {
        // WHY only for several targets: one target runs on one worker
        // whatever its structure, so the graph is not consulted for it.
        let mut coupling = match &self.code_graph {
            Some(graph) if targets.len() > 1 => graph.target_coupling(targets).await,
            _ => Coupling::unknown(),
        };
        // WHY added, never completing: a reference proves two targets change
        // together, but finding none proves nothing (ADR-0013, AO2d).
        let references = match targets.len() > 1 {
            true => self.references(targets).await,
            false => Vec::new(),
        };
        coupling.edges.extend(references.iter().cloned());
        (coupling, references)
    }

    /// The links and path mentions between `targets` in their own text.
    ///
    /// WHY regardless of the task's read grant, as for the code graph: the
    /// system reads the targets to decide how the task runs; nothing of it
    /// reaches the agent.
    async fn references(&self, targets: &[String]) -> Vec<CallEdge> {
        let mut files = Vec::new();
        for target in targets.iter().filter(|target| !target.ends_with('/')) {
            let Ok(bytes) = self.repository.read_file(Path::new(target)).await else {
                continue;
            };
            if bytes.len() > REFERENCE_SCAN_MAX_BYTES {
                continue;
            }
            if let Ok(text) = String::from_utf8(bytes) {
                files.push((target.clone(), text));
            }
        }
        let crates = self.rust_crates(targets).await;
        reference_coupling::references_in(&files, targets, &crates)
    }

    /// The workspace crates `targets` live in, named as code names them, so
    /// a path through one (`koteli_core::a::B`) couples to its targets.
    ///
    /// WHY only the targets' crates: a path into any other crate cannot
    /// reach a target. A target crate that renames another in its
    /// `Cargo.toml` (`alias = { package = "…" }`, or inherited from the root
    /// manifest's `[workspace.dependencies]`) names it `alias` in its own
    /// sources only.
    async fn rust_crates(&self, targets: &[String]) -> Vec<RustCrate> {
        let mut sources: Vec<String> = targets
            .iter()
            .filter(|target| target.ends_with(".rs"))
            .filter_map(|target| reference_coupling::rust_crate_src(target))
            .collect();
        sources.sort();
        sources.dedup();
        let mut crates = Vec::new();
        let mut manifests = Vec::new();
        for src in sources {
            let manifest = match src.rsplit_once('/') {
                Some((root, _)) => format!("{root}/Cargo.toml"),
                None => "Cargo.toml".to_owned(),
            };
            let Some(manifest) = self.read_manifest(&manifest).await else {
                continue;
            };
            let Some(name) = lib_name(&manifest) else {
                continue;
            };
            let exports = match self
                .repository
                .read_file(Path::new(&format!("{src}/lib.rs")))
                .await
            {
                Ok(root) => reference_coupling::rust_exports(&String::from_utf8_lossy(&root)),
                Err(_) => Vec::new(),
            };
            crates.push(RustCrate {
                name,
                src: src.clone(),
                only_in: None,
                exports,
            });
            manifests.push((src, manifest));
        }
        if manifests.is_empty() {
            return crates;
        }
        let workspace = self.read_manifest("Cargo.toml").await;
        for (user, manifest) in &manifests {
            for (alias, package) in renamed_dependencies(manifest, workspace.as_ref()) {
                let renamed = manifests
                    .iter()
                    .find(|(_, other)| package_name(other) == Some(package.as_str()));
                let exports = renamed.and_then(|(src, _)| {
                    crates
                        .iter()
                        .find(|krate| krate.only_in.is_none() && krate.src == *src)
                        .map(|krate| krate.exports.clone())
                });
                if let (Some((src, _)), Some(exports)) = (renamed, exports) {
                    crates.push(RustCrate {
                        name: alias,
                        src: src.clone(),
                        only_in: Some(user.clone()),
                        exports,
                    });
                }
            }
        }
        crates
    }

    /// The `Cargo.toml` at `path`, parsed; `None` when it is missing or
    /// does not parse.
    async fn read_manifest(&self, path: &str) -> Option<toml::Table> {
        let bytes = self.repository.read_file(Path::new(path)).await.ok()?;
        toml::from_str(&String::from_utf8(bytes).ok()?).ok()
    }

    /// The profile the gateway's question runs on instead of the task's own
    /// model: the Planner's, when `agents.toml` declares one on a real model.
    ///
    /// WHY a profile of its own: deciding a split is the Planner's job,
    /// whatever model the task's attempt runs on (I-052 S3).
    ///
    /// WHY not on the offline model: the seeded `[agent.planner]` names no
    /// provider, so it takes the daemon's startup model; on a daemon started
    /// on `mock` while the turn picked a real model, the question went to a
    /// model that answers only in prose, every unknown coupling stayed
    /// unknown, and a new module was split from the file declaring it
    /// (I-084 R1). The task's own model is never worse than that.
    ///
    /// WHY not with no model either: on a daemon with none (I-088 S1) the
    /// seeded planner has no provider, and asking it would fail every split
    /// question that the task's own model can answer.
    fn gateway_profile(&self) -> Option<&'static str> {
        self.profiles()
            .get(PLANNER_PROFILE)
            .is_some_and(|planner| {
                let provider = planner.provider.trim();
                !provider.is_empty() && provider != OFFLINE_PROVIDER
            })
            .then_some(PLANNER_PROFILE)
    }

    /// Ask the task's own model which of its targets must change together;
    /// also what the question spent.
    async fn ask_gateway(
        &self,
        task: &Task,
        targets: &[String],
    ) -> (Result<GatewayAnswer, String>, GatewaySpent) {
        let resolved = match self.gateway_profile() {
            Some(planner) => self.resolve_chat_backend(Some(planner)).await,
            None => self.resolve_task_backend(task).await,
        };
        let resolved = match resolved {
            Ok(resolved) => resolved,
            Err(error) => return (Err(error.to_string()), GatewaySpent::default()),
        };
        // WHY the targets' history: an earlier failure from changing them
        // apart, or who changed which definition, bears on whether they
        // must change together (I-065).
        let history = if task.tool_permissions.read {
            self.files_context(
                targets.to_vec(),
                &task.description,
                &task.id.to_string(),
                None,
            )
            .await
        } else {
            None
        };
        let asked = policy_gateway::ask(
            resolved.backend.as_ref(),
            self.repository.as_ref(),
            task,
            targets,
            history,
            GATEWAY_WAIT,
        )
        .await;
        (
            asked.result.map_err(|error| error.to_string()),
            GatewaySpent {
                tokens: asked.tokens,
                call: ModelCall::reported(&resolved.model, &asked.usage),
            },
        )
    }

    /// The worker's tools: its repository tools, and the code-graph tools
    /// when a graph is configured and the task may read.
    ///
    /// WHY the overlay: the graph answers from the files on disk, and the
    /// worker's own edits live in its private overlay until the task merges;
    /// passing the overlay lets a query see what the worker just wrote.
    fn worker_tools(
        &self,
        task: &Task,
        prepared: &PreparedCodeRepository,
    ) -> Vec<Arc<dyn koteli_core::tool::Tool>> {
        let mut tools = prepared.tools.clone();
        if let Some(graph) = self
            .code_graph
            .as_ref()
            .filter(|_| task.tool_permissions.read)
        {
            tools.extend(crate::code_graph::turn_tools(
                graph,
                graph.root(),
                prepared.workspace.clone(),
            ));
        }
        tools
    }

    /// `check_change` for this attempt, when a checker is configured and the
    /// task may write.
    fn change_check_tool(
        &self,
        task: &Task,
        prepared: &PreparedCodeRepository,
    ) -> Option<Arc<koteli_agents::CheckChange>> {
        let checker = self
            .change_check
            .as_ref()
            .filter(|_| task.tool_permissions.write && !task.writable_paths().is_empty())?;
        Some(Arc::new(koteli_agents::CheckChange::new(
            checker.clone(),
            prepared.workspace.clone(),
            task.clone(),
        )))
    }

    /// The code map of `task`'s files, when a graph is configured and the
    /// task may read.
    async fn code_map(&self, task: &Task) -> Option<String> {
        let graph = self
            .code_graph
            .as_ref()
            .filter(|_| task.tool_permissions.read)?;
        // WHY `/`: the index keys files by their `/`-separated relative path
        // on every platform; an absolute target names nothing in it.
        let targets: Vec<String> = task
            .target_paths()
            .iter()
            .filter(|path| path.is_relative())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        graph.code_map(&targets).await
    }
}

impl ApplicationBehaviorFactory {
    /// What earlier tasks on `task`'s files and their dependents taught,
    /// rendered for its worker, when a memory is kept, the task may read, and
    /// anything is relevant.
    async fn project_memory(&self, task: &Task) -> Result<Option<String>, String> {
        self.project_memory_for(task, relative_targets(task)).await
    }

    /// [`Self::project_memory`] about `targets` (`/`-separated paths), as
    /// the reviewer is told about the changed files (I-060 S4).
    pub(crate) async fn project_memory_for(
        &self,
        task: &Task,
        targets: Vec<String>,
    ) -> Result<Option<String>, String> {
        if !task.tool_permissions.read {
            return Ok(None);
        }
        self.memory_of(targets, &task.id.to_string()).await
    }

    /// The project memory of `targets` and their dependents, rendered, for
    /// `who` (a task id or a chat session, for the log).
    pub(crate) async fn memory_of(
        &self,
        targets: Vec<String>,
        who: &str,
    ) -> Result<Option<String>, String> {
        let Some(memory) = self.memory.as_ref() else {
            return Ok(None);
        };
        let items = match memory.list().await {
            Ok(items) => items,
            Err(error) => {
                // WHY logged and told, not failed: memory is a hint, and must
                // never cost the task or the turn.
                warn!(who, %error, "the project memory could not be read");
                return Err("the store could not be read".into());
            }
        };
        if items.is_empty() {
            return Ok(None);
        }
        let mut files = targets.clone();
        if let Some(graph) = &self.code_graph {
            for dependent in graph.file_dependents(&files.clone()).await {
                if !files.contains(&dependent.path) {
                    files.push(dependent.path);
                }
            }
        }
        let mut entities = self.used_entities(&targets).await;
        // WHY their former ids too: an item about a definition before its
        // rename is about the same definition (I-080 S3).
        if let Some(world) = &self.world {
            entities = world.with_former(entities).await;
        }
        // WHY every item's files: one found by entity rests on a file
        // outside `files`, and staleness is judged by each of its files.
        let hashed: BTreeSet<String> = files
            .iter()
            .cloned()
            .chain(
                items
                    .iter()
                    .flat_map(|item| item.files.iter().map(|file| file.path.clone())),
            )
            .collect();
        let now = crate::memory::hashes_of(self.repository.as_ref(), hashed).await;
        let relevant = koteli_core::memory::relevant(&items, &files, &entities, &now);
        Ok(koteli_core::memory::render(&relevant))
    }
}

impl ApplicationBehaviorFactory {
    /// The Semantic World section for `task`'s worker (I-060 S3), when a
    /// world is kept and the task may read.
    async fn world_facts(
        &self,
        task: &Task,
    ) -> Result<Option<crate::world_facts::WorldFacts>, String> {
        self.world_facts_for(task, relative_targets(task)).await
    }

    /// [`Self::world_facts`] about `targets` (I-060 S4).
    pub(crate) async fn world_facts_for(
        &self,
        task: &Task,
        targets: Vec<String>,
    ) -> Result<Option<crate::world_facts::WorldFacts>, String> {
        if !task.tool_permissions.read {
            return Ok(None);
        }
        self.world_facts_of(targets, &task.description, &task.id.to_string())
            .await
    }

    /// The Semantic World facts of `targets`, named definitions in `about`
    /// first, for `who` (for the log).
    pub(crate) async fn world_facts_of(
        &self,
        targets: Vec<String>,
        about: &str,
        who: &str,
    ) -> Result<Option<crate::world_facts::WorldFacts>, String> {
        let Some(world) = self.world.as_ref() else {
            return Ok(None);
        };
        let (table, evidence) = world.entities_and_evidence().await.map_err(|error| {
            // WHY told, not failed: the world is a hint, and must never cost
            // the task or the turn.
            warn!(who, %error, "the Semantic World could not be read");
            "the entity table or evidence log could not be read".to_owned()
        })?;
        let by = world.changed_by().await.unwrap_or_else(|error| {
            // WHY empty: attribution is a detail of the facts, which stand
            // without it.
            warn!(who, %error, "who changed each world version could not be read");
            Default::default()
        });
        Ok(Some(crate::world_facts::world_facts(
            &table, &evidence, &by, &targets, about,
        )))
    }

    /// The compiled context about `files` for a chat turn whose message
    /// `about` names them (I-062 S2, S3), or the policy gateway's question
    /// about them (I-065): their project memory, Semantic World
    /// facts, and recent events under a fixed budget, after the compiled header; `None` when
    /// nothing is kept and nothing is to be said.
    pub(crate) async fn files_context(
        &self,
        files: Vec<String>,
        about: &str,
        session: &str,
        ledger: Option<String>,
    ) -> Option<String> {
        use koteli_core::context::{Section, SectionBody};
        if files.is_empty() && ledger.is_none() {
            return None;
        }
        let mut sections = Vec::new();
        // WHY first: what the conversation did is what a later turn most
        // needs, and compaction cannot remove it (I-069).
        if let Some(ledger) = ledger {
            sections.push(Section {
                name: "conversation ledger",
                body: SectionBody::Lines(ledger),
                notes: Vec::new(),
            });
        }
        // WHY only with files: a turn naming nothing gets the ledger alone.
        if !files.is_empty() {
            match self.memory_of(files.clone(), session).await {
                Ok(Some(memory)) => sections.push(Section {
                    name: "project memory",
                    body: SectionBody::Lines(memory),
                    notes: Vec::new(),
                }),
                Ok(None) => {}
                Err(reason) => sections.push(Section {
                    name: "project memory",
                    body: SectionBody::Unknown(reason),
                    notes: Vec::new(),
                }),
            }
            let events = self.recent_events_of(&files, session).await;
            match self.world_facts_of(files, about, session).await {
                Ok(Some(facts)) => sections.push(Section {
                    name: "Semantic World",
                    body: facts
                        .text
                        .map_or_else(|| SectionBody::Whole(String::new()), SectionBody::Lines),
                    notes: facts.notes,
                }),
                Ok(None) => {}
                Err(reason) => sections.push(Section {
                    name: "Semantic World",
                    body: SectionBody::Unknown(reason),
                    notes: Vec::new(),
                }),
            }
            match events {
                Ok(Some(events)) => sections.push(Section {
                    name: "recent events",
                    body: SectionBody::Lines(events),
                    notes: Vec::new(),
                }),
                Ok(None) => {}
                Err(reason) => sections.push(Section {
                    name: "recent events",
                    body: SectionBody::Unknown(reason),
                    notes: Vec::new(),
                }),
            }
        }
        if sections.is_empty() {
            return None;
        }
        let compiled =
            koteli_core::context::compile(self.world_version(), CHAT_CONTEXT_BYTES, sections);
        if compiled.used == 0 && !compiled.header.contains('\n') {
            return None;
        }
        let mut text = compiled.header;
        for kept in compiled.kept.into_iter().flatten() {
            text.push_str("\n\n");
            text.push_str(&kept);
        }
        Some(text)
    }

    /// The store worker checkpoints and kept asks go to, when there is one.
    pub(crate) fn checkpoint_store(
        &self,
    ) -> Option<Arc<dyn koteli_core::execution::CheckpointStore>> {
        self.resumes.store()
    }

    /// The asks `checkpoint`'s attempt had not taken (I-059 S4b).
    async fn untaken_asks(
        &self,
        checkpoint: &koteli_core::execution::WorkerCheckpoint,
        task: TaskId,
    ) -> Vec<String> {
        match self.resumes.store() {
            Some(store) => super::resumes::asks_for_attempt(store.as_ref(), checkpoint, task).await,
            None => Vec::new(),
        }
    }

    /// What the journal recently recorded about `task`'s targets (I-059 S3),
    /// when events are kept and the task may read.
    async fn recent_events(&self, task: &Task) -> Result<Option<String>, String> {
        if !task.tool_permissions.read {
            return Ok(None);
        }
        self.recent_events_of(&relative_targets(task), &task.id.to_string())
            .await
    }

    /// What the journal recently recorded about `files`, for `who` (a task
    /// id or a chat session, for the log).
    pub(crate) async fn recent_events_of(
        &self,
        files: &[String],
        who: &str,
    ) -> Result<Option<String>, String> {
        let Some(events) = self.events.as_ref() else {
            return Ok(None);
        };
        let next = events.next_cursor().await.value();
        let start = next.saturating_sub(crate::recent_events::RECENT_EVENT_WINDOW);
        let replay = match events
            .replay(koteli_core::event::EventCursor::new(start))
            .await
        {
            Ok(replay) => replay,
            Err(error) => {
                // WHY logged: the journal is a hint here, never a cost.
                warn!(who, %error, "recent events could not be read");
                return Err("the journal could not be read".into());
            }
        };
        Ok(crate::recent_events::recent_events(&replay.records, files))
    }

    /// The definitions `targets` use from the files they depend on (one
    /// hop): those whose name a target's text holds (I-055 S5).
    ///
    /// WHY by name in the text: the module graph says which file a target
    /// depends on, not which of its definitions; a name the target never
    /// writes is not one it uses.
    async fn used_entities(&self, targets: &[String]) -> Vec<String> {
        let Some(graph) = &self.code_graph else {
            return Vec::new();
        };
        let mut texts = Vec::new();
        for target in targets {
            if let Ok(content) = self.repository.read_file(Path::new(target)).await {
                texts.push(String::from_utf8_lossy(&content).into_owned());
            }
        }
        let mut used = Vec::new();
        for dependency in graph.file_dependencies(targets).await {
            let Ok(content) = self.repository.read_file(Path::new(&dependency)).await else {
                continue;
            };
            for entity in crate::world::entities_of(&dependency, &content) {
                let names = crate::world::entity_names(&entity.id);
                if texts.iter().any(|text| {
                    names
                        .iter()
                        .any(|name| crate::world::names_word(text, name))
                }) {
                    used.push(entity.id);
                }
            }
        }
        used
    }
}

/// Stage a checkpoint's edits in the worker's overlay and hand off again
/// what the interrupted attempt handed to sub-tasks.
///
/// WHY the overlay beneath the capability checks: these are the attempt's
/// own earlier writes; validation checks their scope again.
async fn restore_into(
    prepared: &PreparedCodeRepository,
    checkpoint: &koteli_core::execution::WorkerCheckpoint,
) -> Result<(), ApplicationBehaviorCreationError> {
    for file in &checkpoint.files {
        prepared
            .workspace
            .write_file(std::path::Path::new(&file.path), file.content.as_bytes())
            .await
            .map_err(|error| ApplicationBehaviorCreationError::Resume(error.to_string()))?;
    }
    if let Some(ledger) = &prepared.handoff
        && !checkpoint.handed_off.is_empty()
    {
        ledger
            .hand_off(&checkpoint.handed_off)
            .map_err(|error| ApplicationBehaviorCreationError::Resume(error.to_string()))?;
    }
    Ok(())
}

/// A behavior with the authority the factory compiled for it, which the
/// runtime registers and enforces.
struct Authorized {
    inner: Box<dyn AgentBehavior>,
    authority: Authority,
    /// The attempt's `check_change`, whose use the output reports.
    change_check: Option<Arc<koteli_agents::CheckChange>>,
    /// The attempt's `ask_human`, bound to its mailbox's wait clock and
    /// question tally when it runs.
    ask_human: Option<Arc<AskHuman>>,
    /// The attempt's `assume` and `withdraw`, bound to its mailbox's
    /// assumption tally when it runs (I-077).
    assumptions: Option<Arc<koteli_agents::AssumptionTools>>,
    /// The worker's private overlay, whose reads the output reports.
    workspace: Option<Arc<koteli_core::repository::WorkspaceRepository>>,
    /// What the policy gateway spent planning this attempt.
    gateway_tokens: u64,
    gateway_call: Option<ModelCall>,
}

#[async_trait]
impl AgentBehavior for Authorized {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        bus: &EventBus,
    ) -> Result<koteli_core::agent::AgentOutput, koteli_shared::error::SystemError> {
        mailbox
            .usage()
            .add_gateway(self.gateway_tokens, self.gateway_call.clone());
        if let Some(tool) = &self.ask_human {
            tool.bind(mailbox.wait_clock(), mailbox.questions());
        }
        if let (Some(tools), Some(tally)) = (&self.assumptions, mailbox.assumptions()) {
            tools.bind(tally);
        }
        let mut output = self.inner.execute(mailbox, bus).await?;
        output.change_checks = self.change_check.as_ref().map(|tool| tool.used());
        if let Some(workspace) = &self.workspace {
            output.reads = workspace
                .unstaged_reads()
                .map_err(koteli_shared::error::SystemError::Repository)?;
            output.bases = workspace
                .change_bases()
                .map_err(koteli_shared::error::SystemError::Repository)?;
        }
        Ok(output)
    }

    fn authority(&self) -> Option<&Authority> {
        Some(&self.authority)
    }

    fn read_log(&self) -> Option<Arc<koteli_core::repository::WorkspaceRepository>> {
        self.workspace.clone()
    }
}

/// The name code uses for the crate `manifest` (a `Cargo.toml`) declares:
/// its `[lib] name`, else its package name with `-` spelled `_`. `None` for
/// a virtual workspace manifest or one that does not parse.
#[cfg(test)]
fn crate_name(manifest: &str) -> Option<String> {
    lib_name(&toml::from_str(manifest).ok()?)
}

/// The name code uses for the crate of a parsed manifest: `[lib] name`, else
/// the package name with `-` spelled `_`.
pub(crate) fn lib_name(manifest: &toml::Table) -> Option<String> {
    let name = |section: &str| {
        manifest
            .get(section)?
            .get("name")?
            .as_str()
            .map(|name| name.replace('-', "_"))
    };
    name("lib").or_else(|| name("package"))
}

/// The `[package] name` of `manifest`, as other manifests' `package = "…"`
/// spell it.
pub(crate) fn package_name(manifest: &toml::Table) -> Option<&str> {
    manifest.get("package")?.get("name")?.as_str()
}

/// The dependency tables of a manifest, also under `[target.<cfg>]`.
const DEPENDENCY_SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// The dependencies `manifest` renames, as (the name its code uses, the
/// package): `alias = { package = "x", … }`, or `alias = { workspace = true }`
/// where `workspace`'s `[workspace.dependencies]` renames `alias`.
pub(crate) fn renamed_dependencies(
    manifest: &toml::Table,
    workspace: Option<&toml::Table>,
) -> Vec<(String, String)> {
    let inherited =
        workspace.and_then(|root| root.get("workspace")?.get("dependencies")?.as_table());
    fn sections_of(table: &toml::Table) -> Vec<&toml::Table> {
        DEPENDENCY_SECTIONS
            .iter()
            .filter_map(|section| table.get(*section)?.as_table())
            .collect()
    }
    let mut sections = sections_of(manifest);
    if let Some(platforms) = manifest.get("target").and_then(toml::Value::as_table) {
        for platform in platforms.values().filter_map(toml::Value::as_table) {
            sections.extend(sections_of(platform));
        }
    }
    let mut renames = Vec::new();
    for (key, spec) in sections.into_iter().flatten() {
        let package = spec.get("package").or_else(|| {
            spec.get("workspace")?
                .as_bool()
                .filter(|inherits| *inherits)?;
            inherited?.get(key)?.get("package")
        });
        if let Some(package) = package.and_then(toml::Value::as_str) {
            let rename = (key.replace('-', "_"), package.to_owned());
            if !renames.contains(&rename) {
                renames.push(rename);
            }
        }
    }
    renames
}

/// A `budget-usd` that covers an attempt's task.
#[derive(Debug, PartialEq, Eq)]
struct BudgetHolder {
    /// The task whose profile set the budget: the attempt's own or one it
    /// is under.
    task_id: TaskId,
    /// Whether that task is above the attempt's.
    above: bool,
    budget_micro_usd: u64,
}

/// The budgets that cover `task`: its own profile's, then each of the tasks
/// above it whose profile has one, nearest first. `parent` finds a task
/// above by its id; `budget_of` reads a profile's budget.
fn budget_holders<'a>(
    task: &'a Task,
    parent: impl Fn(TaskId) -> Option<&'a Task>,
    budget_of: impl Fn(&str) -> Option<f64>,
) -> Vec<BudgetHolder> {
    let mut holders = Vec::new();
    let mut seen = HashSet::new();
    let mut at = Some(task);
    // WHY `seen`: a parent cycle in a broken record must not loop forever.
    while let Some(current) = at.filter(|current| seen.insert(current.id)) {
        if let Some(budget) = current.agent_profile.as_deref().and_then(&budget_of) {
            holders.push(BudgetHolder {
                task_id: current.id,
                above: current.id != task.id,
                // Saturates (the `as` cast) only past 18 trillion dollars.
                budget_micro_usd: (budget * 1_000_000.0).round() as u64,
            });
        }
        at = current.parent.and_then(&parent);
    }
    holders
}

/// The least of what an attempt may spend in tokens of each of `holders`'
/// budgets after what `spent` says was spent under its task, with the
/// holder and spend it came from: `None` for no cap.
///
/// # Errors
/// [`ApplicationBehaviorCreationError::SpentMoney`] for the first holder
/// whose budget has nothing left (see [`budget_cap`]).
fn tightest_cap<'h>(
    holders: &'h [BudgetHolder],
    spent: impl Fn(&BudgetHolder) -> Cost,
    price: Option<&ModelPrice>,
) -> Result<Option<(u64, &'h BudgetHolder, Cost)>, ApplicationBehaviorCreationError> {
    let mut tightest: Option<(u64, &BudgetHolder, Cost)> = None;
    for holder in holders {
        let spent = spent(holder);
        if let Some(cap) = budget_cap(holder, spent, price)?
            && tightest.is_none_or(|(least, ..)| cap < least)
        {
            tightest = Some((cap, holder, spent));
        }
    }
    Ok(tightest)
}

/// What an attempt may spend in tokens of `holder`'s budget after `spent`,
/// on a model at `price`: `None` for no cap (an unpriced or free model).
///
/// # Errors
/// [`ApplicationBehaviorCreationError::SpentMoney`] when nothing is left,
/// or too little to buy one token.
fn budget_cap(
    holder: &BudgetHolder,
    spent: Cost,
    price: Option<&ModelPrice>,
) -> Result<Option<u64>, ApplicationBehaviorCreationError> {
    let remaining = holder.budget_micro_usd.saturating_sub(spent.micro_usd);
    let cap = price.and_then(|price| tokens_within(remaining, price));
    if remaining == 0 || cap == Some(0) {
        return Err(ApplicationBehaviorCreationError::SpentMoney {
            holder: holder.above.then_some(holder.task_id),
            spent_micro_usd: spent.micro_usd,
            budget_micro_usd: holder.budget_micro_usd,
            unpriced_tokens: spent.unpriced_tokens,
        });
    }
    Ok(cap)
}

/// The tokens `remaining` millionths of a dollar buy at `price`'s dearest
/// token, or `None` when every token is free.
fn tokens_within(remaining: u64, price: &ModelPrice) -> Option<u64> {
    // A price per million tokens is a price in millionths of a dollar per
    // token.
    let dearest = dearest(price);
    // Saturates (the `as` cast) only for a near-free price.
    (dearest > 0.0).then(|| (remaining as f64 / dearest).floor() as u64)
}

/// `price`'s dearest token, per million tokens.
fn dearest(price: &ModelPrice) -> f64 {
    [
        price.input,
        price.output,
        price.cached_input.unwrap_or(price.input),
        price.cache_write.unwrap_or(price.input),
    ]
    .into_iter()
    .fold(0.0_f64, f64::max)
}

/// The profiles a task's model is routed through before cost.
struct Route<'a> {
    /// The start and each `escalate` link taken, in order; the last is the
    /// routed profile.
    chain: Vec<&'a str>,
    /// Whether the start was the task's risk profile.
    by_risk: bool,
}

/// A declared profile cheaper than the one an attempt was routed to.
struct Cheaper {
    profile: String,
    model: String,
    /// The tokens the tightest budget buys on its model; `None` for free.
    cap: Option<u64>,
    /// Its dearest token, per million tokens.
    dearest: f64,
}

impl Cheaper {
    /// Whether its cap leaves an attempt its full `limit`.
    fn covers(&self, limit: u64) -> bool {
        self.cap.is_none_or(|cap| cap >= limit)
    }

    /// Whether an attempt of `limit` tokens is better off on this than on
    /// `other`: one that covers the limit beats one that does not, the
    /// dearer of two that do (the most capable model the budget affords),
    /// and the larger cap of two that do not.
    fn better_than(&self, other: &Self, limit: u64) -> bool {
        match (self.covers(limit), other.covers(limit)) {
            (true, false) => true,
            (false, true) => false,
            (true, true) => self.dearest > other.dearest,
            (false, false) => self.cap > other.cap,
        }
    }
}

/// What a resumed attempt may spend of the `charged` budget, after the
/// tokens its checkpoint says the interrupted attempt spent.
///
/// WHY: a resumed attempt continues the interrupted one, so it gets only
/// what that one left of its own budget.
fn resumed_budget(charged: u64, checkpoint_spent: u64) -> u64 {
    charged.saturating_sub(checkpoint_spent)
}

/// `task` with this attempt's policy-gateway tokens taken from its budget,
/// so its worker or coordinator runs on what is left.
///
/// WHY per attempt: each attempt gets the whole budget (I-083 S3, the
/// user's choice A); the stored task keeps its declared budget.
fn charged(task: &Task, gateway: u64) -> Result<Task, ApplicationBehaviorCreationError> {
    let budget = task.budget.max_tokens;
    let remaining = budget.saturating_sub(gateway);
    if remaining == 0 && gateway > 0 {
        return Err(ApplicationBehaviorCreationError::SpentBudget { gateway, budget });
    }
    let mut charged = task.clone();
    charged.budget.max_tokens = remaining;
    Ok(charged)
}

/// What the LLM gateway contributed to a plan, for the daemon log.
enum GatewayOutcome {
    /// The rules settled the decision.
    NotAsked,
    TooManyTargets(usize),
    /// Why no answer was used, and what the question spent.
    Failed(String, GatewaySpent),
    Answered(GatewayAnswer, GatewaySpent),
}

/// What one gateway question spent.
#[derive(Debug, Clone, Default)]
struct GatewaySpent {
    tokens: u64,
    /// The call, when the provider reported its usage, for pricing it.
    call: Option<ModelCall>,
}

impl GatewayOutcome {
    /// The tokens the gateway question spent, charged to the task.
    fn tokens(&self) -> u64 {
        self.spent().map_or(0, |spent| spent.tokens)
    }

    /// The gateway's call, when there was one its provider reported.
    fn call(&self) -> Option<ModelCall> {
        self.spent().and_then(|spent| spent.call.clone())
    }

    fn spent(&self) -> Option<&GatewaySpent> {
        match self {
            Self::NotAsked | Self::TooManyTargets(_) => None,
            Self::Failed(_, spent) | Self::Answered(_, spent) => Some(spent),
        }
    }
}

impl std::fmt::Display for GatewayOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAsked => f.write_str("not asked"),
            Self::TooManyTargets(count) => {
                write!(f, "not asked: {count} targets, over {MAX_TARGETS}")
            }
            Self::Failed(error, _) => write!(f, "failed: {error}"),
            Self::Answered(answer, _) => write!(
                f,
                "answered ({} uncertainty{}): {}",
                answer.uncertainty.as_str(),
                answer
                    .recommended_mode
                    .map(|mode| format!(", recommends {}", mode.as_str()))
                    .unwrap_or_default(),
                answer.rationale
            ),
        }
    }
}

fn join<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    items.iter().map(show).collect::<Vec<_>>().join("; ")
}

#[async_trait]
impl BehaviorFactory for ApplicationBehaviorFactory {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        self.create_application_behavior(task, agent_id)
            .await
            .map_err(creation_error)
    }

    async fn continue_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        self.build_behavior(task, agent_id, true)
            .await
            .map_err(creation_error)
    }

    async fn file_dependents(&self, paths: &[String]) -> Vec<ReadDependency> {
        match &self.code_graph {
            Some(graph) => graph.file_dependents(paths).await,
            None => Vec::new(),
        }
    }

    async fn reroute_for_stall(&self, task: &Task, reason: &str) -> Option<String> {
        let current_route = self.context_route(task.id);
        let current = self
            .resolve_attempt_backend(task, current_route.as_ref())
            .await
            .ok()?;
        let from = current_route
            .map(|route| route.profile)
            .or_else(|| self.model_profile(task).map(str::to_owned))
            .or_else(|| task.agent_profile.clone())
            .unwrap_or_else(|| "default".to_owned());
        let tier = stronger_tier(self.profiles(), &from)?;
        let note = format!(
            "stalled on {} ({reason}); continued on {tier}",
            current.model
        );
        info!(task = %task.id, from = %from, to = %tier, reason, "moving a stalled attempt to a stronger tier");
        self.context_routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                task.id,
                StoredRoute {
                    profile: tier,
                    from,
                    reason: note.clone(),
                },
            );
        Some(note)
    }

    async fn reroute_for_context(&self, task: &Task) -> Option<String> {
        let current_route = self.context_route(task.id);
        let current = self
            .resolve_attempt_backend(task, current_route.as_ref())
            .await
            .ok()?;
        let window = current.context_window?;
        let from = current_route
            .map(|route| route.profile)
            .or_else(|| self.model_profile(task).map(str::to_owned))
            .or_else(|| task.agent_profile.clone())
            .unwrap_or_else(|| "default".to_owned());
        let (name, larger) = larger_window(self.profiles(), window)?;
        let reason = format!(
            "context window full on {} ({window} tokens); continued on {name} ({larger} tokens)",
            current.model
        );
        info!(task = %task.id, from = %from, to = %name, window, larger, "moving the attempt to a larger context window");
        self.context_routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                task.id,
                StoredRoute {
                    profile: name,
                    from,
                    reason: reason.clone(),
                },
            );
        Some(reason)
    }
}

impl ApplicationBehaviorFactory {
    /// What the files importing `targets` that are not Rust add to the
    /// score: dependents, public API, and coverage gap, from one scan by the
    /// reference scanner over the files of those targets' languages, at
    /// most [`NON_RUST_SCAN_MAX_FILES`] files, each at most
    /// [`REFERENCE_SCAN_MAX_BYTES`] (I-053 S5, I-076).
    async fn non_rust_structure(&self, targets: &[String]) -> NonRustStructure {
        let scanned: Vec<&String> = targets
            .iter()
            .filter(|target| !target.ends_with(".rs") && !target.ends_with('/'))
            .filter(|target| {
                NON_RUST_EXTENSIONS
                    .iter()
                    .any(|extension| target.ends_with(&format!(".{extension}")))
            })
            .collect();
        if scanned.is_empty() {
            return NonRustStructure::default();
        }
        let extensions: BTreeSet<&str> = scanned
            .iter()
            .filter_map(|target| target.rsplit_once('.').map(|(_, extension)| extension))
            .collect();
        let mut files = Vec::new();
        'globs: for extension in &extensions {
            let Ok(paths) = self.repository.glob(&format!("**/*.{extension}")).await else {
                continue;
            };
            for path in paths {
                if files.len() >= NON_RUST_SCAN_MAX_FILES {
                    warn!(
                        files = files.len(),
                        "the non-Rust dependents scan stopped at its file limit"
                    );
                    break 'globs;
                }
                // WHY targets are read too: a test the task writes beside
                // its target covers it (I-076 decision 4).
                let name = path.to_string_lossy().replace('\\', "/");
                let Ok(bytes) = self.repository.read_file(&path).await else {
                    continue;
                };
                if bytes.len() > REFERENCE_SCAN_MAX_BYTES {
                    continue;
                }
                if let Ok(text) = String::from_utf8(bytes) {
                    files.push((name, text));
                }
            }
        }
        let globs: BTreeSet<&str> = extensions
            .iter()
            .flat_map(|extension| non_rust_structure::manifest_globs(extension))
            .copied()
            .collect();
        let mut manifests = Vec::new();
        for glob in globs {
            if let Ok(paths) = self.repository.glob(glob).await {
                manifests.extend(
                    paths
                        .into_iter()
                        .map(|path| path.to_string_lossy().replace('\\', "/")),
                );
            }
        }
        let wanted: Vec<String> = scanned.into_iter().cloned().collect();
        let imports: Vec<(String, String)> = reference_coupling::references(&files, &wanted)
            .into_iter()
            .filter(|edge| wanted.contains(&edge.callee))
            .map(|edge| (edge.caller, edge.callee))
            .collect();
        non_rust_structure::measure(&imports, targets, &manifests)
    }

    /// How many extra links `task`'s retries moved up for what they spent.
    fn spend_escalations_of(&self, task: TaskId) -> usize {
        self.spend_escalations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&task)
            .map_or(0, BTreeSet::len)
    }

    /// Before a retry: when the rejected attempt spent at least half of what
    /// its budgets had left before it, move one more link up the escalation
    /// chain; and when what is left cannot pay for another attempt on the
    /// model that gives (the last attempt's cost at its price), refuse it
    /// (I-053 S4).
    ///
    /// # Errors
    /// [`ApplicationBehaviorCreationError::CannotAffordRetry`].
    async fn escalate_for_spend(
        &self,
        task: &Task,
        snapshot: Option<&koteli_core::runtime::RuntimeSnapshot>,
        holders: &[BudgetHolder],
        planning: Cost,
    ) -> Result<(), ApplicationBehaviorCreationError> {
        if task.retry_feedback.is_empty() {
            return Ok(());
        }
        let Some(last) = snapshot
            .and_then(|snapshot| snapshot.timing(task.id))
            .and_then(|timing| {
                timing
                    .attempts
                    .iter()
                    .rev()
                    .find_map(|attempt| attempt.usage.clone())
            })
        else {
            return Ok(());
        };
        let left = holders
            .iter()
            .map(|holder| {
                let spent = snapshot
                    .iter()
                    .flat_map(|snapshot| snapshot.spent_under(holder.task_id))
                    .fold(planning, |cost, usage| cost.plus(self.prices.cost(&usage)));
                holder.budget_micro_usd.saturating_sub(spent.micro_usd)
            })
            .min()
            .unwrap_or(u64::MAX);
        self.escalate_for_spend_with(task, &last, left).await
    }

    /// [`Self::escalate_for_spend`] for the rejected attempt's usage `last`
    /// and the least its budgets have `left` (in millionths of a dollar).
    ///
    /// # Errors
    /// [`ApplicationBehaviorCreationError::CannotAffordRetry`].
    async fn escalate_for_spend_with(
        &self,
        task: &Task,
        last: &AttemptUsage,
        left: u64,
    ) -> Result<(), ApplicationBehaviorCreationError> {
        let last_cost = self.prices.cost(last).micro_usd;
        if last_cost == 0 {
            return Ok(());
        }
        let before_it = left.saturating_add(last_cost);
        if last_cost.saturating_mul(2) < before_it {
            return Ok(());
        }
        let last_model = last.model.clone();
        let newly = self
            .spend_escalations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(task.id)
            .or_default()
            .insert(task.retry_feedback.len());
        let next_model = self
            .resolve_task_backend(task)
            .await
            .ok()
            .map(|resolved| resolved.model);
        if newly {
            info!(
                task = %task.id,
                spent = %usd(last_cost),
                of = %usd(before_it),
                from = last_model.as_deref().unwrap_or("unknown"),
                to = next_model.as_deref().unwrap_or("unknown"),
                "the rejected attempt spent half of what was left; escalating its retry"
            );
        }
        // WHY the last attempt's own tokens at the next model's price: the
        // retry continues the same work, so it is the best estimate there is;
        // its gateway, review, and fallback calls ran on other models.
        if let Some(model) = next_model.as_deref()
            && self.prices.models.contains_key(model)
        {
            let estimate = self
                .prices
                .cost(&AttemptUsage {
                    model: Some(model.to_owned()),
                    model_calls: last.model_calls,
                    estimated_calls: last.estimated_calls,
                    input_tokens: last.input_tokens,
                    output_tokens: last.output_tokens,
                    cached_input_tokens: last.cached_input_tokens,
                    cache_write_tokens: last.cache_write_tokens,
                    reasoning_tokens: last.reasoning_tokens,
                    ..AttemptUsage::default()
                })
                .micro_usd;
            if estimate > left {
                return Err(ApplicationBehaviorCreationError::CannotAffordRetry {
                    left_micro_usd: left,
                    estimate_micro_usd: estimate,
                    model: model.to_owned(),
                });
            }
        }
        Ok(())
    }

    /// The capabilities `task` needs, from its files: `vision` for an image,
    /// a target's language when some profile declares that language, and
    /// `long-context` when its targets' estimated tokens exceed half of
    /// `window` (I-053 S3).
    async fn task_needs(&self, task: &Task, window: Option<u64>) -> BTreeSet<String> {
        use koteli_core::agent::{
            CAPABILITY_LONG_CONTEXT, CAPABILITY_VISION, is_image, language_of,
        };
        let declared: BTreeSet<&str> = self
            .profiles()
            .values()
            .flat_map(|profile| profile.capabilities.iter().map(String::as_str))
            .collect();
        let mut needs = BTreeSet::new();
        let files: Vec<String> = task
            .context_refs
            .iter()
            .filter(|reference| matches!(reference.kind, koteli_shared::task::ContextKind::File))
            .map(|reference| reference.id.replace('\\', "/"))
            .collect();
        if files.iter().any(|path| is_image(path)) {
            needs.insert(CAPABILITY_VISION.to_owned());
        }
        let mut bytes: u64 = 0;
        for target in task.writable_paths() {
            let target = target.to_string_lossy().replace('\\', "/");
            if let Some(language) =
                language_of(&target).filter(|language| declared.contains(language))
            {
                needs.insert(language.to_owned());
            }
            if let Ok(content) = self.repository.read_file(Path::new(&target)).await {
                bytes = bytes.saturating_add(content.len() as u64);
            }
        }
        // WHY a quarter: about four bytes of source make one token.
        if window.is_some_and(|window| bytes / 4 > window / 2) {
            needs.insert(CAPABILITY_LONG_CONTEXT.to_owned());
        }
        needs
    }

    /// The route to a profile that has every capability `task` needs, when
    /// the profile `current` (else its usual one) lacks one: the cheapest
    /// such declared profile by dearest token price, unpriced ones last by
    /// name; `None` when nothing is needed, the profile has it all, or no
    /// profile does (I-053 S3).
    async fn capability_route(
        &self,
        task: &Task,
        current: Option<&StoredRoute>,
    ) -> Option<StoredRoute> {
        let resolved = self.resolve_attempt_backend(task, current).await.ok()?;
        let needs = self.task_needs(task, resolved.context_window).await;
        if needs.is_empty() {
            return None;
        }
        let from = current
            .map(|route| route.profile.clone())
            .or_else(|| self.model_profile(task).map(str::to_owned))
            .or_else(|| task.agent_profile.clone())
            .unwrap_or_else(|| "default".to_owned());
        let has_all =
            |profile: &AgentProfile| needs.iter().all(|need| profile.capabilities.contains(need));
        if self.profiles().get(&from).is_some_and(has_all) {
            return None;
        }
        let listed = needs.iter().cloned().collect::<Vec<_>>().join(", ");
        let Some((name, profile)) = self
            .profiles()
            .iter()
            .filter(|(_, profile)| has_all(profile))
            .min_by(|(left_name, left), (right_name, right)| {
                let price = |profile: &AgentProfile| {
                    self.prices
                        .models
                        .get(&profile.model)
                        .map_or(f64::INFINITY, dearest)
                };
                price(left)
                    .total_cmp(&price(right))
                    .then_with(|| left_name.cmp(right_name))
            })
        else {
            warn!(task = %task.id, needs = %listed, "no declared profile has every capability the task needs; routing as before");
            return None;
        };
        let reason = format!("needs {listed}; {name} ({}) has it", profile.model);
        info!(task = %task.id, from = %from, to = %name, needs = %listed, "routing the attempt to a profile with the capabilities it needs");
        Some(StoredRoute {
            profile: name.clone(),
            from,
            reason,
        })
    }

    /// The larger-window route a task's continued attempt runs on, if any.
    /// Whether a stall of `task`'s next attempt may move it (I-075 S2): a
    /// stronger tier is declared and the task has not moved for a stall yet.
    ///
    /// WHY: with nowhere to go, ending the attempt would fail a task that
    /// may still finish on its own model.
    fn stall_may_move(&self, task: &Task) -> bool {
        let route = self.context_route(task.id);
        if route
            .as_ref()
            .is_some_and(|route| route.reason.starts_with("stalled on "))
        {
            return false;
        }
        let current = route
            .map(|route| route.profile)
            .or_else(|| self.model_profile(task).map(str::to_owned))
            .or_else(|| task.agent_profile.clone())
            .unwrap_or_else(|| "default".to_owned());
        stronger_tier(self.profiles(), &current).is_some()
    }

    fn context_route(&self, task: TaskId) -> Option<StoredRoute> {
        self.context_routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&task)
            .cloned()
    }
}

/// The tier a stalled attempt on profile `current` continues on (I-075 S2):
/// the next declared tier above it, or the strongest declared tier when
/// `current` is no tier; `None` when there is none.
fn stronger_tier(profiles: &HashMap<String, AgentProfile>, current: &str) -> Option<String> {
    const TIERS: [&str; 3] = ["fast", "balanced", "powerful"];
    let declared = |tier: &&&str| profiles.contains_key(**tier);
    match TIERS.iter().position(|tier| *tier == current) {
        Some(at) => TIERS[at + 1..].iter().find(declared),
        None => TIERS.iter().rev().find(declared),
    }
    .map(|tier| (*tier).to_owned())
}

/// The declared profile with the smallest context window above `window`
/// (by name among equals), and that window (I-053 S2).
fn larger_window(profiles: &HashMap<String, AgentProfile>, window: u64) -> Option<(String, u64)> {
    profiles
        .iter()
        .filter_map(|(name, profile)| {
            profile
                .context_window
                .filter(|larger| *larger > window)
                .map(|larger| (larger, name.clone()))
        })
        .min()
        .map(|(larger, name)| (name, larger))
}

/// Distinct unordered target pairs among `edges`; an edge from a target to
/// itself couples nothing.
fn coupled_pairs(edges: &[CallEdge]) -> usize {
    edges
        .iter()
        .filter(|edge| edge.caller != edge.callee)
        .map(|edge| {
            let (a, b) = (edge.caller.as_str(), edge.callee.as_str());
            if a < b { (a, b) } else { (b, a) }
        })
        .collect::<BTreeSet<_>>()
        .len()
}

/// The profile a Tester step runs on when `agents.toml` declares it.
pub const TESTER_PROFILE: &str = "tester";

/// The profile the Planner (the policy gateway) asks on when declared.
pub const PLANNER_PROFILE: &str = "planner";

/// The provider of the offline model a fresh daemon starts on.
const OFFLINE_PROVIDER: &str = "mock";

/// Whether `task` is a Tester step: every file it may write is a Tester's
/// test file (I-052 S2).
fn is_tester_step(task: &Task) -> bool {
    let writable = task.writable_paths();
    !writable.is_empty()
        && writable
            .iter()
            .all(|path| koteli_core::task_policy::is_tester_target(&path.to_string_lossy()))
}

/// `task`'s relative targets as `/`-separated paths, as the code graph,
/// memory, and world key files.
fn relative_targets(task: &Task) -> Vec<String> {
    task.target_paths()
        .iter()
        .filter(|path| path.is_relative())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::authority::Role;
    use koteli_core::event::EventBus;
    use koteli_core::runtime::Runtime;
    use koteli_core::scheduler::Scheduler;
    use koteli_core::task_policy::ExecutionMode;
    use koteli_infrastructure::model::OfflineBackend;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_infrastructure::validation::BaselineValidationPipeline;
    use koteli_infrastructure::workflow::TransactionalWorkflowDriver;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, TaskBudget, TaskState, ToolPermissions,
    };
    use tokio::sync::RwLock;

    use super::*;

    fn task(paths: &[&str]) -> Task {
        Task {
            id: TaskId::new(),
            description: "refactor code".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: paths
                .iter()
                .map(|path| ContextRef {
                    kind: ContextKind::File,
                    id: (*path).to_string(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    /// Reaches a human only for the tasks it names; never asks anything.
    struct ReachesOnly(Vec<TaskId>);

    #[async_trait::async_trait]
    impl HumanAsker for ReachesOnly {
        fn can_ask(&self, task: &Task) -> bool {
            self.0.contains(&task.id)
        }

        async fn ask(
            &self,
            _task: &Task,
            _question: &str,
        ) -> koteli_core::human_question::HumanReply {
            koteli_core::human_question::HumanReply::Unanswered
        }
    }

    #[tokio::test]
    async fn ask_human_is_offered_only_with_a_human_to_ask_and_counts_across_attempts() {
        use koteli_core::tool::Tool;

        let reachable = task(&["src/a.rs"]);
        let unreachable = task(&["src/b.rs"]);
        let without_asker = factory(Arc::new(InMemoryRepository::new()), HashMap::new());
        assert!(without_asker.ask_human_tool(&reachable).is_none());

        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            HashMap::new(),
        )
        .with_asker(Arc::new(ReachesOnly(vec![reachable.id])));
        assert!(factory.ask_human_tool(&unreachable).is_none());

        let first = factory.ask_human_tool(&reachable).expect("offered");
        let retry = factory.ask_human_tool(&reachable).expect("offered again");
        let ask = serde_json::json!({"question": "which?"});
        for tool in [&first, &retry] {
            assert!(matches!(
                tool.call(ask.clone()).await,
                koteli_core::tool::ToolResult::Text(_)
            ));
        }
        assert!(
            matches!(
                retry.call(ask).await,
                koteli_core::tool::ToolResult::Error(ref refused) if refused.contains("already asked")
            ),
            "the retry shares the first attempt's count"
        );
    }

    fn authority_of(task: &Task) -> Authority {
        let plan = execution_plan::compile(task, &Coupling::unknown());
        Authority::compile(task, &plan, AgentId::new())
    }

    fn factory(
        repository: Arc<dyn Repository>,
        profiles: HashMap<String, AgentProfile>,
    ) -> Arc<ApplicationBehaviorFactory> {
        Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            profiles,
        ))
    }

    fn runtime_for(
        behavior_factory: Arc<ApplicationBehaviorFactory>,
        repository: Arc<dyn Repository>,
    ) -> Runtime {
        let event_bus = Arc::new(EventBus::new());
        let scheduler = Arc::new(RwLock::new(Scheduler::new(1)));
        let workflow = Arc::new(TransactionalWorkflowDriver::new(
            repository,
            Arc::new(BaselineValidationPipeline),
        ));
        Runtime::new(event_bus, scheduler, workflow, behavior_factory)
    }

    #[tokio::test]
    async fn one_writable_file_routes_to_a_validated_code_worker() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let factory = factory(repository, HashMap::new());

        let behavior = factory
            .create_application_behavior(&task(&["src/lib.rs"]), AgentId::new())
            .await;

        assert!(behavior.is_ok());
    }

    #[tokio::test]
    async fn write_only_task_builds_without_reading_its_target() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let factory = factory(repository, HashMap::new());
        let mut write_only = task(&["src/generated.rs"]);
        write_only.tool_permissions.read = false;

        let behavior = factory
            .create_application_behavior(&write_only, AgentId::new())
            .await;

        assert!(behavior.is_ok());
    }

    #[tokio::test]
    async fn distinct_writable_files_require_and_use_the_installed_runtime() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let factory = factory(repository.clone(), HashMap::new());
        // WHY no crate root among them: a new module would join it.
        let multi_file_task = task(&["src/api.rs", "src/config.rs"]);

        let error = match factory
            .create_application_behavior(&multi_file_task, AgentId::new())
            .await
        {
            Ok(_) => panic!("multi-file behavior unexpectedly built without a runtime"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            ApplicationBehaviorCreationError::RuntimeNotInstalled
        ));

        let runtime = runtime_for(factory.clone(), repository);
        factory.install_runtime(runtime.handle()).unwrap();

        assert!(
            factory
                .create_application_behavior(&multi_file_task, AgentId::new())
                .await
                .is_ok()
        );
        assert!(matches!(
            factory.install_runtime(runtime.handle()),
            Err(RuntimeInstallError::AlreadyInstalled)
        ));
    }

    #[tokio::test]
    async fn an_attempt_records_its_complexity_with_dependents_from_the_code_graph() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        for (path, contents) in [
            ("src/lib.rs", "mod x;\nmod y;\nmod z;\n"),
            ("src/x.rs", "pub fn go() {}\n"),
            ("src/y.rs", "use crate::x::go;\npub fn run() { go(); }\n"),
            ("src/z.rs", "use crate::x::go;\npub fn walk() { go(); }\n"),
        ] {
            std::fs::write(root.path().join(path), contents).unwrap();
        }
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(graph);

        let changed = task(&["src/x.rs"]);
        factory
            .create_application_behavior(&changed, AgentId::new())
            .await
            .unwrap();

        let complexity = factory
            .plans
            .get(changed.id)
            .and_then(|plan| plan.complexity)
            .expect("the attempt's plan carries its complexity");
        let dependents = complexity
            .factors
            .iter()
            .find(|factor| factor.name == "dependents")
            .map(|factor| factor.measured);
        assert_eq!(dependents, Some(2), "{complexity:?}");
        assert_eq!(
            complexity.tier,
            koteli_core::task_complexity::ModelTier::Fast
        );
    }

    #[tokio::test]
    async fn a_retry_is_scored_by_what_its_rejected_attempt_changed() {
        use koteli_core::rejected_change::{RejectedChanges, WrittenFile};

        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );
        let retried = task(&["src/x.rs"]);
        let factors = |factory: &ApplicationBehaviorFactory| -> Vec<String> {
            factory
                .plans
                .get(retried.id)
                .and_then(|plan| plan.complexity)
                .map(|complexity| complexity.factors.iter().map(ToString::to_string).collect())
                .unwrap_or_default()
        };
        factory
            .create_application_behavior(&retried, AgentId::new())
            .await
            .unwrap();
        assert!(
            !factors(&factory)
                .iter()
                .any(|factor| factor.starts_with("lines changed")),
            "a first attempt: {:?}",
            factors(&factory)
        );

        // The attempt wrote 200 new lines and removed its only public item.
        let written: String = (0..200).map(|n| format!("// line {n}\n")).collect();
        factory.plans.rejected(
            retried.id,
            &[WrittenFile {
                path: "src/x.rs".into(),
                before: Some(b"pub fn go() {}\n".to_vec()),
                after: Some(written.into_bytes()),
            }],
        );
        factory
            .create_application_behavior(&retried, AgentId::new())
            .await
            .unwrap();

        let factors = factors(&factory);
        assert!(
            factors.contains(&"lines changed 201 (+0.02)".to_owned())
                && factors.contains(&"public API break 1 (+0.12)".to_owned()),
            "{factors:?}"
        );
    }

    #[test]
    fn coupled_pairs_count_each_target_pair_once() {
        let edge = |caller: &str, callee: &str| CallEdge {
            caller: caller.into(),
            callee: callee.into(),
        };
        let edges = [
            edge("src/a.rs", "src/b.rs"),
            edge("src/b.rs", "src/a.rs"),
            edge("src/a.rs", "src/a.rs"),
            edge("src/a.rs", "src/c.rs"),
        ];

        assert_eq!(coupled_pairs(&edges), 2);
    }

    #[test]
    fn a_stalled_attempt_moves_one_declared_tier_up_or_to_the_strongest() {
        let declared = |names: &[&str]| -> HashMap<String, AgentProfile> {
            names
                .iter()
                .map(|name| ((*name).to_owned(), openai_profile(name, "", None)))
                .collect()
        };
        let all = declared(&["fast", "balanced", "powerful", "default"]);
        assert_eq!(stronger_tier(&all, "fast").as_deref(), Some("balanced"));
        assert_eq!(stronger_tier(&all, "balanced").as_deref(), Some("powerful"));
        assert_eq!(stronger_tier(&all, "powerful"), None);
        assert_eq!(stronger_tier(&all, "default").as_deref(), Some("powerful"));
        let gap = declared(&["fast", "powerful"]);
        assert_eq!(
            stronger_tier(&gap, "fast").as_deref(),
            Some("powerful"),
            "an undeclared tier is skipped"
        );
        assert_eq!(stronger_tier(&declared(&["default"]), "default"), None);
    }

    #[test]
    fn the_next_larger_context_window_is_the_smallest_above() {
        let profile = |window: Option<u64>| openai_profile("p", "", window);
        let profiles: HashMap<String, AgentProfile> = [
            ("small".to_owned(), profile(Some(8_000))),
            ("big".to_owned(), profile(Some(200_000))),
            ("mid".to_owned(), profile(Some(32_000))),
            ("unknown".to_owned(), profile(None)),
        ]
        .into();

        assert_eq!(
            larger_window(&profiles, 8_000),
            Some(("mid".to_owned(), 32_000))
        );
        assert_eq!(
            larger_window(&profiles, 32_000),
            Some(("big".to_owned(), 200_000))
        );
        assert_eq!(larger_window(&profiles, 200_000), None);
    }

    #[test]
    fn a_tester_step_is_one_that_writes_only_tester_files() {
        assert!(is_tester_step(&task(&["tests/koteli_01a2b3c4.rs"])));
        assert!(!is_tester_step(&task(&[
            "tests/koteli_01a2b3c4.rs",
            "src/lib.rs"
        ])));
        assert!(!is_tester_step(&task(&["tests/parse.rs"])));
    }

    #[tokio::test]
    async fn coupled_targets_share_a_plan_step_and_independent_ones_get_their_own() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        for (path, contents) in [
            ("src/lib.rs", "pub fn run() { parser::parse(); }\n"),
            ("src/parser.rs", "pub fn parse() {}\n"),
            ("src/util.rs", "pub fn count() {}\n"),
        ] {
            std::fs::write(root.path().join(path), contents).unwrap();
        }
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();
        // WHY no runtime installed: only a coordinator needs one, so a build
        // that succeeds without it ran on a worker.
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(graph);

        // WHY two ordered steps: lib.rs calls parser.rs, so parser.rs changes
        // first and lib.rs waits for it (I-051 S4b); a coordinator needs a
        // runtime, which this factory lacks.
        let coupled = task(&["src/lib.rs", "src/parser.rs"]);
        let (plan, _, _) = factory.execution_plan(&coupled).await;
        assert_eq!(plan.decision.mode, ExecutionMode::SmallMultiAgent);
        assert_eq!(plan.runs_as(), ExecutionShape::Coordinator);
        let ordered: Vec<(Vec<&str>, Vec<usize>)> = plan
            .steps
            .iter()
            .map(|step| {
                (
                    step.writes.iter().map(String::as_str).collect(),
                    step.after.clone(),
                )
            })
            .collect();
        assert_eq!(
            ordered,
            vec![
                (vec!["src/parser.rs"], vec![]),
                (vec!["src/lib.rs"], vec![0])
            ]
        );
        assert!(matches!(
            factory
                .create_application_behavior(&coupled, AgentId::new())
                .await,
            Err(ApplicationBehaviorCreationError::RuntimeNotInstalled)
        ));

        let mixed = task(&["src/util.rs", "src/parser.rs", "src/lib.rs"]);
        let (plan, _, _) = factory.execution_plan(&mixed).await;
        assert_eq!(plan.decision.mode, ExecutionMode::SmallMultiAgent);
        assert!(plan.decision.unresolved.is_empty());
        let steps: Vec<Vec<&str>> = plan
            .steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            steps,
            vec![
                vec!["src/parser.rs"],
                vec!["src/lib.rs"],
                vec!["src/util.rs"]
            ]
        );
        assert!(matches!(
            factory
                .create_application_behavior(&mixed, AgentId::new())
                .await,
            Err(ApplicationBehaviorCreationError::RuntimeNotInstalled)
        ));
    }

    #[tokio::test]
    async fn rust_targets_that_use_each_others_types_are_ordered_by_what_they_use() {
        // The live failure: a fresh graph sees no calls between these files,
        // so they were split, and a new operator could not compile in any
        // one of the three workers. Since I-051 S4b they run in the order
        // they use each other, each step building on the last's change.
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let files = [
            ("src/lexer.rs", "pub enum Token { Plus }\n"),
            (
                "src/parser.rs",
                "use crate::lexer::Token;\npub enum Op { Add }\npub fn parse(_: &[Token]) -> Op { Op::Add }\n",
            ),
            (
                "src/eval.rs",
                "use crate::parser::{Expr, Op};\npub fn eval(op: Op) -> i64 { match op { Op::Add => 1 } }\n",
            ),
            ("src/util.rs", "pub fn count() -> usize { 0 }\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            std::fs::write(root.path().join(path), contents).unwrap();
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(graph);

        let task = task(&[
            "src/lexer.rs",
            "src/parser.rs",
            "src/eval.rs",
            "src/util.rs",
        ]);
        let (plan, _, references) = factory.execution_plan(&task).await;

        let steps: Vec<(Vec<&str>, Vec<usize>)> = plan
            .steps
            .iter()
            .map(|step| {
                (
                    step.writes.iter().map(String::as_str).collect(),
                    step.after.clone(),
                )
            })
            .collect();
        assert_eq!(
            steps,
            vec![
                (vec!["src/lexer.rs"], vec![]),
                (vec!["src/parser.rs"], vec![0]),
                (vec!["src/eval.rs"], vec![0, 1]),
                (vec!["src/util.rs"], vec![]),
            ],
            "{references:?}"
        );
    }

    #[tokio::test]
    async fn a_retry_after_failed_validation_runs_on_one_worker_and_asks_no_gateway() {
        use super::super::policy_gateway::tests::ScriptedBackend;

        let repository = Arc::new(InMemoryRepository::new());
        for path in ["docs/a.md", "docs/b.md"] {
            repository
                .write_file(Path::new(path), b"independent\n")
                .await
                .unwrap();
        }
        // An unusable answer leaves the rules' split in place.
        let gateway = Arc::new(ScriptedBackend::answering("not json"));
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            gateway.clone(),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );
        let mut docs = task(&["docs/a.md", "docs/b.md"]);
        docs.budget.max_tokens = 64_000;
        let (first, _, _) = factory.execution_plan(&docs).await;
        assert_eq!(first.runs_as(), ExecutionShape::Coordinator);
        let asked = gateway.seen.lock().unwrap().len();

        docs.retry_feedback =
            vec!["Your previous attempt failed validation:\n- Tests: failed".into()];
        let (retry, outcome, _) = factory.execution_plan(&docs).await;

        assert_eq!(retry.runs_as(), ExecutionShape::Worker);
        assert_eq!(retry.steps.len(), 1);
        assert_eq!(retry.steps[0].writes, ["docs/a.md", "docs/b.md"]);
        assert!(matches!(outcome, GatewayOutcome::NotAsked));
        assert_eq!(gateway.seen.lock().unwrap().len(), asked, "no gateway call");
    }

    #[tokio::test]
    async fn rust_paths_through_another_workspace_crate_keep_its_files_in_one_step() {
        let files = [
            (
                "crates/model/Cargo.toml",
                "[package]\nname = \"demo-model\"\nversion = \"0.1.0\"\n",
            ),
            ("crates/model/src/lib.rs", "pub mod shape;\n"),
            ("crates/model/src/shape.rs", "pub enum Shape { Circle }\n"),
            (
                "crates/render/Cargo.toml",
                "[package]\nname = \"demo-render\"\n\n[lib]\nname = \"render\"\n",
            ),
            (
                "crates/render/src/lib.rs",
                "use demo_model::shape::Shape;\npub fn draw(_: Shape) {}\n",
            ),
            ("crates/cli/Cargo.toml", "[package]\nname = \"demo-cli\"\n"),
            ("crates/cli/src/lib.rs", "pub fn run() {}\n"),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        let task = task(&[
            "crates/model/src/shape.rs",
            "crates/render/src/lib.rs",
            "crates/cli/src/lib.rs",
        ]);
        let (plan, _, references) = factory.execution_plan(&task).await;

        let steps: Vec<Vec<&str>> = plan
            .steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect();
        let step_of = |path: &str| steps.iter().position(|step| step.contains(&path));
        assert_eq!(
            step_of("crates/render/src/lib.rs"),
            step_of("crates/model/src/shape.rs"),
            "{steps:?} {references:?}"
        );
        assert_ne!(
            step_of("crates/cli/src/lib.rs"),
            step_of("crates/render/src/lib.rs"),
            "an unrelated crate keeps its own step: {steps:?}"
        );
        assert_eq!(crate_name("[workspace]\nmembers = []\n"), None);
        assert_eq!(
            crate_name("[package]\nname = \"demo-render\"\n[lib]\nname = \"render\"\n").as_deref(),
            Some("render")
        );
    }

    #[tokio::test]
    async fn a_crate_renamed_in_a_dependents_manifest_couples_only_there() {
        let files = [
            (
                "crates/model/Cargo.toml",
                "[package]\nname = \"demo-model\"\nversion = \"0.1.0\"\n",
            ),
            ("crates/model/src/lib.rs", "pub mod shape;\n"),
            ("crates/model/src/shape.rs", "pub enum Shape { Circle }\n"),
            (
                "crates/render/Cargo.toml",
                "[package]\nname = \"demo-render\"\n\n[dependencies]\ngeo = { package = \"demo-model\", path = \"../model\" }\n",
            ),
            (
                "crates/render/src/lib.rs",
                "use geo::shape::Shape;\npub fn draw(_: Shape) {}\n",
            ),
            ("crates/cli/Cargo.toml", "[package]\nname = \"demo-cli\"\n"),
            (
                "crates/cli/src/lib.rs",
                "pub fn run() { geo::shape::x(); }\n",
            ),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        let task = task(&[
            "crates/model/src/shape.rs",
            "crates/render/src/lib.rs",
            "crates/cli/src/lib.rs",
        ]);
        let (plan, _, references) = factory.execution_plan(&task).await;

        let steps: Vec<Vec<&str>> = plan
            .steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect();
        let step_of = |path: &str| steps.iter().position(|step| step.contains(&path));
        assert_eq!(
            step_of("crates/render/src/lib.rs"),
            step_of("crates/model/src/shape.rs"),
            "{steps:?} {references:?}"
        );
        assert_ne!(
            step_of("crates/cli/src/lib.rs"),
            step_of("crates/model/src/shape.rs"),
            "`geo` is no name in the crate that did not rename it: {steps:?}"
        );
    }

    #[tokio::test]
    async fn a_name_a_crate_root_re_exports_couples_to_the_module_declaring_it() {
        let files = [
            ("crates/proto/Cargo.toml", "[package]\nname = \"proto\"\n"),
            (
                "crates/proto/src/lib.rs",
                "mod agent;\nmod status;\nmod task;\npub use agent::*;\npub use status::Health as State;\npub use task::*;\n",
            ),
            ("crates/proto/src/task.rs", "pub struct TaskUsage;\n"),
            ("crates/proto/src/agent.rs", "pub struct Agent;\n"),
            ("crates/proto/src/status.rs", "pub enum Health { Up }\n"),
            ("crates/app/Cargo.toml", "[package]\nname = \"app\"\n"),
            (
                "crates/app/src/lib.rs",
                "use proto::{State, TaskUsage};\npub fn run(_: TaskUsage, _: State) {}\n",
            ),
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        let task = task(&[
            "crates/proto/src/task.rs",
            "crates/proto/src/agent.rs",
            "crates/proto/src/status.rs",
            "crates/app/src/lib.rs",
        ]);
        let (plan, _, references) = factory.execution_plan(&task).await;

        let steps: Vec<Vec<&str>> = plan
            .steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect();
        let step_of = |path: &str| steps.iter().position(|step| step.contains(&path));
        assert_eq!(
            step_of("crates/app/src/lib.rs"),
            step_of("crates/proto/src/task.rs"),
            "{steps:?} {references:?}"
        );
        assert_eq!(
            step_of("crates/app/src/lib.rs"),
            step_of("crates/proto/src/status.rs"),
            "{steps:?}"
        );
        assert_ne!(
            step_of("crates/proto/src/agent.rs"),
            step_of("crates/app/src/lib.rs"),
            "a glob module that does not declare the names keeps its own step: {steps:?}"
        );
    }

    #[test]
    fn renamed_dependencies_come_from_every_dependency_table_and_the_workspace() {
        let workspace: toml::Table = toml::from_str(
            "[workspace.dependencies]\nshared-model = { package = \"demo-model\", path = \"crates/model\" }\nserde = \"1\"\n",
        )
        .unwrap();
        let manifest: toml::Table = toml::from_str(
            r#"
[package]
name = "demo-render"

[dependencies]
geo = { package = "demo-model", path = "../model" }
serde = { workspace = true }
plain = { path = "../plain" }
shared-model = { workspace = true }

[dev-dependencies]
fixtures = { package = "demo-fixtures", path = "../fixtures" }

[build-dependencies.gen]
package = "demo-gen"
path = "../gen"

[target.'cfg(unix)'.dependencies]
sys = { package = "demo-sys", path = "../sys" }
"#,
        )
        .unwrap();

        let mut renames = renamed_dependencies(&manifest, Some(&workspace));
        renames.sort();

        let expected: Vec<(String, String)> = [
            ("fixtures", "demo-fixtures"),
            ("gen", "demo-gen"),
            ("geo", "demo-model"),
            ("shared_model", "demo-model"),
            ("sys", "demo-sys"),
        ]
        .iter()
        .map(|(alias, package)| ((*alias).into(), (*package).into()))
        .collect();
        assert_eq!(renames, expected);
        assert_eq!(
            renamed_dependencies(&manifest, None).len(),
            4,
            "an inherited rename needs the root manifest"
        );
        assert_eq!(package_name(&manifest), Some("demo-render"));
    }

    #[tokio::test]
    async fn go_packages_and_c_includes_keep_their_files_in_one_step() {
        let files = [
            (
                "cmd/tool/main.go",
                "package main\n\nimport \"example.com/m/internal/parser\"\n\nfunc main() { parser.Parse() }\n",
            ),
            (
                "internal/parser/parse.go",
                "package parser\n\nfunc Parse() { lex() }\n",
            ),
            (
                "internal/parser/lex.go",
                "package parser\n\nfunc lex() {}\n",
            ),
            (
                "src/net/socket.c",
                "#include \"socket.h\"\nint open_socket(void) { return 0; }\n",
            ),
            ("src/net/socket.h", "int open_socket(void);\n"),
            ("tools/report.go", "package tools\n\nfunc Report() {}\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        let task = task(&files.map(|(path, _)| path));
        let (plan, _, references) = factory.execution_plan(&task).await;

        let steps: Vec<Vec<&str>> = plan
            .steps
            .iter()
            .map(|step| step.writes.iter().map(String::as_str).collect())
            .collect();
        let step_of = |path: &str| steps.iter().position(|step| step.contains(&path));
        assert_eq!(
            step_of("cmd/tool/main.go"),
            step_of("internal/parser/parse.go"),
            "{steps:?} {references:?}"
        );
        assert_eq!(
            step_of("internal/parser/parse.go"),
            step_of("internal/parser/lex.go"),
            "{steps:?}"
        );
        assert_eq!(
            step_of("src/net/socket.c"),
            step_of("src/net/socket.h"),
            "{steps:?}"
        );
        assert_ne!(
            step_of("tools/report.go"),
            step_of("cmd/tool/main.go"),
            "an unrelated package keeps its own step: {steps:?}"
        );
    }

    #[tokio::test]
    async fn jvm_packages_and_ruby_requires_keep_their_files_in_one_step() {
        let files = [
            (
                "src/main/java/com/acme/cli/Main.java",
                "package com.acme.cli;\n\nimport com.acme.ast.Node;\n\nclass Main {}\n",
            ),
            (
                "src/main/kotlin/com/acme/ast/Node.kt",
                "package com.acme.ast\n\nclass Node\n",
            ),
            (
                "src/main/java/com/acme/parser/Lexer.java",
                "package com.acme.parser;\n\nclass Lexer {}\n",
            ),
            (
                "src/main/java/com/acme/parser/Parser.java",
                "package com.acme.parser;\n\nclass Parser { Lexer lexer; }\n",
            ),
            (
                "lib/shop/cart.rb",
                "require_relative 'price'\nclass Cart; end\n",
            ),
            ("lib/shop/price.rb", "class Price; end\n"),
            ("lib/report.rb", "class Report; end\n"),
        ];
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in files {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        let paths = files.map(|(path, _)| path);
        let whole = task(&paths);
        let (plan, _, references) = factory.execution_plan(&whole).await;
        // WHY per area: the whole task's four steps span `src` and `lib`, so
        // it runs one Domain Lead per area (I-052 S4); each area's own plan
        // keeps the grouping this test is about.
        assert!(
            plan.decision
                .reasons
                .contains(&koteli_core::task_policy::PolicyReason::DomainLeads(2)),
            "{:?}",
            plan.decision.reasons
        );
        let mut steps: Vec<Vec<String>> = Vec::new();
        for area in ["src/", "lib/"] {
            let part: Vec<&str> = paths
                .iter()
                .copied()
                .filter(|path| path.starts_with(area))
                .collect();
            let (area_plan, _, _) = factory.execution_plan(&task(&part)).await;
            steps.extend(area_plan.steps.into_iter().map(|step| step.writes));
        }
        let step_of = |path: &str| {
            steps
                .iter()
                .position(|step| step.iter().any(|write| write == path))
        };
        assert_eq!(
            step_of("src/main/java/com/acme/cli/Main.java"),
            step_of("src/main/kotlin/com/acme/ast/Node.kt"),
            "{steps:?} {references:?}"
        );
        assert_eq!(
            step_of("src/main/java/com/acme/parser/Lexer.java"),
            step_of("src/main/java/com/acme/parser/Parser.java"),
            "{steps:?}"
        );
        assert_ne!(
            step_of("src/main/java/com/acme/parser/Lexer.java"),
            step_of("src/main/java/com/acme/cli/Main.java"),
            "a package nothing imports keeps its own step: {steps:?}"
        );
        assert_eq!(
            step_of("lib/shop/cart.rb"),
            step_of("lib/shop/price.rb"),
            "{steps:?}"
        );
        assert_ne!(
            step_of("lib/report.rb"),
            step_of("lib/shop/cart.rb"),
            "{steps:?}"
        );
    }

    /// A `planner` profile on `provider`, as `agents.toml` declares it or as
    /// the daemon's model fills it in.
    fn planner_on(provider: &str) -> HashMap<String, AgentProfile> {
        let mut planner = openai_profile(PLANNER_PROFILE, "", None);
        planner.provider = provider.into();
        HashMap::from([(PLANNER_PROFILE.to_owned(), planner)])
    }

    /// I-084 R1: the seeded `[agent.planner]` names no provider and takes
    /// the daemon's startup model; on a daemon started on `mock` while the
    /// turn picked a real model, the split question went to the offline
    /// model, which answers in prose, and the coupling stayed unknown.
    #[tokio::test]
    async fn a_planner_on_the_offline_model_leaves_the_gateway_to_the_tasks_model() {
        use super::super::policy_gateway::tests::{GROUPED, ScriptedBackend};

        // WHY the scripted model as the default: a task that names no
        // profile or model runs on it, so it stands for the task's model.
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(ScriptedBackend::answering(GROUPED)),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            planner_on("mock"),
        );

        let (plan, gateway, _) = factory
            .execution_plan(&task(&["docs/b.md", "docs/a.md"]))
            .await;

        assert!(matches!(gateway, GatewayOutcome::Answered(..)), "{gateway}");
        assert_eq!(plan.steps.len(), 1);
    }

    #[test]
    fn the_planner_answers_the_gateway_only_on_a_real_model() {
        let profile = |profiles| {
            ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(OfflineBackend),
                Arc::new(InMemoryRepository::new()),
                "offline".into(),
                "mock".into(),
                None,
                None,
                profiles,
            )
            .gateway_profile()
        };

        assert_eq!(profile(planner_on("openai")), Some(PLANNER_PROFILE));
        assert_eq!(profile(planner_on("lm-studio")), Some(PLANNER_PROFILE));
        assert_eq!(profile(planner_on("mock")), None);
        // I-088 S1: the seeded planner on a daemon with no model.
        assert_eq!(profile(planner_on("")), None);
        assert_eq!(profile(HashMap::new()), None);
    }

    #[tokio::test]
    async fn the_gateway_groups_targets_the_code_graph_cannot_couple() {
        use super::super::policy_gateway::tests::{GROUPED, ScriptedBackend};
        use koteli_core::task_policy::PolicyReason;

        let docs = task(&["docs/b.md", "docs/a.md"]);
        for (backend, grouped) in [
            (
                Arc::new(ScriptedBackend::answering(GROUPED)) as Arc<dyn SamplingBackend>,
                true,
            ),
            (Arc::new(OfflineBackend), false),
        ] {
            let factory = ApplicationBehaviorFactory::with_profiles_and_context(
                backend,
                Arc::new(InMemoryRepository::new()),
                "offline".into(),
                "mock".into(),
                None,
                None,
                HashMap::new(),
            );

            let (plan, gateway, _) = factory.execution_plan(&docs).await;

            if grouped {
                assert!(matches!(gateway, GatewayOutcome::Answered(..)));
                assert_eq!(plan.decision.mode, ExecutionMode::Single);
                assert_eq!(
                    plan.decision.reasons,
                    vec![
                        PolicyReason::AllTargetsCoupled,
                        PolicyReason::GatewayGrouped
                    ]
                );
                assert!(plan.decision.unresolved.is_empty());
                assert_eq!(plan.steps.len(), 1);
                // WHY no runtime: a build that succeeds without one ran on
                // a worker.
                assert!(
                    factory
                        .create_application_behavior(&docs, AgentId::new())
                        .await
                        .is_ok()
                );
            } else {
                // The offline model answers in prose, so the question stays
                // open and each target keeps its own step.
                assert!(
                    gateway.to_string().starts_with("failed: malformed answer"),
                    "{gateway}"
                );
                assert_eq!(plan.decision.mode, ExecutionMode::SmallMultiAgent);
                assert!(!plan.decision.unresolved.is_empty());
                assert_eq!(plan.steps.len(), 2);
            }
        }
    }

    #[test]
    fn the_gateway_tokens_come_out_of_the_task_budget() {
        let mut docs = task(&["docs/a.md"]);
        docs.budget.max_tokens = 10_000;

        assert_eq!(charged(&docs, 1_500).unwrap().budget.max_tokens, 8_500);
        assert_eq!(charged(&docs, 0).unwrap().budget.max_tokens, 10_000);
        assert!(matches!(
            charged(&docs, 10_000),
            Err(ApplicationBehaviorCreationError::SpentBudget {
                gateway: 10_000,
                budget: 10_000
            })
        ));
    }

    #[test]
    fn a_resumed_attempt_gets_what_its_interrupted_run_left() {
        assert_eq!(resumed_budget(10_000, 3_000), 7_000);
        assert_eq!(resumed_budget(2_000, 9_000), 0, "nothing left to resume on");
    }

    /// I-083 S3, the user's choice A: each attempt gets the whole token
    /// budget, whatever earlier attempts and reviews spent; a greenfield
    /// attempt on a real model spent 158 544 of 200 000 and its retry was
    /// refused. The dollar budget still counts every attempt.
    #[tokio::test]
    async fn a_retry_gets_the_whole_token_budget_again() {
        let factory = factory(Arc::new(InMemoryRepository::new()), HashMap::new());
        for (spent, review) in [(20_000, 0), (12_000, 0), (25_000, 0), (0, 1_500)] {
            let mut docs = task(&["docs/a.md"]);
            docs.budget.max_tokens = 20_000;
            let first = Arc::new(TokenMeter::default());
            factory.spend.record(docs.id, first.clone(), 0);
            first.record_spent(spent);
            if review > 0 {
                factory.reviews().add(docs.id, review);
            }

            let retry =
                BehaviorFactory::create_behavior(factory.as_ref(), &docs, AgentId::new()).await;

            assert!(
                retry.is_ok(),
                "after {spent} spent and {review} reviewed, the retry is built: {:?}",
                retry.err().map(|error| error.to_string())
            );
            assert_eq!(
                factory.spend.attempts_used(docs.id),
                spent,
                "earlier spend is still recorded"
            );
        }
    }

    #[tokio::test]
    async fn a_task_whose_gateway_spent_its_budget_is_not_built() {
        use super::super::policy_gateway::tests::{GROUPED, ScriptedBackend};

        let mut docs = task(&["docs/b.md", "docs/a.md"]);
        for (max_tokens, built) in [(1_000, false), (32_000, true)] {
            docs.budget.max_tokens = max_tokens;
            let factory = ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(ScriptedBackend {
                    tokens: 1_000,
                    ..ScriptedBackend::answering(GROUPED)
                }),
                Arc::new(InMemoryRepository::new()),
                "offline".into(),
                "mock".into(),
                None,
                None,
                HashMap::new(),
            );

            let result = factory
                .create_application_behavior(&docs, AgentId::new())
                .await;

            assert_eq!(result.is_ok(), built, "budget {max_tokens}");
            if !built {
                assert_eq!(
                    result.err().unwrap().to_string(),
                    "the policy gateway spent the task's token budget (1000 of 1000 tokens)"
                );
            }
            let plan = factory.plans().take(docs.id).expect("the plan is recorded");
            assert_eq!(plan.gateway_tokens, 1_000);
        }
    }

    #[tokio::test]
    async fn an_attempt_records_the_gateway_call_its_provider_reported() {
        use super::super::policy_gateway::tests::{GROUPED, ScriptedBackend};

        let mut docs = task(&["docs/b.md", "docs/a.md"]);
        docs.budget.max_tokens = 32_000;
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(ScriptedBackend {
                tokens: 1_000,
                usage: koteli_shared::context::LlmUsage {
                    status: koteli_shared::context::LlmUsageStatus::Exact,
                    input_tokens: Some(900),
                    output_tokens: Some(100),
                    ..Default::default()
                },
                ..ScriptedBackend::answering(GROUPED)
            }),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );
        let agent_id = AgentId::new();
        let behavior = factory
            .create_application_behavior(&docs, agent_id)
            .await
            .unwrap();
        let mut mailbox = koteli_core::message::Mailbox::new(agent_id);

        let _ = behavior
            .execute(&mut mailbox, &koteli_core::event::EventBus::new())
            .await;

        let usage = mailbox.usage().snapshot();
        assert_eq!(usage.gateway_tokens, 1_000);
        let call = usage.gateway_call.expect("the gateway's reported call");
        assert!(!call.model.is_empty());
        assert_eq!((call.input_tokens, call.output_tokens), (900, 100));
    }

    #[tokio::test]
    async fn each_built_attempt_counts_toward_what_its_task_used() {
        use super::super::policy_gateway::tests::{GROUPED, ScriptedBackend};
        use koteli_agents::ChildSpend;

        let mut docs = task(&["docs/b.md", "docs/a.md"]);
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(ScriptedBackend {
                tokens: 1_000,
                ..ScriptedBackend::answering(GROUPED)
            }),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        );

        docs.budget.max_tokens = 1_000;
        assert!(
            factory
                .create_application_behavior(&docs, AgentId::new())
                .await
                .is_err()
        );
        assert_eq!(factory.spend.used(docs.id), None, "a refused attempt");

        docs.budget.max_tokens = 32_000;
        for _ in 0..2 {
            assert!(
                factory
                    .create_application_behavior(&docs, AgentId::new())
                    .await
                    .is_ok()
            );
        }
        assert_eq!(
            factory.spend.used(docs.id),
            Some(2_000),
            "each attempt's gateway question, before any model call"
        );
    }

    #[tokio::test]
    async fn every_behavior_carries_the_authority_its_plan_compiles() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let factory = factory(repository.clone(), HashMap::new());
        let runtime = runtime_for(factory.clone(), repository);
        factory.install_runtime(runtime.handle()).unwrap();
        let grants = |behavior: &dyn AgentBehavior| {
            let authority = behavior
                .authority()
                .expect("the factory attaches authority");
            let grants: Vec<String> = authority.grants.iter().map(ToString::to_string).collect();
            (authority.role, grants)
        };

        let agent = AgentId::new();
        let coordinator = factory
            .create_application_behavior(&task(&["src/a.rs", "src/b.rs"]), agent)
            .await
            .unwrap();
        assert_eq!(coordinator.authority().unwrap().agent, agent);
        assert_eq!(
            grants(coordinator.as_ref()),
            (
                Role::Manager,
                vec![
                    "read:**".to_owned(),
                    "write:src/a.rs".into(),
                    "write:src/b.rs".into(),
                    "network".into(),
                    "spawn:implementer".into(),
                ]
            )
        );

        let worker = factory
            .create_application_behavior(&task(&["src/a.rs"]), AgentId::new())
            .await
            .unwrap();
        assert_eq!(
            grants(worker.as_ref()),
            (
                Role::Implementer,
                vec![
                    "read:**".to_owned(),
                    "write:src/a.rs".into(),
                    "network".into()
                ]
            )
        );
    }

    #[tokio::test]
    async fn coordinator_children_complete_with_a_single_runtime_worker() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        // WHY a writing model: a child that writes no file is refused.
        let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(crate::test_support::WritesWhenPushedBack),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            HashMap::new(),
        ));
        let mut runtime = runtime_for(factory.clone(), repository);
        let runtime_handle = runtime.handle();
        factory.install_runtime(runtime_handle.clone()).unwrap();
        let runtime_task = tokio::spawn(async move { runtime.run().await });
        // WHY no crate root among them: a new module would join it.
        let mut parent = task(&["src/api.rs", "src/config.rs"]);
        // WHY more than the default: each child's share pays for the turn
        // the push-back adds, with the context it sends again.
        parent.budget.max_tokens = 20_000;
        let parent_id = parent.id;

        runtime_handle.submit_task(parent).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if runtime_handle
                    .snapshot()
                    .await
                    .unwrap()
                    .task(parent_id)
                    .is_some_and(|task| task.state == TaskState::Merged)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("single-worker coordinator deadlocked");

        // A retry of the parent would be charged what its children spent.
        let snapshot = runtime_handle.snapshot().await.unwrap();
        let children: Vec<TaskId> = snapshot
            .tasks()
            .values()
            .filter(|task| task.parent == Some(parent_id))
            .map(|task| task.id)
            .collect();
        assert_eq!(children.len(), 2);
        let children_used: u64 = children
            .iter()
            .map(|child| factory.spend.attempts_used(*child))
            .sum();
        let gateway = factory
            .plans()
            .take(parent_id)
            .expect("the parent's plan")
            .gateway_tokens;
        assert_eq!(
            factory.spend.attempts_used(parent_id),
            gateway + children_used,
            "the coordinator's own gateway question and its children"
        );

        runtime_handle.shutdown().await.unwrap();
        runtime_task.await.unwrap();
    }

    /// Plays a directory worker that hands `src/a.rs` to a sub-agent, then
    /// tries to write it itself and writes `src/b.rs`; and the sub-agent,
    /// which writes `src/a.rs`. Keeps every tool result the parent saw.
    #[derive(Default)]
    struct SpawningWorker {
        parent_saw: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl koteli_core::model::SamplingBackend for SpawningWorker {
        async fn think(
            &self,
            conversation: koteli_core::model::Conversation,
        ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
            use koteli_core::model::{MessageRole, Response, ToolCall};

            let call = |name: &str, args: serde_json::Value| ToolCall {
                id: format!("call_{name}_{}", args["path"].as_str().unwrap_or("spawn")),
                name: name.into(),
                args,
            };
            let results: Vec<String> = conversation
                .messages
                .iter()
                .filter(|message| message.role == MessageRole::Tool)
                .map(|message| message.content.clone())
                .collect();
            let parent = conversation
                .tools
                .iter()
                .any(|tool| tool.name == "spawn_subtask");
            let tool_calls = match (parent, results.len()) {
                (true, 0) => vec![call(
                    "spawn_subtask",
                    serde_json::json!({"description": "write a", "targets": ["src/a.rs"]}),
                )],
                (true, 1) => vec![
                    call(
                        "write_file",
                        serde_json::json!({"path": "src/a.rs", "content": "parent\n"}),
                    ),
                    call(
                        "write_file",
                        serde_json::json!({"path": "src/b.rs", "content": "parent\n"}),
                    ),
                ],
                (false, 0) => vec![call(
                    "write_file",
                    serde_json::json!({"path": "src/a.rs", "content": "child\n"}),
                )],
                _ => Vec::new(),
            };
            if parent {
                *self.parent_saw.lock().unwrap() = results;
            }
            Ok(Response {
                content: if tool_calls.is_empty() { "done" } else { "" }.into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 10,
                usage: Default::default(),
                tool_calls,
            })
        }
    }

    #[tokio::test]
    async fn a_directory_worker_hands_a_file_to_a_sub_agent_on_one_runtime_slot() {
        let base = Arc::new(InMemoryRepository::new());
        for path in ["src/a.rs", "src/b.rs"] {
            base.write_file(Path::new(path), b"seed\n").await.unwrap();
        }
        let repository: Arc<dyn Repository> = base;
        let model = Arc::new(SpawningWorker::default());
        let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
            model.clone(),
            repository.clone(),
            "scripted".into(),
            "scripted".into(),
            None,
            Some(32_000),
            HashMap::new(),
        ));
        let mut runtime = runtime_for(factory.clone(), repository.clone());
        let runtime_handle = runtime.handle();
        factory.install_runtime(runtime_handle.clone()).unwrap();
        let runtime_task = tokio::spawn(async move { runtime.run().await });
        let mut parent = task(&["src/"]);
        // WHY more than the default: a worker counts its whole prompt, and
        // the sub-agent gets half of this.
        parent.budget.max_tokens = 100_000;
        let parent_id = parent.id;

        runtime_handle.submit_task(parent).await.unwrap();
        let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let snapshot = runtime_handle.snapshot().await.unwrap();
                if snapshot
                    .task(parent_id)
                    .is_some_and(|task| task.state.is_terminal())
                {
                    break snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("a parent waiting on its sub-agent deadlocked one slot");

        assert_eq!(snapshot.task(parent_id).unwrap().state, TaskState::Merged);
        let children: Vec<_> = snapshot
            .tasks()
            .values()
            .filter(|task| task.parent == Some(parent_id))
            .collect();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].state, TaskState::Merged);
        assert_eq!(
            children[0].writable_paths(),
            vec![std::path::PathBuf::from("src/a.rs")]
        );
        let saw = model.parent_saw.lock().unwrap().clone();
        assert!(saw[0].contains("ended Merged for src/a.rs"), "{saw:?}");
        assert!(
            saw.iter()
                .any(|result| result.contains("Write denied: src/a.rs")),
            "{saw:?}"
        );
        for (path, content) in [("src/a.rs", "child\n"), ("src/b.rs", "parent\n")] {
            assert_eq!(
                repository.read_file(Path::new(path)).await.unwrap(),
                content.as_bytes(),
                "{path}"
            );
        }

        runtime_handle.shutdown().await.unwrap();
        runtime_task.await.unwrap();
    }

    /// Fails a hard check on any change that writes `src/b.rs`, the
    /// parent's own file, when `fails_parent`; passes everything else.
    struct FailsTheParentsFile {
        fails_parent: bool,
    }

    #[async_trait::async_trait]
    impl koteli_core::validation::ValidationPipeline for FailsTheParentsFile {
        async fn validate(
            &self,
            workspace: &koteli_core::validation::WorkspaceView,
            _task: &Task,
            _waits: &koteli_core::message::WaitClock,
        ) -> Result<koteli_core::validation::ValidationReport, koteli_shared::error::SystemError>
        {
            let parents = workspace
                .changes()
                .iter()
                .any(|change| change.path == "src/b.rs");
            // WHY SourcePolicy: a failed compile is retried since I-083 S6,
            // and this test needs the parent to fail at once.
            let result = if self.fails_parent && parents {
                koteli_core::validation::ValidationResult::failed(
                    "SourcePolicy",
                    true,
                    "b: forbidden pattern",
                )
            } else {
                koteli_core::validation::ValidationResult::passed("TypeCheck", true)
            };
            Ok(koteli_core::validation::ValidationReport {
                results: vec![result],
                validated_hashes: workspace.expected_hashes().clone(),
            })
        }
    }

    /// I-012 S2: a directory worker hands `src/a.rs` to a sub-agent that
    /// passes, then writes `src/b.rs`, which fails validation when
    /// `fails_parent`. Returns the parent's end state, the project's two
    /// files, the commits announced, and the sub-task's checks.
    async fn split_task_with_staging(
        fails_parent: bool,
    ) -> (TaskState, [String; 2], usize, Vec<String>) {
        let base = Arc::new(InMemoryRepository::new());
        for path in ["src/a.rs", "src/b.rs"] {
            base.write_file(Path::new(path), b"seed\n").await.unwrap();
        }
        let repository: Arc<dyn Repository> = base;
        let staging = Arc::new(StagingRegistry::default());
        let factory = Arc::new(
            ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(SpawningWorker::default()),
                repository.clone(),
                "scripted".into(),
                "scripted".into(),
                None,
                Some(32_000),
                HashMap::new(),
            )
            .with_staging(staging.clone()),
        );
        let event_bus = Arc::new(EventBus::new());
        let mut events = event_bus.subscribe(koteli_core::event::EventFilter::All);
        let workflow = Arc::new(
            TransactionalWorkflowDriver::new(
                repository.clone(),
                Arc::new(FailsTheParentsFile { fails_parent }),
            )
            .with_staging(staging),
        );
        let mut runtime = Runtime::new(
            event_bus,
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            factory.clone(),
        );
        let runtime_handle = runtime.handle();
        factory.install_runtime(runtime_handle.clone()).unwrap();
        let runtime_task = tokio::spawn(async move { runtime.run().await });
        let mut parent = task(&["src/"]);
        parent.budget.max_tokens = 100_000;
        parent.budget.max_retries = 0;
        let parent_id = parent.id;

        runtime_handle.submit_task(parent).await.unwrap();
        let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let snapshot = runtime_handle.snapshot().await.unwrap();
                if snapshot
                    .task(parent_id)
                    .is_some_and(|task| task.state.is_terminal())
                {
                    break snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the parent ended");
        let child = snapshot
            .tasks()
            .values()
            .find(|task| task.parent == Some(parent_id))
            .expect("one sub-task")
            .clone();
        assert_eq!(child.state, TaskState::Merged);
        let child_checks = snapshot
            .checks(child.id)
            .iter()
            .map(|check| check.check_name.clone())
            .collect();
        let mut files = [String::new(), String::new()];
        for (slot, path) in files.iter_mut().zip(["src/a.rs", "src/b.rs"]) {
            *slot =
                String::from_utf8(repository.read_file(Path::new(path)).await.unwrap()).unwrap();
        }
        let mut commits = 0;
        while let Ok(Ok(event)) =
            tokio::time::timeout(std::time::Duration::from_millis(100), events.recv()).await
        {
            if matches!(event, koteli_shared::event::Event::CommitAccepted { .. }) {
                commits += 1;
            }
        }
        let state = snapshot.task(parent_id).unwrap().state;
        runtime_handle.shutdown().await.unwrap();
        runtime_task.await.unwrap();
        (state, files, commits, child_checks)
    }

    #[tokio::test]
    async fn a_failed_parent_lands_nothing_of_its_staged_sub_task() {
        let (state, files, commits, child_checks) = split_task_with_staging(true).await;

        assert_eq!(state, TaskState::Failed);
        assert_eq!(files, ["seed\n".to_owned(), "seed\n".to_owned()]);
        assert_eq!(commits, 0, "the sub-task announced no commit");
        assert!(
            child_checks.contains(&koteli_core::staging::STAGED_CHECK.to_owned()),
            "{child_checks:?}"
        );
    }

    #[tokio::test]
    async fn a_passing_parent_lands_its_staged_sub_task_in_one_commit() {
        let (state, files, commits, _) = split_task_with_staging(false).await;

        assert_eq!(state, TaskState::Merged);
        assert_eq!(files, ["child\n".to_owned(), "parent\n".to_owned()]);
        assert_eq!(commits, 1, "the parent's one commit landed both files");
    }

    /// Plays each coordinator step's worker: writes `step` into every file
    /// its context shows; answers the policy gateway with no groups.
    struct WritesItsFiles;

    #[async_trait::async_trait]
    impl koteli_core::model::SamplingBackend for WritesItsFiles {
        async fn think(
            &self,
            conversation: koteli_core::model::Conversation,
        ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
            use koteli_core::model::{MessageRole, Response, ToolCall};

            let gateway = conversation
                .system_prompt
                .as_deref()
                .is_some_and(|prompt| prompt.contains("must change together"));
            let answered = conversation
                .messages
                .iter()
                .any(|message| message.role == MessageRole::Tool);
            let (content, tool_calls) = if gateway {
                (
                    r#"{"groups": [], "uncertainty": "low", "rationale": "test", "recommended_mode": "single", "missing_information": []}"#.to_owned(),
                    Vec::new(),
                )
            } else if answered {
                ("done".to_owned(), Vec::new())
            } else {
                let mut calls = Vec::new();
                for path in ["src/a.rs", "src/b.rs"] {
                    let shown = conversation
                        .messages
                        .iter()
                        .any(|message| message.content.contains(&format!("file: {path}")));
                    if shown {
                        calls.push(ToolCall {
                            id: format!("call_{path}"),
                            name: "write_file".into(),
                            args: serde_json::json!({"path": path, "content": "step\n"}),
                        });
                    }
                }
                (String::new(), calls)
            };
            Ok(Response {
                content,
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 10,
                usage: Default::default(),
                tool_calls,
            })
        }
    }

    /// Which change validation fails.
    #[derive(Clone, Copy)]
    enum Fails {
        Nothing,
        /// Any change to `src/b.rs`: its step fails.
        StepB,
        /// A change to both files: only the coordinator's combined one.
        Together,
    }

    #[async_trait::async_trait]
    impl koteli_core::validation::ValidationPipeline for Fails {
        async fn validate(
            &self,
            workspace: &koteli_core::validation::WorkspaceView,
            _task: &Task,
            _waits: &koteli_core::message::WaitClock,
        ) -> Result<koteli_core::validation::ValidationReport, koteli_shared::error::SystemError>
        {
            let writes = |path: &str| workspace.changes().iter().any(|change| change.path == path);
            let failed = match self {
                Fails::Nothing => false,
                Fails::StepB => writes("src/b.rs"),
                Fails::Together => writes("src/a.rs") && writes("src/b.rs"),
            };
            let result = if failed {
                koteli_core::validation::ValidationResult::failed("TypeCheck", true, "type error")
            } else {
                koteli_core::validation::ValidationResult::passed("TypeCheck", true)
            };
            Ok(koteli_core::validation::ValidationReport {
                results: vec![result],
                validated_hashes: workspace.expected_hashes().clone(),
            })
        }
    }

    /// I-012 S3: a coordinator of two steps, with staging, under `fails`.
    /// Returns the coordinator's end state, the project's two files, and
    /// the commits announced.
    async fn coordinated(fails: Fails) -> (TaskState, [String; 2], usize) {
        let base = Arc::new(InMemoryRepository::new());
        for path in ["src/a.rs", "src/b.rs"] {
            base.write_file(Path::new(path), b"seed\n").await.unwrap();
        }
        let repository: Arc<dyn Repository> = base;
        let staging = Arc::new(StagingRegistry::default());
        let factory = Arc::new(
            ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(WritesItsFiles),
                repository.clone(),
                "scripted".into(),
                "scripted".into(),
                None,
                Some(32_000),
                HashMap::new(),
            )
            .with_staging(staging.clone()),
        );
        let event_bus = Arc::new(EventBus::new());
        let mut events = event_bus.subscribe(koteli_core::event::EventFilter::All);
        let workflow = Arc::new(
            TransactionalWorkflowDriver::new(repository.clone(), Arc::new(fails))
                .with_staging(staging),
        );
        let mut runtime = Runtime::new(
            event_bus,
            Arc::new(RwLock::new(Scheduler::new(1))),
            workflow,
            factory.clone(),
        );
        let runtime_handle = runtime.handle();
        factory.install_runtime(runtime_handle.clone()).unwrap();
        let runtime_task = tokio::spawn(async move { runtime.run().await });
        let mut parent = task(&["src/a.rs", "src/b.rs"]);
        parent.budget.max_tokens = 100_000;
        parent.budget.max_retries = 0;
        let parent_id = parent.id;

        runtime_handle.submit_task(parent).await.unwrap();
        let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let snapshot = runtime_handle.snapshot().await.unwrap();
                if snapshot
                    .task(parent_id)
                    .is_some_and(|task| task.state.is_terminal())
                {
                    break snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the coordinator ended");
        let steps = snapshot
            .tasks()
            .values()
            .filter(|task| task.parent == Some(parent_id))
            .count();
        assert_eq!(steps, 2, "the task ran as a coordinator of two steps");
        let mut files = [String::new(), String::new()];
        for (slot, path) in files.iter_mut().zip(["src/a.rs", "src/b.rs"]) {
            *slot =
                String::from_utf8(repository.read_file(Path::new(path)).await.unwrap()).unwrap();
        }
        let mut commits = 0;
        while let Ok(Ok(event)) =
            tokio::time::timeout(std::time::Duration::from_millis(100), events.recv()).await
        {
            if matches!(event, koteli_shared::event::Event::CommitAccepted { .. }) {
                commits += 1;
            }
        }
        let state = snapshot.task(parent_id).unwrap().state;
        runtime_handle.shutdown().await.unwrap();
        runtime_task.await.unwrap();
        (state, files, commits)
    }

    #[tokio::test]
    async fn a_coordinator_whose_later_step_fails_lands_nothing() {
        let (state, files, commits) = coordinated(Fails::StepB).await;

        assert!(
            state.is_terminal() && state != TaskState::Merged,
            "{state:?}"
        );
        assert_eq!(files, ["seed\n".to_owned(), "seed\n".to_owned()]);
        assert_eq!(commits, 0, "the passing step committed nothing on its own");
    }

    #[tokio::test]
    async fn a_coordinator_whose_combined_change_fails_lands_nothing() {
        let (state, files, commits) = coordinated(Fails::Together).await;

        assert!(
            state.is_terminal() && state != TaskState::Merged,
            "{state:?}"
        );
        assert_eq!(files, ["seed\n".to_owned(), "seed\n".to_owned()]);
        assert_eq!(commits, 0);
    }

    #[tokio::test]
    async fn a_coordinator_whose_steps_pass_lands_them_in_one_commit() {
        let (state, files, commits) = coordinated(Fails::Nothing).await;

        assert_eq!(state, TaskState::Merged);
        assert_eq!(files, ["step\n".to_owned(), "step\n".to_owned()]);
        assert_eq!(commits, 1, "one commit for both steps");
    }

    #[tokio::test]
    async fn workers_get_a_code_map_only_from_a_configured_graph_they_may_read() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn run() { helper(); }\nfn helper() {}\n",
        )
        .unwrap();
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let without_graph = factory(repository.clone(), HashMap::new());
        let with_graph = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph({
            // WHY warm: the factory waits only briefly for a refresh, and this
            // test is about what reaches the worker, not index timing.
            let graph = CodeGraphService::new(root.path().to_path_buf());
            graph.refresh().await.unwrap();
            graph
        });

        let map = with_graph
            .code_map(&task(&["src/lib.rs"]))
            .await
            .expect("a Rust target with a graph gets a map");
        assert!(map.lines().any(|line| line == "## src/lib.rs"), "{map}");
        assert!(map.contains("- helper  line 2  [by name]"), "{map}");

        // WHY: a Windows-style target names the same indexed file.
        let windows = with_graph.code_map(&task(&[r"src\lib.rs"])).await.unwrap();
        assert_eq!(windows, map);

        let mut blind = task(&["src/lib.rs"]);
        blind.tool_permissions.read = false;
        assert_eq!(with_graph.code_map(&blind).await, None);
        assert_eq!(without_graph.code_map(&task(&["src/lib.rs"])).await, None);
    }

    #[tokio::test]
    async fn a_worker_is_told_the_memory_of_a_definition_its_target_uses() {
        use koteli_core::memory::{MemoryFile, MemoryItem, MemoryKind, MemoryStatus, MemoryStore};
        use koteli_core::repository::content_hash;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let files = [
            (
                "src/lib.rs",
                "pub mod math;\npub mod app;\npub mod other;\n",
            ),
            (
                "src/math.rs",
                "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn sub() {}\n",
            ),
            (
                "src/app.rs",
                "use crate::math::add;\npub fn run() -> i32 {\n    add(1, 2)\n}\n",
            ),
            (
                "src/other.rs",
                "use crate::math::sub;\npub fn go() {\n    sub()\n}\n",
            ),
        ];
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        for (path, content) in files {
            std::fs::write(root.path().join(path), content).unwrap();
            repository
                .write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        let memory = Arc::new(koteli_infrastructure::memory_store::FileMemoryStore::new(
            root.path().join("memory.jsonl"),
        ));
        memory
            .record(
                vec![MemoryItem {
                    memory_version: koteli_core::memory::MEMORY_VERSION,
                    id: "about-add".into(),
                    kind: MemoryKind::Failure,
                    status: MemoryStatus::Unverified,
                    statement: "TypeCheck failed: --> src/math.rs:2:5 mismatched types".into(),
                    provenance: "system".into(),
                    files: vec![MemoryFile {
                        path: "src/math.rs".into(),
                        hash: Some(content_hash(files[1].1.as_bytes())),
                    }],
                    task: TaskId::new(),
                    recorded_at: chrono::Utc::now(),
                    entities: vec!["rust:src/math.rs::add#function".into()],
                }],
                &HashMap::new(),
            )
            .await
            .unwrap();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(graph)
        .with_memory(memory);

        let block = factory
            .project_memory(&task(&["src/app.rs"]))
            .await
            .unwrap()
            .expect("app.rs uses add");
        assert!(block.contains("mismatched types"), "{block}");
        assert_eq!(
            factory.project_memory(&task(&["src/other.rs"])).await,
            Ok(None),
            "other.rs depends on math.rs but names only sub"
        );
    }

    #[tokio::test]
    async fn workers_are_told_the_memory_of_their_files_and_their_dependents() {
        use koteli_core::memory::{MemoryFile, MemoryItem, MemoryKind, MemoryStatus, MemoryStore};
        use koteli_core::repository::content_hash;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let (a, b) = (
            "pub fn go() {}\n",
            "use crate::a::go;\npub fn run() { go(); }\n",
        );
        std::fs::write(root.path().join("src/a.rs"), a).unwrap();
        std::fs::write(root.path().join("src/b.rs"), b).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), "pub mod a;\npub mod b;\n").unwrap();
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        repository
            .write_file(Path::new("src/a.rs"), a.as_bytes())
            .await
            .unwrap();
        repository
            .write_file(Path::new("src/b.rs"), b.as_bytes())
            .await
            .unwrap();
        let memory = Arc::new(koteli_infrastructure::memory_store::FileMemoryStore::new(
            root.path().join("memory.jsonl"),
        ));
        let item = |path: &str, content: &str, statement: &str| MemoryItem {
            memory_version: koteli_core::memory::MEMORY_VERSION,
            id: format!("{statement}-1"),
            kind: MemoryKind::Failure,
            status: MemoryStatus::Unverified,
            statement: statement.into(),
            provenance: "system".into(),
            files: vec![MemoryFile {
                path: path.into(),
                hash: Some(content_hash(content.as_bytes())),
            }],
            task: TaskId::new(),
            recorded_at: chrono::Utc::now(),
            entities: Vec::new(),
        };
        memory
            .record(
                vec![
                    item("src/b.rs", b, "Tests failed in the dependent"),
                    item("src/a.rs", "an older a", "TypeCheck failed on a stale a"),
                    item("src/c.rs", "c", "Lint failed elsewhere"),
                ],
                &HashMap::new(),
            )
            .await
            .unwrap();
        let graph = CodeGraphService::new(root.path().to_path_buf());
        graph.refresh().await.unwrap();
        let with_memory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(graph)
        .with_memory(memory.clone());

        let block = with_memory
            .project_memory(&task(&["src/a.rs"]))
            .await
            .unwrap()
            .expect("an item on a dependent is relevant");
        assert!(
            block.starts_with(koteli_core::memory::MEMORY_PREAMBLE),
            "{block}"
        );
        assert!(
            block.contains("Tests failed in the dependent — src/b.rs"),
            "{block}"
        );
        assert!(
            !block.contains("stale a"),
            "a stale item is left out: {block}"
        );
        assert!(!block.contains("elsewhere"), "{block}");

        let mut blind = task(&["src/a.rs"]);
        blind.tool_permissions.read = false;
        assert_eq!(with_memory.project_memory(&blind).await, Ok(None));
        assert_eq!(
            factory(repository.clone(), HashMap::new())
                .project_memory(&task(&["src/a.rs"]))
                .await,
            Ok(None),
            "no memory kept, none told"
        );

        // A chat turn naming src/a.rs is told the same memory, compiled
        // under the chat budget with a header (I-062 S2).
        let chat = with_memory
            .files_context(vec!["src/a.rs".into()], "why does a fail?", "chat-1", None)
            .await
            .expect("a chat context");
        assert!(
            chat.starts_with("Compiled context at world unknown:"),
            "{chat}"
        );
        assert!(
            chat.contains(&format!(
                "of {} bytes",
                koteli_core::context::MIN_BUDGET_BYTES
            )),
            "{chat}"
        );
        assert!(
            chat.contains("Tests failed in the dependent — src/b.rs"),
            "{chat}"
        );
        assert_eq!(
            with_memory
                .files_context(Vec::new(), "hello", "chat-1", None)
                .await,
            None,
            "nothing named"
        );
        // The conversation's ledger alone is a context, and comes first
        // (I-069 S2).
        let ledger = "Conversation ledger:\ntask-1 merged (VERIFIED): do it".to_owned();
        let alone = with_memory
            .files_context(Vec::new(), "hello", "chat-1", Some(ledger.clone()))
            .await
            .expect("the ledger alone");
        assert!(alone.contains("task-1 merged (VERIFIED): do it"), "{alone}");
        let home = tempfile::tempdir().unwrap();
        let store = Arc::new(koteli_infrastructure::world_store::FileWorldStore::new(
            home.path().join("runtime"),
        ));
        let with_world = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_world(crate::world::WorldService::new(
            store.clone(),
            store,
            repository.clone(),
        ));
        let alone = with_world
            .files_context(
                Vec::new(),
                "hello",
                "chat-1",
                Some("Conversation ledger:\ntask-1 merged".into()),
            )
            .await
            .expect("the ledger alone");
        assert!(
            alone.contains("for hints (conversation ledger)."),
            "no file sections without files: {alone}"
        );
        let both = with_memory
            .files_context(vec!["src/a.rs".into()], "why?", "chat-1", Some(ledger))
            .await
            .unwrap();
        let (ledger_at, memory_at) = (
            both.find("Conversation ledger").unwrap(),
            both.find("Project memory").unwrap(),
        );
        assert!(ledger_at < memory_at, "{both}");
        assert!(
            both.contains("(conversation ledger, project memory"),
            "{both}"
        );
        // Recent events about the named file follow the facts (I-062 S3).
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let writer = TaskId::new();
        bus.publish(
            koteli_shared::event::Event::AgentNodeToolCall {
                id: koteli_shared::id::AgentId::new(),
                task_id: writer,
                tool: "write_file".into(),
                args: serde_json::json!({"path": "src/a.rs", "content": "x"}).to_string(),
                result: String::new(),
                duration_ms: None,
            },
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let with_events = with_memory.with_events(bus);
        let chat = with_events
            .files_context(vec!["src/a.rs".into()], "why does a fail?", "chat-1", None)
            .await
            .unwrap();
        assert!(chat.contains(&format!("{writer} wrote src/a.rs")), "{chat}");
        assert!(
            chat.contains("recent events"),
            "the header names the section: {chat}"
        );
        assert_eq!(
            factory(repository, HashMap::new())
                .files_context(vec!["src/a.rs".into()], "why?", "chat-1", None)
                .await,
            None,
            "no memory and no world: nothing to say"
        );
    }

    /// The model requests of one code worker for `docs/a.md`, built by a
    /// factory reading project instructions from `root`.
    async fn worker_requests(root: &Path) -> Vec<Vec<koteli_core::tool::ChatMessage>> {
        use super::super::policy_gateway::tests::ScriptedBackend;

        let backend = Arc::new(ScriptedBackend::answering("done"));
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            backend.clone(),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_project_instructions(root.to_path_buf());
        let docs = task(&["docs/a.md"]);
        let agent_id = AgentId::new();
        let behavior = factory
            .create_application_behavior(&docs, agent_id)
            .await
            .unwrap();
        let mut mailbox = koteli_core::message::Mailbox::new(agent_id);
        let _ = behavior
            .execute(&mut mailbox, &koteli_core::event::EventBus::new())
            .await;
        backend
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|conversation| conversation.messages.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_code_worker_receives_the_projects_agents_md_read_for_its_attempt() {
        use crate::project_instructions::INSTRUCTIONS_SOURCE;

        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "Write in British English.\n").unwrap();

        let requests = worker_requests(root.path()).await;

        assert!(!requests.is_empty());
        for request in &requests {
            let guidance: Vec<_> = request
                .iter()
                .filter(|message| message.source.as_deref() == Some(INSTRUCTIONS_SOURCE))
                .collect();
            assert_eq!(guidance.len(), 1, "{request:?}");
            assert!(guidance[0].content.contains("Write in British English."));
            assert_eq!(
                guidance[0].trust,
                koteli_shared::context::ContextTrust::UntrustedData
            );
        }

        // WHY a second factory build: each attempt reads the file anew.
        std::fs::write(root.path().join("AGENTS.md"), "Write in plain English.\n").unwrap();
        let again = worker_requests(root.path()).await;
        assert!(
            again[0]
                .iter()
                .any(|message| message.content.contains("Write in plain English.")),
            "{:?}",
            again[0]
        );
    }

    #[tokio::test]
    async fn a_code_worker_in_a_project_without_agents_md_receives_no_guidance() {
        use crate::project_instructions::INSTRUCTIONS_SOURCE;

        let root = tempfile::tempdir().unwrap();

        let requests = worker_requests(root.path()).await;

        assert!(!requests.is_empty());
        assert!(
            requests
                .iter()
                .flatten()
                .all(|message| message.source.as_deref() != Some(INSTRUCTIONS_SOURCE)),
            "{requests:?}"
        );
    }

    #[tokio::test]
    async fn workers_query_the_code_graph_including_their_own_staged_edits() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn run() {}
",
        )
        .unwrap();
        let repository: Arc<dyn Repository> = Arc::new(
            koteli_infrastructure::repository::WorkingTreeRepository::new(
                root.path().to_path_buf(),
            ),
        );
        let with_graph = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_code_graph(CodeGraphService::new(root.path().to_path_buf()));
        let task = task(&["src/lib.rs"]);

        let prepared =
            prepare_code_repository(repository.clone(), &task, &authority_of(&task), None, None);
        // WHY staged, not on disk: a worker's edits stay in its private
        // overlay until the task merges, and its queries must still see them.
        prepared
            .workspace
            .write_file(
                std::path::Path::new("src/lib.rs"),
                b"pub fn run() { helper(); }
fn helper() {}
",
            )
            .await
            .unwrap();
        let tools = with_graph.worker_tools(&task, &prepared);
        let find_symbol = tools
            .iter()
            .find(|tool| tool.def().name == "find_symbol")
            .expect("a reading worker gets the code-graph tools");
        let found = find_symbol
            .call(serde_json::json!({ "name": "helper" }))
            .await;
        assert!(format!("{found:?}").contains("src/lib.rs:2"), "{found:?}");

        let mut blind = task.clone();
        blind.tool_permissions.read = false;
        let blind_prepared = prepare_code_repository(
            repository.clone(),
            &blind,
            &authority_of(&blind),
            None,
            None,
        );
        let names = |tools: Vec<Arc<dyn koteli_core::tool::Tool>>| {
            tools.iter().map(|tool| tool.def().name).collect::<Vec<_>>()
        };
        assert!(
            !names(with_graph.worker_tools(&blind, &blind_prepared))
                .contains(&"find_symbol".to_string())
        );
        let without_graph = factory(repository, HashMap::new());
        assert!(
            !names(without_graph.worker_tools(&task, &prepared))
                .contains(&"find_symbol".to_string())
        );
    }

    #[tokio::test]
    async fn a_worker_reports_the_files_it_read_and_left_unchanged() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), "pub fn run() {}\n").unwrap();
        std::fs::write(root.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let repository: Arc<dyn Repository> = Arc::new(
            koteli_infrastructure::repository::WorkingTreeRepository::new(
                root.path().to_path_buf(),
            ),
        );
        let factory = factory(repository, HashMap::new());
        let task = task(&["src/lib.rs"]);
        let agent_id = AgentId::new();
        let behavior = factory
            .create_application_behavior(&task, agent_id)
            .await
            .unwrap();
        let mut mailbox = koteli_core::message::Mailbox::new(agent_id);

        let output = behavior
            .execute(&mut mailbox, &koteli_core::event::EventBus::new())
            .await
            .unwrap();

        // The offline model writes nothing, so its context is all it read.
        assert!(output.changes.is_empty());
        let read = |path: &str, content: &[u8]| koteli_core::repository::FileRead {
            path: path.to_owned(),
            hash: koteli_core::repository::content_hash(content),
        };
        assert_eq!(
            output.reads,
            [
                read("Cargo.toml", b"[package]\nname = \"x\"\n"),
                read("src/lib.rs", b"pub fn run() {}\n"),
            ]
        );
    }

    #[tokio::test]
    async fn only_writing_workers_get_check_change_and_only_with_a_checker() {
        struct Never;
        #[async_trait::async_trait]
        impl ChangeCheck for Never {
            async fn check_change(
                &self,
                _workspace: &koteli_core::validation::WorkspaceView,
                _task: &Task,
            ) -> Result<koteli_core::validation::ValidationResult, koteli_shared::error::SystemError>
            {
                unreachable!("offering the tool runs no check")
            }
        }
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let checking = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            None,
            HashMap::new(),
        )
        .with_change_check(Arc::new(Never));
        let plain = factory(repository.clone(), HashMap::new());
        let offered = |factory: &ApplicationBehaviorFactory, task: &Task| {
            let prepared =
                prepare_code_repository(repository.clone(), task, &authority_of(task), None, None);
            factory
                .change_check_tool(task, &prepared)
                .is_some_and(|tool| {
                    koteli_core::tool::Tool::def(tool.as_ref()).name
                        == koteli_agents::CHECK_CHANGE_TOOL
                })
        };
        let writer = task(&["src/lib.rs"]);
        let mut reader = writer.clone();
        reader.tool_permissions.write = false;

        assert!(offered(&checking, &writer));
        assert!(!offered(&checking, &reader));
        assert!(!offered(&plain, &writer));
    }

    #[tokio::test]
    async fn a_resumed_worker_gets_back_the_dispute_state_its_checkpoint_saved() {
        use koteli_core::dispute::{Dispute, TaskDisputeState};
        use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointStore, WorkerCheckpoint};
        use koteli_core::model::Message;

        use super::super::resumes::tests::MemoryStore;

        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let store = Arc::new(MemoryStore::default());
        let original = TaskId::new();
        let saved = TaskDisputeState {
            unmet: vec!["Rejects empty input".into()],
            pending: vec![Dispute {
                criterion: "Rejects empty input".into(),
                file: "src/lib.rs".into(),
                quote: "if input.is_empty() { return Err(Empty); }".into(),
                claim: "The guard returns an error for empty input.".into(),
            }],
            disputed: vec!["Logs each failure".into()],
        };
        store
            .save(&WorkerCheckpoint {
                checkpoint_version: CHECKPOINT_VERSION,
                asks_taken: 0,
                task_id: original,
                saved_at: Utc::now(),
                turns: 2,
                tokens_spent: 100,
                messages: vec![Message::user("fix it")],
                files: Vec::new(),
                handed_off: Vec::new(),
                disputes: Some(saved.clone()),
            })
            .await
            .unwrap();
        let resumes = Resumes::new(store, repository.clone());
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            repository,
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            HashMap::new(),
        )
        .with_resumes(resumes.clone());
        let retry = task(&["src/lib.rs"]);
        resumes.prepare(original, retry.id, false).await;
        assert!(!factory.disputes().has_open(retry.id));

        factory
            .create_application_behavior(&retry, AgentId::new())
            .await
            .expect("the retry's worker builds");

        assert_eq!(
            factory.disputes().snapshot(retry.id),
            Some(saved),
            "the retry carries what the interrupted attempt left"
        );
        assert!(
            factory.disputes().has_open(retry.id),
            "so its worker is offered dispute_review"
        );
    }

    #[tokio::test]
    async fn an_attempt_whose_reads_went_stale_continues_unless_its_edits_moved_on() {
        use koteli_core::agent::BehaviorFactory;
        use koteli_core::execution::{
            CHECKPOINT_VERSION, CheckpointFile, CheckpointStore, WorkerCheckpoint,
        };
        use koteli_core::model::Message;
        use koteli_core::repository::content_hash;

        use super::super::resumes::tests::MemoryStore;

        for edited_meanwhile in [false, true] {
            let repository = Arc::new(InMemoryRepository::new());
            repository
                .write_file(std::path::Path::new("src/lib.rs"), b"old")
                .await
                .unwrap();
            let store = Arc::new(MemoryStore::default());
            let mut stale = task(&["src/lib.rs"]);
            stale.retry_feedback = vec![
                "Your previous attempt failed validation:\n- reads_unchanged: files this attempt \
                 read changed before its change could commit: src/api.rs."
                    .into(),
            ];
            store
                .save(&WorkerCheckpoint {
                    checkpoint_version: CHECKPOINT_VERSION,
                    asks_taken: 0,
                    task_id: stale.id,
                    saved_at: Utc::now(),
                    turns: 3,
                    tokens_spent: 100,
                    messages: vec![Message::user("fix it")],
                    files: vec![CheckpointFile {
                        path: "src/lib.rs".into(),
                        old_hash: Some(content_hash(b"old")),
                        content: "new".into(),
                    }],
                    handed_off: Vec::new(),
                    disputes: None,
                })
                .await
                .unwrap();
            if edited_meanwhile {
                repository
                    .write_file(
                        std::path::Path::new("src/lib.rs"),
                        b"edited by another task",
                    )
                    .await
                    .unwrap();
            }
            let factory = ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(OfflineBackend),
                repository.clone(),
                "offline".into(),
                "mock".into(),
                None,
                Some(32_000),
                HashMap::new(),
            )
            .with_resumes(Resumes::new(store.clone(), repository.clone()));
            let agent_id = AgentId::new();

            let behavior = factory
                .continue_behavior(&stale, agent_id)
                .await
                .expect("the attempt builds");
            let output = behavior
                .execute(
                    &mut koteli_core::message::Mailbox::new(agent_id),
                    &koteli_core::event::EventBus::new(),
                )
                .await
                .unwrap();

            // The offline model answers the last message it was sent.
            let continued = output.reasoning.contains("Your change could not commit");
            let restored: Vec<_> = output
                .changes
                .iter()
                .map(|change| (change.path.as_str(), change.new_content.as_slice()))
                .collect();
            if edited_meanwhile {
                assert!(!continued, "{}", output.reasoning);
                assert!(restored.is_empty());
                assert!(
                    store.load(stale.id).await.unwrap().is_none(),
                    "a checkpoint that cannot be continued is dropped"
                );
            } else {
                assert!(continued, "{}", output.reasoning);
                assert_eq!(restored, [("src/lib.rs", b"new".as_slice())]);
            }
        }
    }

    fn openai_profile(name: &str, prompt: &str, context_window: Option<u64>) -> AgentProfile {
        AgentProfile {
            consistency: None,
            name: name.into(),
            description: String::new(),
            provider: "openai".into(),
            model: format!("{name}-model"),
            api_key: "key".into(),
            base_url: None,
            temperature: None,
            context_window,
            prompt: prompt.into(),
            tool_permissions: ToolPermissions::default(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
        }
    }

    fn assessed(paths: &[&str], profile: &str) -> Task {
        let mut task = task(paths);
        task.agent_profile = Some(profile.into());
        task.brief.risk = koteli_core::task_risk::assess(&task);
        task
    }

    /// A task needing what its usual profile lacks is routed to one that
    /// has it; a task needing nothing, or whose profile has it, is not
    /// (I-053 S3).
    /// Files that import a non-Rust target count as its dependents, as a
    /// Rust target's do through the code graph (I-053 S5).
    #[tokio::test]
    async fn files_importing_a_non_rust_target_count_as_its_dependents() {
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in [
            ("lib/shop/price.rb", "class Price; end\n"),
            (
                "lib/shop/cart.rb",
                "require_relative 'price'\nclass Cart; end\n",
            ),
            (
                "lib/shop/order.rb",
                "require_relative 'price'\nclass Order; end\n",
            ),
            ("lib/report.rb", "class Report; end\n"),
            ("app/util.py", "def helper(): pass\n"),
            ("app/main.py", "from . import util\n"),
        ] {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = factory(repository, HashMap::new());

        let ruby = factory
            .non_rust_structure(&["lib/shop/price.rb".to_owned()])
            .await
            .dependents;
        assert_eq!(
            ruby.into_iter().collect::<Vec<_>>(),
            ["lib/shop/cart.rb", "lib/shop/order.rb"]
        );
        let with_a_dependent_target = factory
            .non_rust_structure(&[
                "lib/shop/price.rb".to_owned(),
                "lib/shop/cart.rb".to_owned(),
            ])
            .await
            .dependents;
        assert_eq!(
            with_a_dependent_target.into_iter().collect::<Vec<_>>(),
            ["lib/shop/order.rb"],
            "a target is never its own task's dependent"
        );
        assert!(
            factory
                .non_rust_structure(&["src/lib.rs".to_owned()])
                .await
                .dependents
                .is_empty()
        );

        let plain = factory.complexity(&task(&["lib/report.rb"]), 0).await;
        let depended = factory.complexity(&task(&["lib/shop/price.rb"]), 0).await;
        assert!(
            depended
                .factors
                .iter()
                .any(|factor| factor.to_string().starts_with("dependents 2")),
            "{:?}",
            depended.factors
        );
        assert!(
            !plain
                .factors
                .iter()
                .any(|factor| factor.to_string().starts_with("dependents"))
        );
    }

    /// A TypeScript target another package imports counts as public API,
    /// and one no test imports as a coverage gap (I-076 S2).
    #[tokio::test]
    async fn a_non_rust_target_scores_its_public_api_and_coverage_gap() {
        let repository = Arc::new(InMemoryRepository::new());
        for (path, contents) in [
            ("web/package.json", "{}\n"),
            ("api/package.json", "{}\n"),
            ("web/price.ts", "export const price = 1;\n"),
            (
                "api/server.ts",
                "import { price } from '../web/price';\nexport const p = price;\n",
            ),
            ("web/tax.ts", "export const tax = 1;\n"),
            (
                "web/tax.test.ts",
                "import { tax } from './tax';\ntest('tax', () => tax);\n",
            ),
        ] {
            repository
                .write_file(Path::new(path), contents.as_bytes())
                .await
                .unwrap();
        }
        let factory = factory(repository, HashMap::new());
        let names = |complexity: &Complexity| -> Vec<String> {
            complexity.factors.iter().map(ToString::to_string).collect()
        };

        let exposed = names(&factory.complexity(&task(&["web/price.ts"]), 0).await);
        assert!(
            exposed
                .iter()
                .any(|factor| factor.starts_with("public API 1 ")),
            "{exposed:?}"
        );
        assert!(
            exposed
                .iter()
                .any(|factor| factor.starts_with("coverage gap 1 ")),
            "{exposed:?}"
        );

        let tested = names(&factory.complexity(&task(&["web/tax.ts"]), 0).await);
        assert!(
            !tested.iter().any(
                |factor| factor.starts_with("public API") || factor.starts_with("coverage gap")
            ),
            "a same-package test is no public API and covers its target: {tested:?}"
        );
    }

    #[tokio::test]
    async fn a_task_is_routed_to_a_profile_with_the_capabilities_it_needs() {
        let repository = Arc::new(InMemoryRepository::new());
        repository
            .write_file(Path::new("tools/fmt.py"), b"print(1)\n")
            .await
            .unwrap();
        repository
            .write_file(Path::new("src/lib.rs"), b"fn a() {}\n")
            .await
            .unwrap();
        repository
            .write_file(Path::new("big/huge.rs"), &vec![b'x'; 80_000])
            .await
            .unwrap();
        let with = |name: &str, capabilities: &[&str], window: Option<u64>| {
            let mut profile = openai_profile(name, "", window);
            profile.capabilities = capabilities.iter().map(|name| (*name).to_owned()).collect();
            (name.to_owned(), profile)
        };
        let factory = factory(
            repository,
            HashMap::from([
                with("build", &[], Some(32_000)),
                with("snake", &["python"], Some(32_000)),
                with("wide", &["long-context"], Some(400_000)),
            ]),
        );
        let task_for = |paths: &[&str]| {
            let mut task = task(paths);
            task.agent_profile = Some("build".into());
            task
        };

        let python = factory
            .capability_route(&task_for(&["tools/fmt.py"]), None)
            .await
            .unwrap();
        assert_eq!(python.profile, "snake");
        assert_eq!(python.from, "build");
        assert_eq!(python.reason, "needs python; snake (snake-model) has it");

        let huge = factory
            .capability_route(&task_for(&["big/huge.rs"]), None)
            .await
            .unwrap();
        assert_eq!(
            huge.profile, "wide",
            "80 KB is about 20000 tokens, over half of 32000"
        );

        assert!(
            factory
                .capability_route(&task_for(&["src/lib.rs"]), None)
                .await
                .is_none(),
            "rust is declared by no profile, so it is no need"
        );
        let mut on_snake = task_for(&["tools/fmt.py"]);
        on_snake.agent_profile = Some("snake".into());
        assert!(
            factory.capability_route(&on_snake, None).await.is_none(),
            "it has it already"
        );
    }

    #[tokio::test]
    async fn a_task_runs_on_the_model_of_its_risk_profile() {
        let factory = factory(
            Arc::new(InMemoryRepository::new()),
            HashMap::from([
                (
                    "build".into(),
                    openai_profile("build", "build prompt", None),
                ),
                (
                    risk_profile(RiskLevel::High).into(),
                    openai_profile("high-risk", "", Some(200_000)),
                ),
            ]),
        );

        let high = assessed(&["src/auth/session.rs"], "build");
        assert_eq!(high.brief.risk.level, RiskLevel::High);
        let routed = factory.resolve_task_backend(&high).await.unwrap();
        assert_eq!(routed.model, "high-risk-model");
        assert_eq!(routed.context_window, Some(200_000));
        assert_eq!(
            routed.prompt.as_deref(),
            Some("build prompt"),
            "the prompt stays the task profile's"
        );

        let low = assessed(&["src/lib.rs"], "build");
        assert_eq!(low.brief.risk.level, RiskLevel::Low);
        let own = factory.resolve_task_backend(&low).await.unwrap();
        assert_eq!(
            own.model, "build-model",
            "no low-risk profile: the task's own"
        );
        assert_eq!(own.context_window, Some(32_000));
    }

    /// F21: a task delegated from a turn on a chosen model runs on it, a
    /// declared risk profile still wins, and a model no provider serves
    /// fails the attempt instead of running on the daemon's model.
    #[tokio::test]
    async fn a_task_runs_on_the_model_its_turn_chose_unless_a_declared_profile_routes_it() {
        let profiles = HashMap::from([
            (
                "build".into(),
                openai_profile("build", "build prompt", None),
            ),
            (
                risk_profile(RiskLevel::High).into(),
                openai_profile("high-risk", "", None),
            ),
        ]);
        let catalog = Arc::new(crate::daemon::ModelCatalogService::new(
            crate::daemon::DaemonProvider {
                provider: "lm-studio".into(),
                model: None,
                api_key: None,
                base_url: Some("http://127.0.0.1:9/v1".into()),
            },
            None,
        ));
        let without_catalog = factory(Arc::new(InMemoryRepository::new()), profiles.clone());
        let factory = ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(OfflineBackend),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            profiles,
        )
        .with_models(catalog);

        let mut low = assessed(&["src/lib.rs"], "build");
        low.model = Some("lm-studio/qwen".into());
        let own = factory.resolve_task_backend(&low).await.unwrap();
        assert_eq!(own.model, "qwen", "the turn's model answers the task");
        assert_eq!(
            own.prompt.as_deref(),
            Some("build prompt"),
            "the prompt stays the task profile's"
        );

        let mut high = assessed(&["src/auth/session.rs"], "build");
        high.model = Some("lm-studio/qwen".into());
        assert_eq!(high.brief.risk.level, RiskLevel::High);
        let routed = factory.resolve_task_backend(&high).await.unwrap();
        assert_eq!(
            routed.model, "high-risk-model",
            "a declared risk profile wins"
        );

        let mut unserved = assessed(&["src/lib.rs"], "build");
        unserved.model = Some("nowhere/model".into());
        let Err(error) = factory.resolve_task_backend(&unserved).await else {
            panic!("a model no provider serves resolved");
        };
        assert!(
            error.to_string().contains("nowhere"),
            "the failure names the provider: {error}"
        );

        assert!(
            without_catalog.resolve_task_backend(&low).await.is_err(),
            "no catalog: an error, never the profile's model"
        );
    }

    /// I-083 R1: a task delegated from an auto-mode turn that answered on a
    /// profile picked as the model runs on that profile's model, never the
    /// daemon's (`mock` in the live run), without its prompt or tools; a
    /// declared risk profile still wins.
    #[tokio::test]
    async fn a_task_runs_on_the_profile_its_turn_answered_on_unless_a_declared_profile_routes_it() {
        let factory = factory(
            Arc::new(InMemoryRepository::new()),
            HashMap::from([
                (
                    "architect".into(),
                    openai_profile("architect", "read-only architect", None),
                ),
                (
                    risk_profile(RiskLevel::High).into(),
                    openai_profile("high-risk", "", None),
                ),
            ]),
        );

        let mut auto = assessed(&["src/lib.rs"], "build");
        auto.agent_profile = None;
        auto.model_profile = Some("architect".into());
        let resolved = factory.resolve_task_backend(&auto).await.unwrap();
        assert_eq!(
            resolved.model, "architect-model",
            "the turn's profile answers"
        );
        assert_eq!(resolved.prompt, None, "never the picked profile's prompt");
        assert!(
            resolved.permissions.is_none(),
            "never the picked profile's tools"
        );

        let mut high = assessed(&["src/auth/session.rs"], "build");
        high.agent_profile = None;
        high.model_profile = Some("architect".into());
        assert_eq!(high.brief.risk.level, RiskLevel::High);
        let routed = factory.resolve_task_backend(&high).await.unwrap();
        assert_eq!(
            routed.model, "high-risk-model",
            "a declared risk profile wins"
        );
    }

    #[tokio::test]
    async fn a_task_runs_on_the_model_of_its_complexity_tier_unless_a_risk_profile_is_declared() {
        let profiles = |risk: bool| {
            let mut profiles = HashMap::from([
                (
                    "build".into(),
                    openai_profile("build", "build prompt", None),
                ),
                ("fast".into(), openai_profile("fast", "", None)),
                ("powerful".into(), openai_profile("powerful", "", None)),
            ]);
            if risk {
                profiles.insert(
                    risk_profile(RiskLevel::High).into(),
                    openai_profile("high-risk", "", None),
                );
            }
            profiles
        };
        let planned = |factory: &ApplicationBehaviorFactory, task: &Task, inputs| {
            factory.plans.record(
                task.id,
                PlanRecord {
                    mode: "single".into(),
                    runs_as: "worker".into(),
                    steps: Vec::new(),
                    reasons: Vec::new(),
                    unresolved: Vec::new(),
                    gateway: "not asked".into(),
                    gateway_tokens: 0,
                    references: Vec::new(),
                    complexity: Some(task_complexity::score(task, &inputs)),
                    routed: None,
                    after: Vec::new(),
                },
            );
        };
        let factory = factory(Arc::new(InMemoryRepository::new()), profiles(false));

        let simple = assessed(&["src/lib.rs"], "build");
        assert_eq!(
            factory.resolve_task_backend(&simple).await.unwrap().model,
            "build-model",
            "no plan compiled yet: the task's own"
        );
        planned(&factory, &simple, ComplexityInputs::default());
        let routed = factory.resolve_task_backend(&simple).await.unwrap();
        assert_eq!(routed.model, "fast-model");
        assert_eq!(
            routed.prompt.as_deref(),
            Some("build prompt"),
            "the prompt stays the task profile's"
        );

        // A security directory with dependents other packages use scores
        // powerful.
        let broad = assessed(&["src/auth/"], "build");
        let heavy = ComplexityInputs {
            dependents: 10,
            coupled_pairs: 0,
            public_api: 5,
            ..ComplexityInputs::default()
        };
        planned(&factory, &broad, heavy);
        assert_eq!(
            factory.resolve_task_backend(&broad).await.unwrap().model,
            "powerful-model"
        );

        // A balanced task with no balanced profile keeps its own.
        let middle = assessed(
            &["src/a.rs", "lib/b.rs", "tools/c.rs", "docs/d.rs"],
            "build",
        );
        let coupled = ComplexityInputs {
            dependents: 5,
            coupled_pairs: 3,
            ..ComplexityInputs::default()
        };
        planned(&factory, &middle, coupled);
        assert_eq!(factory.tier(&middle), Some(ModelTier::Balanced));
        assert_eq!(
            factory.resolve_task_backend(&middle).await.unwrap().model,
            "build-model"
        );

        let guarded = self::factory(Arc::new(InMemoryRepository::new()), profiles(true));
        planned(&guarded, &broad, heavy);
        assert_eq!(
            guarded.resolve_task_backend(&broad).await.unwrap().model,
            "high-risk-model",
            "a declared risk profile wins over the tier"
        );
        planned(&guarded, &simple, ComplexityInputs::default());
        assert_eq!(
            guarded.resolve_task_backend(&simple).await.unwrap().model,
            "fast-model",
            "no low-risk profile: the tier still routes"
        );
    }

    /// Profiles for routing by cost: `build` with a $0.25 budget, and
    /// `fast` and `powerful` tiers whose models the prices may name.
    fn cost_routing_factory(
        extra: &[&str],
        prices: &[(&str, f64)],
    ) -> Arc<ApplicationBehaviorFactory> {
        let mut build = openai_profile("build", "build prompt", None);
        build.budget_usd = Some(0.25);
        let mut profiles = HashMap::from([
            ("build".to_owned(), build),
            ("fast".to_owned(), openai_profile("fast", "", None)),
            ("powerful".to_owned(), openai_profile("powerful", "", None)),
        ]);
        for name in extra {
            profiles.insert((*name).to_owned(), openai_profile(name, "", None));
        }
        let prices = PriceTable {
            as_of: None,
            models: prices
                .iter()
                .map(|(model, per_million)| {
                    (
                        (*model).to_owned(),
                        ModelPrice {
                            input: *per_million,
                            output: *per_million,
                            cached_input: None,
                            cache_write: None,
                        },
                    )
                })
                .collect(),
        };
        let factory = Arc::try_unwrap(factory(Arc::new(InMemoryRepository::new()), profiles))
            .ok()
            .expect("the factory is not shared yet");
        Arc::new(factory.with_prices(Arc::new(prices)))
    }

    /// A task of `build` whose plan scores the powerful tier, with a full
    /// attempt's token limit.
    fn powerful_task(factory: &ApplicationBehaviorFactory) -> Task {
        let mut task = assessed(&["src/auth/"], "build");
        task.budget.max_tokens = 200_000;
        let heavy = ComplexityInputs {
            dependents: 10,
            coupled_pairs: 0,
            public_api: 5,
            ..ComplexityInputs::default()
        };
        factory.plans.record(
            task.id,
            PlanRecord {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: Vec::new(),
                reasons: Vec::new(),
                unresolved: Vec::new(),
                gateway: "not asked".into(),
                gateway_tokens: 0,
                references: Vec::new(),
                complexity: Some(task_complexity::score(&task, &heavy)),
                routed: None,
                after: Vec::new(),
            },
        );
        task
    }

    /// What [`ApplicationBehaviorFactory::charge_spend_budget`] decides for
    /// a worker attempt of `task`: its route and its token limit.
    async fn charged_route(
        factory: &ApplicationBehaviorFactory,
        task: &Task,
    ) -> (Option<StoredRoute>, u64) {
        let mut charged = task.clone();
        let route = factory
            .charge_spend_budget(task, &GatewayOutcome::NotAsked, &mut charged, true)
            .await
            .expect("the budget has money left");
        (route, charged.budget.max_tokens)
    }

    #[tokio::test]
    async fn a_budget_that_caps_the_routed_model_routes_the_attempt_to_a_cheaper_tier() {
        let factory = cost_routing_factory(&[], &[("powerful-model", 10.0), ("fast-model", 0.40)]);
        let task = powerful_task(&factory);
        assert_eq!(factory.tier(&task), Some(ModelTier::Powerful));

        let mut charged = task.clone();
        let route = factory
            .charge_spend_budget(&task, &GatewayOutcome::NotAsked, &mut charged, true)
            .await
            .expect("the budget has money left");
        assert_eq!(
            charged.budget.max_tokens, 200_000,
            "$0.25 buys the full limit on fast-model, not 25,000 tokens on powerful-model"
        );
        assert_eq!(
            route,
            Some(StoredRoute {
                profile: "fast".into(),
                from: "powerful".into(),
                reason: "$0.2500 left of $0.2500: 25000 tokens on powerful-model, 625000 tokens \
                         on fast-model"
                    .into(),
            })
        );
        let resolved = factory
            .resolve_attempt_backend(&charged, route.as_ref())
            .await
            .unwrap();
        assert_eq!(resolved.model, "fast-model");
        assert_eq!(
            resolved.prompt.as_deref(),
            Some("build prompt"),
            "the prompt stays the task profile's"
        );

        // Not for a coordinator or a resumed attempt.
        let mut charged = task.clone();
        let kept = factory
            .charge_spend_budget(&task, &GatewayOutcome::NotAsked, &mut charged, false)
            .await
            .unwrap();
        assert_eq!((kept, charged.budget.max_tokens), (None, 25_000));
    }

    #[tokio::test]
    async fn the_dearest_cheaper_profile_that_covers_the_limit_wins_else_the_largest_cap() {
        // balanced covers the full limit and is dearer than fast: the most
        // capable model the budget affords.
        let factory = cost_routing_factory(
            &["balanced"],
            &[
                ("powerful-model", 10.0),
                ("balanced-model", 1.0),
                ("fast-model", 0.40),
            ],
        );
        let (route, limit) = charged_route(&factory, &powerful_task(&factory)).await;
        assert_eq!(
            route.map(|route| route.profile).as_deref(),
            Some("balanced")
        );
        assert_eq!(limit, 200_000);

        // None covers it: the largest cap, capped.
        let factory = cost_routing_factory(
            &["balanced"],
            &[
                ("powerful-model", 10.0),
                ("balanced-model", 5.0),
                ("fast-model", 2.5),
            ],
        );
        let (route, limit) = charged_route(&factory, &powerful_task(&factory)).await;
        assert_eq!(route.map(|route| route.profile).as_deref(), Some("fast"));
        assert_eq!(limit, 100_000);
    }

    #[tokio::test]
    async fn an_attempt_stays_on_its_routed_model_when_cost_routing_does_not_apply() {
        /// A case's name, extra profiles, prices, and expected limit.
        type Case<'a> = (&'a str, &'a [&'a str], &'a [(&'a str, f64)], u64);
        let cases: [Case; 5] = [
            (
                "a risk route",
                &["high-risk"],
                &[
                    ("powerful-model", 10.0),
                    ("fast-model", 0.40),
                    ("high-risk-model", 10.0),
                ],
                25_000,
            ),
            (
                "an unpriced routed model",
                &[],
                &[("fast-model", 0.40)],
                200_000,
            ),
            (
                "an unpriced cheaper model",
                &[],
                &[("powerful-model", 10.0)],
                25_000,
            ),
            (
                "a budget that covers a full attempt",
                &[],
                &[("powerful-model", 1.0), ("fast-model", 0.40)],
                200_000,
            ),
            (
                "no cheaper candidate",
                &[],
                &[
                    ("powerful-model", 10.0),
                    ("fast-model", 10.0),
                    ("build-model", 20.0),
                ],
                25_000,
            ),
        ];
        for (case, extra, prices, limit) in cases {
            let factory = cost_routing_factory(extra, prices);
            let task = powerful_task(&factory);
            assert_eq!(
                charged_route(&factory, &task).await,
                (None, limit),
                "{case}"
            );
        }

        // A retry escalated from fast does not go back down to it.
        let factory = cost_routing_factory(&[], &[("powerful-model", 10.0), ("fast-model", 0.40)]);
        let mut task = assessed(&["src/lib.rs"], "build");
        task.budget.max_tokens = 200_000;
        let mut profiles = factory.profiles().clone();
        profiles.get_mut("fast").unwrap().escalate = Some("powerful".into());
        let prices = factory.prices.clone();
        let factory = Arc::new(
            Arc::try_unwrap(self::factory(Arc::new(InMemoryRepository::new()), profiles))
                .ok()
                .unwrap()
                .with_prices(prices),
        );
        factory.plans.record(
            task.id,
            PlanRecord {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: Vec::new(),
                reasons: Vec::new(),
                unresolved: Vec::new(),
                gateway: "not asked".into(),
                gateway_tokens: 0,
                references: Vec::new(),
                complexity: Some(task_complexity::score(&task, &ComplexityInputs::default())),
                routed: None,
                after: Vec::new(),
            },
        );
        task.retry_feedback.push(Default::default());
        assert_eq!(factory.model_profile(&task), Some("powerful"));
        assert_eq!(charged_route(&factory, &task).await, (None, 25_000));
    }

    #[test]
    fn a_spend_budget_caps_tokens_at_the_dearest_price_until_it_is_spent() {
        let own = |budget_micro_usd| BudgetHolder {
            task_id: TaskId::new(),
            above: false,
            budget_micro_usd,
        };
        let price = ModelPrice {
            input: 1.0,
            output: 4.0,
            cached_input: None,
            cache_write: None,
        };
        let spent = |micro_usd| Cost {
            micro_usd,
            unpriced_tokens: 0,
        };

        // $0.08 left at $4 per million output tokens.
        assert_eq!(
            budget_cap(&own(100_000), spent(20_000), Some(&price)).unwrap(),
            Some(20_000)
        );
        let dear_writes = ModelPrice {
            cache_write: Some(10.0),
            ..price
        };
        assert_eq!(
            budget_cap(&own(100_000), spent(20_000), Some(&dear_writes)).unwrap(),
            Some(8_000)
        );
        assert_eq!(
            budget_cap(&own(100_000), spent(0), None).unwrap(),
            None,
            "unpriced"
        );
        let free = ModelPrice {
            input: 0.0,
            output: 0.0,
            ..price
        };
        assert_eq!(
            budget_cap(&own(100_000), spent(0), Some(&free)).unwrap(),
            None
        );

        let error = budget_cap(
            &own(100_000),
            Cost {
                micro_usd: 100_000,
                unpriced_tokens: 7,
            },
            Some(&price),
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "this task's attempts and the tasks under it, with this attempt's planning, spent \
             its profile's budget: $0.1000 of $0.1000 at the daemon's prices, with 7 tokens no \
             price covers"
        );
        let above = BudgetHolder {
            above: true,
            ..own(100_000)
        };
        assert_eq!(
            budget_cap(&above, spent(100_000), None)
                .unwrap_err()
                .to_string(),
            format!(
                "task {}, which this task is under, and the tasks under it, with this attempt's \
                 planning, spent that task's profile's budget: $0.1000 of $0.1000 at the \
                 daemon's prices",
                above.task_id
            )
        );
        assert!(
            budget_cap(&own(100_003), spent(100_000), Some(&price)).is_err(),
            "3 millionths buy no token at 4"
        );
        assert!(
            budget_cap(&own(100_000), spent(100_000), None).is_err(),
            "spent, unpriced"
        );
    }

    /// A retry after an attempt that spent half of what was left moves one
    /// more link up the escalation chain, or is refused when the rest cannot
    /// pay for it there (I-053 S4).
    #[tokio::test]
    async fn a_spend_heavy_retry_escalates_further_or_stops() {
        let chain = |big_dollars_per_million: f64| {
            let mut build = openai_profile("build", "", None);
            build.escalate = Some("mid".into());
            let mut mid = openai_profile("mid", "", None);
            mid.escalate = Some("big".into());
            let big = openai_profile("big", "", None);
            let price = |dollars: f64| ModelPrice {
                input: dollars,
                output: dollars,
                cached_input: None,
                cache_write: None,
            };
            ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(OfflineBackend),
                Arc::new(InMemoryRepository::new()),
                "offline".into(),
                "mock".into(),
                None,
                Some(32_000),
                HashMap::from([
                    ("build".to_owned(), build),
                    ("mid".to_owned(), mid),
                    ("big".to_owned(), big),
                ]),
            )
            .with_prices(Arc::new(PriceTable {
                as_of: None,
                models: std::collections::BTreeMap::from([
                    ("mid-model".to_owned(), price(1.0)),
                    ("big-model".to_owned(), price(big_dollars_per_million)),
                    ("dear-model".to_owned(), price(100.0)),
                ]),
            }))
        };
        let mut retry = task(&["docs/a.md"]);
        retry.agent_profile = Some("build".into());
        retry.retry_feedback = vec!["the review found a criterion unmet".into()];
        // 100,000 tokens on mid at $1 a million: $0.10.
        let last = AttemptUsage {
            model: Some("mid-model".into()),
            model_calls: 1,
            input_tokens: 100_000,
            // A review on a dear model ($0.50): not part of the estimate.
            review_tokens: 5_000,
            review_call: Some(koteli_core::usage::ModelCall {
                model: "dear-model".into(),
                input_tokens: 5_000,
                output_tokens: 0,
                cached_input_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
            }),
            ..AttemptUsage::default()
        };

        let light = chain(0.5);
        light
            .escalate_for_spend_with(&retry, &last, 1_000_000)
            .await
            .unwrap();
        assert_eq!(
            light.resolve_task_backend(&retry).await.unwrap().model,
            "mid-model",
            "$0.10 of $1.10 is light"
        );

        let heavy = chain(0.5);
        heavy
            .escalate_for_spend_with(&retry, &last, 100_000)
            .await
            .unwrap();
        assert_eq!(
            heavy.resolve_task_backend(&retry).await.unwrap().model,
            "big-model",
            "$0.10 of $0.20 is half"
        );

        let dear = chain(10.0);
        let refused = dear
            .escalate_for_spend_with(&retry, &last, 100_000)
            .await
            .unwrap_err();
        assert!(
            matches!(
                refused,
                ApplicationBehaviorCreationError::CannotAffordRetry {
                    left_micro_usd: 100_000,
                    estimate_micro_usd: 1_000_000,
                    ..
                }
            ),
            "{refused}"
        );
        assert!(
            creation_error(refused)
                .downcast_ref::<BudgetRefusal>()
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_profiles_spend_budget_caps_or_refuses_its_tasks_attempts() {
        let mut budgeted = openai_profile("build", "", None);
        budgeted.provider = "mock".into();
        budgeted.model = "offline".into();
        budgeted.budget_usd = Some(1.0);
        let build = |prices: PriceTable| {
            ApplicationBehaviorFactory::with_profiles_and_context(
                Arc::new(OfflineBackend),
                Arc::new(InMemoryRepository::new()),
                "offline".into(),
                "mock".into(),
                None,
                Some(32_000),
                HashMap::from([("build".to_owned(), budgeted.clone())]),
            )
            .with_prices(Arc::new(prices))
        };
        let priced = |dollars_per_token: f64| PriceTable {
            as_of: None,
            models: std::collections::BTreeMap::from([(
                // The model the mock provider resolves to, as task status
                // names it.
                "mock-backend".to_owned(),
                ModelPrice {
                    input: dollars_per_token * 1_000_000.0,
                    output: dollars_per_token * 1_000_000.0,
                    cached_input: None,
                    cache_write: None,
                },
            )]),
        };
        let mut docs = assessed(&["docs/a.md"], "build");
        docs.budget.max_tokens = 32_000;

        // Unpriced, the attempt runs uncapped.
        let agent_id = AgentId::new();
        let behavior = build(PriceTable::default())
            .create_application_behavior(&docs, agent_id)
            .await
            .expect("an unpriced model builds");
        let mut mailbox = koteli_core::message::Mailbox::new(agent_id);
        assert!(
            behavior
                .execute(&mut mailbox, &EventBus::new())
                .await
                .is_ok()
        );

        // $1 at $1 a token buys one token, which the first answer passes.
        let agent_id = AgentId::new();
        let behavior = build(priced(1.0))
            .create_application_behavior(&docs, agent_id)
            .await
            .expect("one token is left");
        let mut mailbox = koteli_core::message::Mailbox::new(agent_id);
        let capped = behavior.execute(&mut mailbox, &EventBus::new()).await;
        assert!(
            matches!(
                capped,
                Err(koteli_shared::error::SystemError::Task(
                    koteli_shared::error::TaskError::BudgetExceeded { limit: 1, .. }
                ))
            ),
            "the capped attempt stops at its token limit: {capped:?}"
        );

        let refusal = BehaviorFactory::create_behavior(&build(priced(2.0)), &docs, AgentId::new())
            .await
            .err()
            .expect("a dearer token than the budget refuses the attempt");
        assert!(
            refusal.downcast_ref::<BudgetRefusal>().is_some(),
            "the runtime records the refusal as a budget failure"
        );
        let other = BehaviorFactory::create_behavior(
            &build(PriceTable::default()),
            &assessed(&["docs/a.md"], "missing"),
            AgentId::new(),
        )
        .await
        .err()
        .expect("an unknown profile fails");
        assert!(other.downcast_ref::<BudgetRefusal>().is_none(), "{other}");
        let error = build(priced(2.0))
            .create_application_behavior(&docs, AgentId::new())
            .await
            .err()
            .expect("a dearer token than the budget refuses the attempt");
        assert_eq!(refusal.to_string(), error.to_string());
        assert_eq!(
            error.to_string(),
            "this task's attempts and the tasks under it, with this attempt's planning, spent \
             its profile's budget: $0.0000 of $1.0000 at the daemon's prices"
        );
    }

    #[test]
    fn a_tasks_budgets_are_its_own_and_those_of_every_budgeted_task_above_it() {
        let named = |profile: Option<&str>, parent: Option<TaskId>| {
            let mut task = task(&["docs/a.md"]);
            task.agent_profile = profile.map(str::to_owned);
            task.parent = parent;
            task
        };
        let root = named(Some("lead"), None);
        let middle = named(Some("plain"), Some(root.id));
        let leaf = named(Some("build"), Some(middle.id));
        let tasks = HashMap::from([(root.id, &root), (middle.id, &middle), (leaf.id, &leaf)]);
        let budget_of = |name: &str| match name {
            "lead" => Some(2.0),
            "build" => Some(0.25),
            _ => None,
        };

        assert_eq!(
            budget_holders(&leaf, |id| tasks.get(&id).copied(), budget_of),
            [
                BudgetHolder {
                    task_id: leaf.id,
                    above: false,
                    budget_micro_usd: 250_000,
                },
                BudgetHolder {
                    task_id: root.id,
                    above: true,
                    budget_micro_usd: 2_000_000,
                },
            ]
        );
        assert_eq!(
            budget_holders(&middle, |id| tasks.get(&id).copied(), budget_of),
            [BudgetHolder {
                task_id: root.id,
                above: true,
                budget_micro_usd: 2_000_000,
            }]
        );
        assert!(budget_holders(&leaf, |_| None, |_| None).is_empty());

        // A parent cycle in a broken record ends the walk.
        let mut first = named(Some("lead"), None);
        let second = named(Some("lead"), Some(first.id));
        first.parent = Some(second.id);
        let cycle = HashMap::from([(first.id, &first), (second.id, &second)]);
        assert_eq!(
            budget_holders(&first, |id| cycle.get(&id).copied(), budget_of).len(),
            2
        );
    }

    #[test]
    fn the_tightest_budget_caps_the_attempt_and_any_spent_one_refuses_it() {
        let holder = |above, budget_micro_usd| BudgetHolder {
            task_id: TaskId::new(),
            above,
            budget_micro_usd,
        };
        let price = ModelPrice {
            input: 1.0,
            output: 1.0,
            cached_input: None,
            cache_write: None,
        };
        let own = holder(false, 500);
        let above = holder(true, 2_000);
        let holders = [own, above];
        // What was spent under each holder's task, by budget.
        let spent_by = |own: u64, above: u64| {
            move |holder: &BudgetHolder| Cost {
                micro_usd: if holder.above { above } else { own },
                unpriced_tokens: 0,
            }
        };

        let (cap, from, spent) = tightest_cap(&holders, spent_by(100, 300), Some(&price))
            .unwrap()
            .expect("priced");
        assert_eq!((cap, from.above, spent.micro_usd), (400, false, 100));
        let (cap, from, _) = tightest_cap(&holders, spent_by(0, 1_900), Some(&price))
            .unwrap()
            .expect("priced");
        assert_eq!(
            (cap, from.above),
            (100, true),
            "the tree above has less left"
        );
        assert!(
            tightest_cap(&holders, spent_by(0, 0), None)
                .unwrap()
                .is_none(),
            "unpriced"
        );

        let error = tightest_cap(&holders, spent_by(0, 2_000), Some(&price)).unwrap_err();
        assert!(
            matches!(
                error,
                ApplicationBehaviorCreationError::SpentMoney { holder: Some(id), .. }
                    if id == holders[1].task_id
            ),
            "a spent budget above refuses though the task's own has money left: {error:?}"
        );
    }

    #[tokio::test]
    async fn each_rejected_attempt_escalates_one_profile_along_the_chain() {
        let escalating = |name: &str, to: Option<&str>| {
            let mut profile = openai_profile(name, &format!("{name} prompt"), None);
            profile.escalate = to.map(str::to_owned);
            (name.to_owned(), profile)
        };
        let factory = factory(
            Arc::new(InMemoryRepository::new()),
            HashMap::from([
                escalating("build", Some("strong")),
                escalating("strong", Some("strongest")),
                escalating("strongest", Some("build")),
            ]),
        );
        let mut task = assessed(&["src/lib.rs"], "build");

        let mut models = Vec::new();
        for _ in 0..4 {
            let resolved = factory.resolve_task_backend(&task).await.unwrap();
            assert_eq!(resolved.prompt.as_deref(), Some("build prompt"));
            models.push(resolved.model);
            task.retry_feedback.push("failed validation".into());
        }

        assert_eq!(
            models,
            [
                "build-model",
                "strong-model",
                "strongest-model",
                "strongest-model"
            ],
            "one link per rejected attempt; the loop back to build stops the chain"
        );
    }

    #[tokio::test]
    async fn escalation_starts_at_the_risk_profile() {
        let mut high = openai_profile("high-risk", "", None);
        high.escalate = Some("strongest".into());
        let factory = factory(
            Arc::new(InMemoryRepository::new()),
            HashMap::from([
                ("build".into(), openai_profile("build", "", None)),
                ("high-risk".into(), high),
                ("strongest".into(), openai_profile("strongest", "", None)),
            ]),
        );
        let mut task = assessed(&["src/auth/session.rs"], "build");
        assert_eq!(factory.model_profile(&task), Some("high-risk"));

        task.retry_feedback.push("failed validation".into());
        assert_eq!(factory.model_profile(&task), Some("strongest"));
        assert_eq!(
            factory.resolve_task_backend(&task).await.unwrap().model,
            "strongest-model"
        );
    }

    #[tokio::test]
    async fn a_risk_profile_that_cannot_be_built_fails_the_task() {
        let mut broken = openai_profile("high-risk", "", None);
        broken.provider = "no-such-provider".into();
        let factory = factory(
            Arc::new(InMemoryRepository::new()),
            HashMap::from([
                ("build".into(), openai_profile("build", "", None)),
                ("high-risk".into(), broken),
            ]),
        );

        let error = factory
            .resolve_task_backend(&assessed(&["src/auth/session.rs"], "build"))
            .await
            .err()
            .expect("a broken risk profile is an error, not the task's own model");

        assert!(error.to_string().contains("\"high-risk\""), "{error}");
    }

    #[tokio::test]
    async fn unknown_profile_is_preserved_as_a_typed_public_boundary_error() {
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let factory = factory(repository, HashMap::new());

        let error = match factory.resolve_chat_backend(Some("missing")).await {
            Ok(_) => panic!("unknown profile unexpectedly resolved"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            ChatBackendResolutionError::Profile(ProfileResolutionError::UnknownProfile(name))
                if name == "missing"
        ));
    }

    /// A read-only role and a thinking model, as `agents.toml` would declare
    /// them.
    fn role_and_thinker() -> HashMap<String, AgentProfile> {
        let mut role = openai_profile("ask", "answer only", Some(16_000));
        role.tool_permissions = ToolPermissions {
            read: true,
            write: false,
            bash: false,
            web: false,
        };
        let mut thinker = openai_profile("powerful", "the thinker's prompt", Some(200_000));
        thinker.tool_permissions = ToolPermissions {
            read: true,
            write: true,
            bash: true,
            web: true,
        };
        thinker.reasoning = vec![ReasoningEffort::Low, ReasoningEffort::High];
        HashMap::from([("ask".into(), role), ("powerful".into(), thinker)])
    }

    #[tokio::test]
    async fn a_model_override_answers_with_its_model_and_keeps_the_roles_tools_and_prompt() {
        let factory = factory(Arc::new(InMemoryRepository::new()), role_and_thinker());

        let resolved = factory
            .resolve_chat_backend_for(Some("ask"), Some("powerful"), Some(ReasoningEffort::High))
            .await
            .unwrap();

        assert_eq!(resolved.model, "powerful-model");
        assert_eq!(resolved.context_window, Some(200_000));
        assert_eq!(resolved.prompt.as_deref(), Some("answer only"));
        assert_eq!(
            resolved.permissions,
            Some(ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: false,
            }),
            "the model's broader tools never reach the turn"
        );

        let plain = factory
            .resolve_chat_backend_for(Some("ask"), None, None)
            .await
            .unwrap();
        assert_eq!(plain.model, "ask-model");
        assert_eq!(plain.context_window, Some(16_000));
    }

    /// I-083 F31: whether the answering model runs locally, which gives a
    /// delegated task the longer limits.
    #[tokio::test]
    async fn a_profile_on_a_local_provider_resolves_as_local() {
        let mut studio = openai_profile("studio", "", None);
        studio.provider = "lm-studio".into();
        studio.api_key = String::new();
        studio.base_url = Some("http://127.0.0.1:9/v1".into());
        let profiles = HashMap::from([
            ("build".into(), openai_profile("build", "", None)),
            ("studio".into(), studio),
        ]);
        let factory = factory(Arc::new(InMemoryRepository::new()), profiles);

        let local = factory
            .resolve_chat_backend_for(Some("build"), Some("studio"), None)
            .await
            .unwrap();
        let cloud = factory
            .resolve_chat_backend_for(Some("build"), None, None)
            .await
            .unwrap();

        assert!(local.local);
        assert!(!cloud.local);
    }

    #[tokio::test]
    async fn an_undeclared_level_or_unknown_model_profile_is_refused() {
        let factory = factory(Arc::new(InMemoryRepository::new()), role_and_thinker());

        let undeclared = factory
            .resolve_chat_backend_for(Some("ask"), Some("powerful"), Some(ReasoningEffort::Medium))
            .await
            .err()
            .expect("medium is not declared");
        assert!(matches!(
            &undeclared,
            ChatBackendResolutionError::UndeclaredReasoning { profile, level }
                if profile == "powerful" && *level == ReasoningEffort::Medium
        ));
        assert!(
            undeclared.to_string().contains("agents.toml"),
            "{undeclared}"
        );

        // The level is checked against the profile that answers, not the role.
        assert!(
            factory
                .resolve_chat_backend_for(Some("ask"), None, Some(ReasoningEffort::Low))
                .await
                .is_err()
        );

        let unknown = factory
            .resolve_chat_backend_for(Some("ask"), Some("missing"), None)
            .await
            .err()
            .expect("an unknown model profile");
        assert!(matches!(
            unknown,
            ChatBackendResolutionError::Profile(ProfileResolutionError::UnknownProfile(name))
                if name == "missing"
        ));

        // `off` asks for nothing, so every profile accepts it.
        assert!(
            factory
                .resolve_chat_backend_for(Some("ask"), None, Some(ReasoningEffort::Off))
                .await
                .is_ok()
        );
    }
}
