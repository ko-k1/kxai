//! Application-owned daemon runtime assembly.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use koteli_core::agent::AgentProfile;
use koteli_core::event::EventBus;
use koteli_core::execution::CheckpointStore;
use koteli_core::model::SamplingBackend;
use koteli_core::repository::Repository;
use koteli_core::runtime::Runtime;
use koteli_core::scheduler::Scheduler;
use koteli_core::snapshot_pins::{PinRegistry, PinningRepository};
use koteli_core::staging::StagingRegistry;
use koteli_core::validation::{ChangeCheck, ProjectCheck, ValidationPipeline};
use koteli_core::workflow::WorkflowDriver;
use koteli_infrastructure::checkpoint_store::FileCheckpointStore;
use koteli_infrastructure::event_journal::FileEventJournal;
use koteli_infrastructure::execution_store::{FileExecutionStore, project_runtime_dir};
use koteli_infrastructure::model::provider;
use koteli_infrastructure::process::{AgentShellMode, OciSandboxRunner};
use koteli_infrastructure::repository::{
    FilesystemRepository, InMemoryRepository, RecoveryOutcome,
};
use koteli_infrastructure::secret_mask::SecretMasker;
use koteli_infrastructure::task_record_store::FileTaskRecordStore;
use koteli_infrastructure::tools::{AgentIgnorePolicy, AgentIgnoreRepository};
use koteli_infrastructure::undo_journal::FileUndoJournal;
use koteli_infrastructure::usage_log::JsonlUsageLog;
use koteli_infrastructure::validation::{
    BaselineValidationPipeline, CommandValidationPipeline, ValidationConfig,
};
use koteli_infrastructure::workflow::TransactionalWorkflowDriver;
use koteli_protocol::ProviderReadinessState;
use koteli_shared::error::{ProviderErrorKind, RepoError};
use koteli_shared::id::TaskId;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::ApplicationBehaviorFactory;
use crate::agent::{
    PlanKeepingStore, PlanLog, Resumes, ReviewingPipeline, RuntimeInstallError, RustPublicItems,
};
use crate::code_graph::CodeGraphService;
use crate::workspace::WorkspaceService;

use super::config::ResolvedDaemonConfig;
use super::provider_health::{
    HealthTrackingBackend, ProviderHealth, UnavailableBackend, initial_status,
};
use super::{
    AgentWorkspaceSettings, ChatApprovals, ChatService, CodingTaskPipeline, DaemonApplication,
    DaemonStatusSettings, EventService, Unattended,
};

pub struct DaemonRuntime {
    application: Arc<DaemonApplication>,
    runtime_task: Option<JoinHandle<()>>,
    /// Follows the tasks resumed at start until each tells its conversation
    /// how it ended; stopped at shutdown, when the runtime stops them too.
    resume_follower: Option<JoinHandle<()>>,
    /// Each distinct code graph, closed at shutdown so no parse outlives it.
    code_graphs: Vec<CodeGraphService>,
    /// The durable event journal, closed at shutdown so its lock is free
    /// for the next daemon.
    event_journal: Option<Arc<FileEventJournal>>,
}

impl DaemonRuntime {
    pub fn application(&self) -> Arc<DaemonApplication> {
        self.application.clone()
    }

    pub async fn shutdown(mut self) -> Result<(), DaemonRuntimeShutdownError> {
        let runtime_task = self.runtime_task.take();
        if let Some(follower) = self.resume_follower.take() {
            follower.abort();
            // WHY ignored: aborting is the only way it ends early, so the
            // join reports only that cancellation.
            let _ = follower.await;
        }
        self.close_code_graphs();
        // WHY after closing: no refresh changes an index while it is stored.
        for graph in &self.code_graphs {
            graph.save().await;
        }
        if let Err(error) = self.application.shutdown().await {
            if let Some(runtime_task) = runtime_task {
                runtime_task.abort();
                let _ = runtime_task.await;
            }
            if let Some(journal) = &self.event_journal {
                journal.close();
            }
            return Err(DaemonRuntimeShutdownError::Request(error.to_string()));
        }
        // WHY done here without one: a default daemon builds no task runtime
        // (I-098 S5).
        let Some(mut runtime_task) = runtime_task else {
            if let Some(journal) = &self.event_journal {
                journal.close();
            }
            return Ok(());
        };

        let stopped = tokio::time::timeout(Duration::from_secs(5), &mut runtime_task).await;
        if let Some(journal) = &self.event_journal {
            journal.close();
        }
        match stopped {
            Ok(join) => join.map_err(DaemonRuntimeShutdownError::Join),
            Err(_) => {
                runtime_task.abort();
                let _ = runtime_task.await;
                Err(DaemonRuntimeShutdownError::Timeout)
            }
        }
    }

    fn close_code_graphs(&self) {
        for graph in &self.code_graphs {
            graph.close();
        }
    }
}

impl Drop for DaemonRuntime {
    fn drop(&mut self) {
        self.close_code_graphs();
        if let Some(task) = &self.runtime_task {
            task.abort();
        }
        if let Some(follower) = &self.resume_follower {
            follower.abort();
        }
        if let Some(journal) = &self.event_journal {
            journal.close();
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonRuntimeShutdownError {
    #[error("runtime rejected shutdown: {0}")]
    Request(String),
    #[error("runtime task failed during shutdown: {0}")]
    Join(#[source] tokio::task::JoinError),
    #[error("runtime task did not stop within the shutdown deadline")]
    Timeout,
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonBootstrapError {
    #[error("failed to initialize repository: {0}")]
    Repository(#[from] RepoError),
    #[error("this daemon's node identity cannot be used: {0}")]
    Node(String),
    #[error("failed to load agent access policy: {0}")]
    AgentIgnore(String),
    #[error("failed to activate agent shell sandbox: {0}")]
    AgentSandbox(String),
    #[error("failed to set up sandboxed validation: {0}")]
    ValidationSandbox(String),
    #[error("failed to install the runtime: {0}")]
    RuntimeInstall(#[from] RuntimeInstallError),
    #[error("failed to set up image generation: {0}")]
    ImageGeneration(String),
    #[error("failed to open the event journal: {0}")]
    EventJournal(#[from] koteli_infrastructure::event_journal::FileEventJournalError),
    #[error("agent profiles cannot be used: {0}")]
    AgentProfiles(String),
}

/// Undo, or keep when complete, every commit or rollback a crash interrupted
/// that staged under `root` (commits recorded in `store_dir`), logging what
/// each became.
async fn recover_interrupted_commits(
    root: &Path,
    store_dir: &Path,
) -> Result<(), DaemonBootstrapError> {
    for recovered in FilesystemRepository::recover_interrupted_with_store(root, store_dir).await? {
        match recovered.outcome {
            RecoveryOutcome::Empty => warn!(
                transaction = %recovered.id,
                "removed an interrupted transaction that had not changed the project"
            ),
            RecoveryOutcome::AlreadyCommitted { proposal } => warn!(
                transaction = %recovered.id,
                %proposal,
                "an interrupted commit had been recorded; kept it and removed its leftovers"
            ),
            RecoveryOutcome::RolledBack { proposal, restored } => warn!(
                transaction = %recovered.id,
                %proposal,
                restored = ?restored,
                "undid a commit a crash interrupted; the project is as it was before it"
            ),
            RecoveryOutcome::RollbackFinished { snapshot } => warn!(
                transaction = %recovered.id,
                %snapshot,
                "an interrupted rollback had installed every file; kept it and removed its leftovers"
            ),
            RecoveryOutcome::RollbackUndone { snapshot, restored } => warn!(
                transaction = %recovered.id,
                %snapshot,
                restored = ?restored,
                "undid a rollback a crash interrupted; the project is as it was before it"
            ),
        }
    }
    Ok(())
}

/// Whether `a` and `b` name one directory, compared canonically when both
/// exist.
fn same_directory(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The daemon's event bus: journaled to files under the runtime home when
/// the daemon binary set one (I-003), else in memory; secrets masked either
/// way ([durable journal](../../../../docs/core/event-system.md#durable-journal-design)).
fn event_bus(
    config: &ResolvedDaemonConfig,
) -> Result<(EventBus, Option<Arc<FileEventJournal>>), DaemonBootstrapError> {
    let (bus, journal) = match &config.execution_home {
        Some(home) => {
            let dir = FileEventJournal::dir_for_project(home, &config.project_root);
            let journal = Arc::new(FileEventJournal::open(&dir, config.events)?);
            info!(dir = %dir.display(), "event journal opened");
            (EventBus::with_journal(journal.clone()), Some(journal))
        }
        None => (EventBus::new(), None),
    };
    let masker = SecretMasker::new(known_secrets(config));
    Ok((
        bus.with_record_mask(Arc::new(move |record| masker.mask_record(record))),
        journal,
    ))
}

/// The API keys this daemon is configured with, to mask by exact value.
fn known_secrets(config: &ResolvedDaemonConfig) -> Vec<String> {
    let mut keys: Vec<String> = [
        config.llm_api_key.clone(),
        provider::resolve_api_key(&config.llm_provider, config.llm_api_key.clone()),
        std::env::var("KOTELI_LLM_API_KEY").ok(),
    ]
    .into_iter()
    .flatten()
    .collect();
    keys.extend(
        koteli_infrastructure::agent_profiles::load_user_agent_profiles()
            .values()
            .filter_map(|profile| provider::resolve_api_key_reference(&profile.api_key)),
    );
    keys
}

pub async fn bootstrap_daemon_runtime(
    config: &ResolvedDaemonConfig,
) -> Result<DaemonRuntime, DaemonBootstrapError> {
    // WHY first: a missing key or model in `[image]` stops the daemon with
    // the reason before anything is spawned, rather than surfacing on a
    // turn's first image.
    let image_generation = config
        .image
        .as_ref()
        .map(|image| {
            koteli_infrastructure::model::image::image_generator(image)
                .map(crate::chat_tools::image::ImageGeneration)
                .map_err(DaemonBootstrapError::ImageGeneration)
        })
        .transpose()?;
    let (event_bus, event_journal) = event_bus(config)?;
    let event_bus = Arc::new(event_bus);
    // WHY one flag: the old pipeline (the task runtime, its validation and
    // review, checkpoints, the plan log's records, the project memory) and
    // the world it keeps are built only when chat turns can delegate to it
    // (I-098 S5, findings C1 and D1).
    let coding = config.subagents.run_coding_task;

    let configured_model = config
        .llm_model
        .clone()
        .or_else(|| provider::provider_default_model(&config.llm_provider).map(str::to_owned));
    // WHY the daemon starts with no model (I-088 S1): a client must still
    // connect to log in and pick one, and a turn that names a model runs.
    let no_model = config.llm_provider.trim().is_empty();
    let missing_api_key = !no_model
        && provider::provider_needs_api_key(&config.llm_provider)
        && provider::resolve_api_key(&config.llm_provider, config.llm_api_key.clone()).is_none()
        && std::env::var("KOTELI_LLM_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .is_none();
    let provider_health = Arc::new(ProviderHealth::new(if no_model {
        // WHY `invalid_config`: an existing state, so an older client reads
        // the status; its message is the setup line.
        initial_status(
            String::new(),
            None,
            ProviderReadinessState::InvalidConfig,
            Some(ProviderErrorKind::Auth),
            Some(super::models::no_model_line(&[])),
        )
    } else {
        initial_status(
            config.llm_provider.clone(),
            configured_model.clone(),
            if missing_api_key {
                ProviderReadinessState::MissingApiKey
            } else {
                ProviderReadinessState::Configured
            },
            missing_api_key.then_some(ProviderErrorKind::Auth),
            missing_api_key.then(|| {
                format!(
                    "API key required for '{}'. Provide --llm-api-key or set KOTELI_LLM_API_KEY",
                    config.llm_provider
                )
            }),
        )
    }));

    let (backend, model_name) = if no_model {
        info!("no model is set up; a turn runs only on a model it names");
        // INVARIANT: never called by a turn, which the backend registry
        // refuses first (`NoModel`); it answers anything else with the
        // setup line as a terminal error, unwrapped so no call marks the
        // status as a failed provider.
        let unavailable: Arc<dyn SamplingBackend> = Arc::new(UnavailableBackend::new(
            String::new(),
            ProviderErrorKind::Auth,
            super::models::no_model_line(&[]),
        ));
        (unavailable, String::new())
    } else {
        let created =
            create_default_backend(config, configured_model, missing_api_key, &provider_health)
                .await;
        info!(
            "using LLM provider '{}' with model '{}'",
            config.llm_provider, created.1
        );
        created
    };

    let state = match &config.execution_home {
        Some(home) => super::StateRoot::home(home),
        None => super::StateRoot::temporary()?,
    };
    let repository: Arc<dyn Repository> = match config.repository_mode {
        super::RepositoryMode::Project => {
            let path = config
                .repo_path
                .as_ref()
                .expect("project repository mode resolves a repository path");
            info!("using filesystem repository: {}", path.display());
            // WHY here: the event journal's lock (taken above) keeps a second
            // daemon off this project, and no repository instance exists yet,
            // so no commit can be in flight while an interrupted one is undone.
            let store_dir = state.open_store_dir(path)?;
            recover_interrupted_commits(path, &store_dir).await?;
            // WHY the project root too: every chat turn stages its commits
            // there, wherever in the project it is rooted, and `repo_path`
            // may name another directory.
            if !same_directory(path, &config.project_root) {
                let project_store = state.open_store_dir(&config.project_root)?;
                recover_interrupted_commits(&config.project_root, &project_store).await?;
            }
            let repository: Arc<dyn Repository> =
                Arc::new(FilesystemRepository::try_create_with_store(
                    path.clone(),
                    store_dir,
                    config.sandbox,
                )?);
            let policy = Arc::new(
                AgentIgnorePolicy::load(path)
                    .map_err(|error| DaemonBootstrapError::AgentIgnore(error.to_string()))?,
            );
            Arc::new(AgentIgnoreRepository::new(repository, policy))
        }
        super::RepositoryMode::Memory => {
            info!("using in-memory repository");
            Arc::new(InMemoryRepository::new())
        }
    };
    // WHY wrapped here, under everything that commits a task's change:
    // each commit pins what it replaces into the running task workers'
    // overlays first, so their reads stay on one version per model turn.
    let pins = PinRegistry::new();
    let repository: Arc<dyn Repository> =
        Arc::new(PinningRepository::new(repository, pins.clone()));
    let node = crate::peers::DaemonNode::load(config.execution_home.clone(), config.node_rank)
        .map_err(|error| DaemonBootstrapError::Node(error.to_string()))?;
    // WHY made at start only for coding tasks: their workers sign grants
    // (I-058 S2); a default daemon makes one at a peer's first pairing
    // (I-098 S5, finding D2).
    let worker_node = if coding {
        Some(
            node.made()
                .map_err(|error| DaemonBootstrapError::Node(error.to_string()))?,
        )
    } else {
        None
    };
    if let Some(identity) = node.current() {
        info!(node = %identity.node_id, rank = identity.rank, "node identity");
    }
    let grants = crate::grants::GrantRegistry::default();
    let mut change_check: Option<Arc<dyn ChangeCheck>> = None;
    let mut project_check: Option<(Option<Arc<dyn ProjectCheck>>, ValidationConfig)> = None;
    let validation_config = ValidationConfig {
        cold_timeout: config.validation.cold_timeout,
        ..ValidationConfig::default()
    };
    let validation: Option<Arc<dyn ValidationPipeline>> = match config.repository_mode {
        // WHY only the checks' configuration: a turn in place runs them
        // where its `bash` runs (ADR-0025 Decision 5), with no pipeline.
        super::RepositoryMode::Project if !coding => {
            project_check = Some((None, validation_config));
            None
        }
        super::RepositoryMode::Project => {
            let mut pipeline = CommandValidationPipeline::new(
                config
                    .repo_path
                    .clone()
                    .expect("project repository mode resolves a repository path"),
                validation_config,
            );
            // WHY only with `execution_home`: the slot holds a full build
            // (gigabytes for a large workspace); only the real daemon puts
            // one under the user's home.
            if let (Some(idle), Some(home)) = (config.validation.idle_slot, &config.execution_home)
            {
                evict_idle_validation_slots(home.join("runtime"), idle).await;
            }
            if config.validation.cache
                && let Some(home) = &config.execution_home
            {
                let slot = project_runtime_dir(home, &config.project_root)
                    .join("validation")
                    .join("slot-0");
                info!(slot = %slot.display(), "validation builds in a warm slot");
                pipeline = pipeline.with_warm_slot(slot);
            }
            pipeline = pipeline.with_grant_tokens(Arc::new(grants.clone()));
            if config.validation.sandbox == super::ValidationSandbox::Firecracker {
                // WHY at start and never a fallback: the user chose to keep
                // a change's code off the host (I-058 S3).
                let settings = config.firecracker.clone().unwrap_or(
                    koteli_infrastructure::process::firecracker::FirecrackerSettings {
                        binary: std::path::PathBuf::from("firecracker"),
                        kernel: std::path::PathBuf::new(),
                        rootfs: std::path::PathBuf::new(),
                        vcpus: 2,
                        memory_mib: 2048,
                    },
                );
                let runner =
                    koteli_infrastructure::process::firecracker::FirecrackerRunner::detect(
                        settings,
                        Path::new("/dev/kvm"),
                    )
                    .map_err(|missing| {
                        DaemonBootstrapError::ValidationSandbox(format!(
                            "[validation] sandbox = \"firecracker\" cannot run here: {}",
                            missing.join("; ")
                        ))
                    })?;
                info!("validation checks run in Firecracker microVMs");
                pipeline = pipeline.with_firecracker(runner);
            }
            if config.validation.sandbox == super::ValidationSandbox::Oci {
                // WHY at start: a runtime, image, or toolchain that cannot
                // build would otherwise fail every delegated task; the
                // daemon refuses with the reason instead, and never falls
                // back to building on the host.
                let sandbox = config.agent_sandbox.as_ref().ok_or_else(|| {
                    DaemonBootstrapError::ValidationSandbox(
                        "validation.sandbox = \"oci\" requires [agent_sandbox]".into(),
                    )
                })?;
                let runner = OciSandboxRunner::detect(sandbox).map_err(|error| {
                    DaemonBootstrapError::ValidationSandbox(format!(
                        "validation.sandbox = \"oci\": {error}"
                    ))
                })?;
                pipeline = pipeline.with_container(runner);
                pipeline.check_container().await.map_err(|error| {
                    DaemonBootstrapError::ValidationSandbox(format!(
                        "validation.sandbox = \"oci\": {error}"
                    ))
                })?;
                info!("validation builds in the OCI sandbox");
            }
            let pipeline = Arc::new(pipeline.with_public_items(Arc::new(RustPublicItems)));
            // WHY the same pipeline: worker checks and validations take
            // turns in its one slot, so each reuses the other's build.
            if pipeline.checks_changes() {
                change_check = Some(pipeline.clone());
            }
            // WHY the same pipeline: a chat turn's check takes its turn in
            // the one slot too, and reuses the build (I-085 S3).
            project_check = Some((Some(pipeline.clone()), pipeline.config().clone()));
            Some(pipeline as Arc<dyn ValidationPipeline>)
        }
        super::RepositoryMode::Memory => {
            coding.then(|| Arc::new(BaselineValidationPipeline) as Arc<dyn ValidationPipeline>)
        }
    };
    // WHY wrapped here: a high-risk change gets its independent review after
    // these checks; the reviewer's models come from the behavior factory,
    // installed below once it exists.
    let reviewing = validation.map(|validation| {
        let mut reviewing = ReviewingPipeline::new(validation, repository.clone());
        // WHY the task repository, as for workers: the change under review
        // was made there under its conventions; in memory mode no directory
        // holds it.
        if let Some(task_root) = &config.repo_path {
            reviewing = reviewing.with_project_instructions(task_root.clone());
        }
        Arc::new(reviewing)
    });
    // One registry: the pipeline registers each delegation's human, and the
    // workflow's completion gate asks them.
    let unattended = Unattended::new(config.conversations);
    let approvals = ChatApprovals::default()
        .with_events(event_bus.clone())
        .with_unattended(unattended.clone());
    // One registry: an implementer's sub-tasks stage their change through
    // the workflow, and the implementer takes it into its own commit.
    let staging = Arc::new(StagingRegistry::default());

    let mut profiles = koteli_infrastructure::agent_profiles::load_user_agent_profiles();
    refuse_reserved_profile_names(&profiles)?;
    for profile in profiles.values_mut() {
        inherit_daemon_model(profile, config);
    }
    // WHY taken now: the profiles move into the behavior factory, and the
    // workflow commits each task at its profile's level (I-056 S4).
    let profile_consistency: HashMap<String, koteli_core::workflow::ConsistencyLevel> = profiles
        .iter()
        .filter_map(|(name, profile)| Some((name.clone(), profile.consistency?)))
        .collect();
    if !profiles.is_empty() {
        info!("loaded {} agent profiles", profiles.len());
    }
    if profiles
        .values()
        .any(|profile| profile.tool_permissions.bash)
    {
        match config
            .agent_shell
            .as_ref()
            .map(|shell| shell.mode)
            .unwrap_or_default()
        {
            AgentShellMode::Disabled => {
                return Err(DaemonBootstrapError::AgentSandbox(
                    "bash-enabled profile requires [agent_shell].mode = \"host\" or \"oci\"".into(),
                ));
            }
            AgentShellMode::Oci => {
                let sandbox = config.agent_sandbox.as_ref().ok_or_else(|| {
                    DaemonBootstrapError::AgentSandbox(
                        "[agent_sandbox].image is required for OCI shell mode".into(),
                    )
                })?;
                OciSandboxRunner::detect(sandbox)
                    .map_err(|error| DaemonBootstrapError::AgentSandbox(error.to_string()))?;
            }
            AgentShellMode::Host => {}
        }
    }
    let code_graph = code_graph_of(config, &config.project_root);
    let task_graph = task_code_graph(config, &code_graph);
    let code_graphs: Vec<CodeGraphService> = std::iter::once(code_graph.clone())
        .chain(
            task_graph
                .clone()
                .filter(|graph| !graph.is_same(&code_graph)),
        )
        .collect();
    // WHY only with `execution_home`: checkpoints hold whole conversations;
    // only the real daemon writes them under the user's home.
    let kept_home = config.execution_home.as_ref().filter(|_| coding);
    let checkpoints = kept_home
        .map(|home| Arc::new(FileCheckpointStore::for_project(home, &config.project_root)));
    let resumes = checkpoints.clone().map_or_else(Resumes::default, |store| {
        Resumes::new(store as Arc<dyn CheckpointStore>, repository.clone())
    });
    // WHY before the factory: compiled worker context states the world's
    // version (I-060 S2). WHY on the pin registry: every commit, task or chat turn, passes it,
    // so the world version counts them all (I-055).
    let world = kept_home.map(|home| {
        let store = Arc::new(
            koteli_infrastructure::world_store::FileWorldStore::for_project(
                home,
                &config.project_root,
            ),
        );
        crate::world::WorldService::new(store.clone(), store, repository.clone())
    });
    if let Some(world) = &world {
        // WHY logged: without its version each attempt records 0 until the
        // first commit, which is wrong but harmless.
        if let Err(error) = world.load_version().await {
            warn!(%error, "the world's version could not be read at start");
        }
        // WHY at start: edits made while no daemon ran are seen before any
        // worker or reviewer is told the world's facts (I-061 S2).
        if let Err(error) = world.observe_all().await {
            warn!(%error, "edits made outside koteli could not be observed at start");
        }
        pins.set_world_observer(Arc::new(world.clone()));
    }
    // WHY before the factory: workers read the project memory the runtime's
    // task record store writes (I-054), one store for both.
    let memory: Option<Arc<dyn koteli_core::memory::MemoryStore>> = kept_home.map(|home| {
        Arc::new(
            koteli_infrastructure::memory_store::FileMemoryStore::for_project(
                home,
                &config.project_root,
            ),
        ) as Arc<dyn koteli_core::memory::MemoryStore>
    });
    // WHY one catalog: `model.list` and a turn that names `provider/model`
    // must agree on which providers are usable and how each is called;
    // built before the factory so a delegated task runs on its turn's model.
    let model_catalog = Arc::new(super::ModelCatalogService::new(
        super::DaemonProvider {
            provider: config.llm_provider.clone(),
            model: config.llm_model.clone(),
            api_key: config.llm_api_key.clone(),
            base_url: config.llm_base_url.clone(),
        },
        config.execution_home.clone(),
    ));
    let behaviors = create_behavior_factory(
        backend,
        repository.clone(),
        model_name.clone(),
        config,
        profiles,
        task_graph,
        WorkerServices {
            change_check,
            resumes,
            events: event_bus.clone(),
            staging: staging.clone(),
            asker: Arc::new(approvals.clone()),
            memory: memory.clone(),
            node: worker_node.map(|node| (node, grants.clone())),
            world: world.clone(),
            models: model_catalog.clone(),
        },
    );
    let workspaces = WorkspaceService::new(repository.clone()).with_audit(event_bus.clone());
    let events = EventService::new(event_bus.clone());
    let mut resume_candidates = Vec::new();
    let mut runtime_task = None;
    let mut runtime_handle = None;
    let mut coding_tasks = None;
    // WHY only with the review pipeline: it is built only for coding tasks
    // (I-098 S5); without them no scheduler or task runtime is built.
    if let Some(reviewing) = reviewing {
        let validation: Arc<dyn ValidationPipeline> = reviewing.clone();
        // WHY after the factory: the completion gate reads each task's score
        // from the plan log the factory keeps, and a rejected change is
        // measured into it for the retry's score.
        info!(
            level = config.consistency.as_str(),
            "moved files are committed at this consistency level"
        );
        let mut workflow_driver = TransactionalWorkflowDriver::new(repository.clone(), validation)
            .with_consistency(config.consistency, profile_consistency)
            .with_gate(Arc::new(approvals.clone()))
            .with_staging(staging)
            .with_scores(Arc::new(behaviors.plans()))
            .with_rejections(Arc::new(behaviors.plans()));
        // WHY: a moved file whose touched definitions also changed is
        // retried, not merged (I-055 S4); without a world it merges as before.
        if let Some(world) = &world {
            workflow_driver = workflow_driver
                .with_entity_conflicts(Arc::new(world.clone()))
                .with_world_clock(Arc::new(world.clone()))
                .with_entity_lookup(Arc::new(world.clone()));
        }
        let workflow: Arc<dyn WorkflowDriver> = Arc::new(workflow_driver);
        reviewing.install(behaviors.clone(), behaviors.reviews(), behaviors.disputes());
        let mut scheduler = Scheduler::new(config.workers)
            .with_domain_limits(config.domain_limits.clone())
            .with_named_domains(config.named_domains.clone());
        // WHY only over a project on disk: locks are found in the target
        // files; in memory mode every target stays locked whole (I-056 S2).
        if let (super::RepositoryMode::Project, Some(root)) =
            (config.repository_mode, &config.repo_path)
        {
            scheduler = scheduler.with_definition_locks(Arc::new(
                crate::locks::ProjectDefinitionLocks::new(root.clone()),
            ));
        }
        let scheduler = Arc::new(RwLock::new(scheduler));
        let mut runtime = Runtime::new(event_bus.clone(), scheduler, workflow, behaviors.clone())
            .with_spawn_limits(config.spawn_limits)
            .with_pin_registry(&pins);
        if let Some(world) = &world {
            runtime = runtime
                .with_world_clock(Arc::new(world.clone()))
                .with_assumption_world(Arc::new(world.clone()));
        }
        if let Some(home) = kept_home {
            let store = FileExecutionStore::for_project(home, &config.project_root);
            resume_candidates = clear_leftover_snapshots(&store).await;
            let tasks = FileTaskRecordStore::for_project(home, &config.project_root);
            let previous = previous_tasks(&tasks, FINISHED_TASKS_KEPT).await;
            restore_plans(&behaviors.plans(), &previous);
            if let Some(checkpoints) = &checkpoints {
                clear_stale_checkpoints(checkpoints.as_ref(), &previous).await;
                runtime = runtime.with_checkpoint_store(checkpoints.clone());
            }
            runtime = runtime
                .with_execution_store(Arc::new(store))
                .with_task_store(Arc::new(PlanKeepingStore::new(
                    {
                        // WHY innermost: evidence is recorded before the memory
                        // whose supersessions add edges to it (I-055 S3).
                        let tasks: Arc<dyn koteli_core::execution::TaskRecordStore> = match &world {
                            Some(world) => Arc::new(crate::world::EvidenceKeepingStore::new(
                                Arc::new(tasks),
                                world.clone(),
                            )),
                            None => Arc::new(tasks),
                        };
                        match &memory {
                            Some(memory) => {
                                let keeping = crate::memory::MemoryKeepingStore::new(
                                    tasks,
                                    memory.clone(),
                                    workspaces.base(),
                                );
                                Arc::new(match &world {
                                    Some(world) => keeping.with_world(world.clone()),
                                    None => keeping,
                                })
                            }
                            None => tasks,
                        }
                    },
                    behaviors.plans(),
                )))
                .with_usage_log(Arc::new(JsonlUsageLog::for_project(
                    home,
                    &config.project_root,
                )))
                .with_previous_tasks(previous);
        }
        let handle = runtime.handle();
        // WHY: a chat turn's commit has no task outcome to reach the runtime
        // by; the registry hands it over so running workers hear of it.
        pins.set_listener(Arc::new(handle.clone()));
        behaviors.install_runtime(handle.clone())?;
        runtime_task = Some(tokio::spawn(async move { runtime.run().await }));
        // `None` in memory mode, so turns there are not offered delegation.
        coding_tasks = config.repo_path.clone().map(|root| {
            let pipeline = CodingTaskPipeline::new(handle.clone(), events.clone(), root)
                .with_approvals(approvals.clone())
                .with_plans(behaviors.plans())
                .with_reviews(behaviors.reviews())
                .with_resumes(behaviors.resumes())
                .with_tester(config.tester)
                // WHY the factory: the guard reads the coupling each task's plan
                // is compiled from (I-087 S3).
                .with_coupling(behaviors.clone());
            // WHY only with a home: the usage log the limit reads lives there.
            match &config.execution_home {
                Some(home) => pipeline.with_spend_limits(
                    config.spend_limits.clone(),
                    config.prices.clone(),
                    Arc::new(JsonlUsageLog::for_project(home, &config.project_root)),
                    config.named_domains.clone(),
                ),
                None => pipeline,
            }
        });
        runtime_handle = Some(handle);
    }
    // WHY a clone taken here: the chat service takes the pipeline, and a
    // peer's request runs through the same one (I-059 S2).
    let coding_tasks_for_peers = coding_tasks.clone();
    let peer_base = workspaces.base();
    // WHY one: `mcp.list` shows the servers the turns run, not a second set.
    let mcp = koteli_infrastructure::mcp::McpServers::new(
        config.mcp_servers.clone(),
        config.project_root.clone(),
    );
    // WHY the home skills are found in: an extension's skills and servers
    // arrive together, and a runtime that keeps nothing between runs has
    // no extensions (I-097 S3, D45).
    let mcp = match memory_home(config) {
        Some(home) => mcp.with_extensions(home),
        None => mcp,
    };
    // WHY only with a home: an approval must outlive the daemon, and a
    // runtime that keeps nothing between runs reads no project's servers
    // (I-097 S2, D47). The in-process chat keeps the user's decisions where
    // it keeps what the user taught, so an approval is the daemon's too.
    let mcp = Arc::new(
        match config
            .execution_home
            .as_ref()
            .or(config.memory_home.as_ref())
        {
            Some(home) => mcp.with_project_approvals(
                koteli_infrastructure::mcp::ProjectApprovals::for_project(
                    home,
                    &config.project_root,
                ),
            ),
            None => mcp,
        },
    );
    let chat = ChatService::new(
        behaviors.clone(),
        AgentWorkspaceSettings {
            project_root: config.project_root.clone(),
            state,
            shell_mode: config
                .agent_shell
                .as_ref()
                .map(|shell| shell.mode)
                .unwrap_or_default(),
            sandbox: config.agent_sandbox.clone(),
            task_repository_root: config.repo_path.clone(),
            auto_compact_threshold: config.auto_compact_threshold,
            image_generation,
            command_tools: config.command_tools.clone(),
            mcp: mcp.clone(),
            // WHY the pipeline's own configuration: a turn's run counts only
            // when it is the command validation runs (I-081 S3).
            validation_commands: match config.repository_mode {
                super::RepositoryMode::Project => ValidationConfig::default().commands(),
                _ => Vec::new(),
            },
            memory_home: memory_home(config),
        },
        coding_tasks,
        code_graph,
        events.clone(),
    )
    .with_unattended(unattended)
    .with_router(config.router, world.clone())
    .with_default_agent(config.default_agent.clone())
    .with_subagents(config.subagents)
    .with_extra_tools(config.extra_tools.clone())
    .with_turn_context(behaviors.clone());
    let chat = match project_check {
        Some((checks, in_place)) => chat.with_project_checks(checks, in_place),
        None => chat,
    };
    // WHY after the chat service: a gate no turn waits on is announced in
    // its conversation, which the chat service stores (ADR-0017).
    approvals.install_notices(chat.notice_board());
    // WHY only with `execution_home`: records hold earlier file contents;
    // only the real daemon writes them under the user's home.
    let chat = chat.with_models(
        model_catalog.clone(),
        config
            .execution_home
            .as_deref()
            .map(super::DefaultModel::in_home),
    );
    let chat = match &config.execution_home {
        Some(home) => chat.with_undo_store(
            crate::chat_undo::UndoStore::open(FileUndoJournal::for_project(
                home,
                &config.project_root,
            ))
            .await,
        ),
        None => chat,
    };
    // WHY only with a repository on disk: in memory mode task workers read
    // no files a chat turn writes.
    let chat = match &config.repo_path {
        Some(_) => chat.with_snapshot_pins(pins.clone()),
        None => chat,
    };
    // WHY only with `execution_home`: only the real daemon writes under the
    // user's home.
    let graph_store = config
        .execution_home
        .as_ref()
        .map(|home| project_runtime_dir(home, &config.project_root).join(AGENT_GRAPH_FILE));
    let application = DaemonApplication::new(
        runtime_handle,
        events,
        provider_health,
        behaviors,
        workspaces,
        DaemonStatusSettings {
            prices: Arc::new(config.prices.clone()),
            project_root: config.project_root.clone(),
            llm_provider: config.llm_provider.clone(),
            // WHY none when empty: a daemon with no model (I-088 S1) has
            // none for a client to show.
            llm_model: Some(model_name).filter(|model| !model.is_empty()),
            context_window: config.context_window,
            auto_compact: config.auto_compact,
            auto_compact_threshold: config.auto_compact_threshold,
            default_agent: config.default_agent.clone(),
        },
        chat,
    );
    let application = application
        .with_event_journal(event_journal.clone())
        .with_model_catalog(model_catalog)
        .with_mcp(mcp);
    let application = match memory {
        Some(memory) => application.with_memory(memory),
        None => application,
    };
    let application = match memory_home(config) {
        Some(home) => application
            .with_taught_memory(crate::taught_memory::TaughtMemory::new(
                &home,
                &config.project_root,
            ))
            .with_skill_folders(&home, &config.project_root),
        None => application,
    };
    let application = match world {
        Some(world) => application.with_world(world),
        None => application,
    };
    let application = match &config.execution_home {
        Some(home) => application.with_peers(crate::peers::PeerService::new(
            node.clone(),
            home.clone(),
            coding_tasks_for_peers,
            peer_base,
        )),
        None => application,
    };
    let application = match &config.execution_home {
        Some(home) => application.with_idempotency(crate::idempotency::Idempotency::with_store(
            koteli_infrastructure::idempotency_store::IdempotencyStore::in_dir(
                &project_runtime_dir(home, &config.project_root),
            ),
        )),
        None => application,
    };
    let application = application.with_node(node);
    // WHY only when configured: off, nothing reads the journal and nothing
    // connects anywhere (observability design, "Configuration and cost").
    // The endpoint was validated with the config, so only building the
    // HTTP client can fail here; the daemon then runs without export.
    let exporter = config.otlp_endpoint.as_deref().and_then(|endpoint| {
        koteli_infrastructure::otlp::OtlpHttpExporter::new(endpoint)
            .inspect_err(|error| warn!(%error, "trace export not started"))
            .ok()
    });
    let application = match exporter {
        Some(exporter) => application.with_trace_export(exporter),
        None => application,
    };
    let application = Arc::new(match graph_store {
        Some(path) => application.with_graph_store(path),
        None => application,
    });

    // WHY last: only a daemon that started owns graphs to close, so no
    // warm-up outlives a failed bootstrap. Detached, since it must not delay
    // startup; `close` at shutdown ends it between files.
    for graph in &code_graphs {
        drop(graph.warm());
    }
    // WHY after the application exists: a resumed task's end is told to its
    // conversation through the chat service.
    let resume_follower = application.resume_at_start(&resume_candidates).await;
    Ok(DaemonRuntime {
        application,
        runtime_task,
        resume_follower,
        code_graphs,
        event_journal,
    })
}

/// Refuse profiles whose names mean something else to the daemon.
fn refuse_reserved_profile_names(
    profiles: &HashMap<String, koteli_core::agent::AgentProfile>,
) -> Result<(), DaemonBootstrapError> {
    // WHY refused and not skipped: `auto` names auto mode, so a profile of
    // that name could never be chosen, and dropping it silently would leave
    // the user wondering where their role went.
    if profiles.contains_key(koteli_protocol::AUTO_AGENT) {
        return Err(DaemonBootstrapError::AgentProfiles(format!(
            "[agent.{0}] in agents.toml: \"{0}\" names auto mode; rename the profile",
            koteli_protocol::AUTO_AGENT
        )));
    }
    Ok(())
}

/// Fill what `profile` leaves unset from the daemon's own model settings:
/// its context window always, and, when it names no provider, the provider
/// with the model, base URL, and temperature it does not set itself.
///
/// WHY a provider-less profile runs on the daemon's: a role in
/// `agents.toml` (its prompt and tools) need not choose a model, and then
/// answers with the daemon's model: `--llm-provider`, else the one picked
/// last, else none, which the backend registry refuses as `NoModel` (I-088
/// S1; before, `mock`, so a fresh install answered offline). Its key comes
/// from the daemon's too: the registry gives a profile on the daemon's
/// provider the daemon's key when the profile has none.
fn inherit_daemon_model(
    profile: &mut koteli_core::agent::AgentProfile,
    config: &ResolvedDaemonConfig,
) {
    profile.context_window = profile.context_window.or(config.context_window);
    if !profile.provider.trim().is_empty() {
        return;
    }
    profile.provider = config.llm_provider.clone();
    if profile.model.trim().is_empty() {
        profile.model = config.llm_model.clone().unwrap_or_default();
    }
    profile.base_url = profile
        .base_url
        .take()
        .or_else(|| config.llm_base_url.clone());
    profile.temperature = profile.temperature.or(config.llm_temperature);
}

async fn create_default_backend(
    config: &ResolvedDaemonConfig,
    configured_model: Option<String>,
    missing_api_key: bool,
    provider_health: &Arc<ProviderHealth>,
) -> (Arc<dyn SamplingBackend>, String) {
    match provider::create_backend(
        &config.llm_provider,
        config.llm_api_key.clone(),
        config.llm_model.as_deref(),
        config.llm_base_url.as_deref(),
        config.llm_temperature,
    ) {
        Ok((backend, model)) => {
            let raw: Arc<dyn SamplingBackend> = Arc::from(backend);
            (
                Arc::new(HealthTrackingBackend::new(raw, provider_health.clone())),
                model,
            )
        }
        Err(error) => {
            let message = error.to_string();
            let (state, kind) = if missing_api_key {
                (
                    ProviderReadinessState::MissingApiKey,
                    ProviderErrorKind::Auth,
                )
            } else {
                (
                    ProviderReadinessState::InvalidConfig,
                    ProviderErrorKind::InvalidRequest,
                )
            };
            provider_health
                .mark_startup_error(state, kind, message.clone())
                .await;
            let unavailable: Arc<dyn SamplingBackend> = Arc::new(UnavailableBackend::new(
                config.llm_provider.clone(),
                kind,
                message,
            ));
            (
                Arc::new(HealthTrackingBackend::new(
                    unavailable,
                    provider_health.clone(),
                )),
                configured_model.unwrap_or_else(|| "unavailable".into()),
            )
        }
    }
}

/// What code workers get beyond their model and repository.
struct WorkerServices {
    /// Compiles their edits on demand, when a warm slot exists.
    change_check: Option<Arc<dyn ChangeCheck>>,
    /// Their checkpoints, and the ones retries resume.
    resumes: Resumes,
    /// Where their repositories record refused operations (audit trail).
    events: Arc<EventBus>,
    /// Where implementers' sub-tasks stage their change (I-012).
    staging: Arc<StagingRegistry>,
    /// Asks the human whose chat delegated a task (`ask_human`, I-041): the
    /// same registry the completion gate asks through.
    asker: Arc<dyn koteli_core::human_question::HumanAsker>,
    /// The project memory workers are told from (I-054 S3).
    memory: Option<Arc<dyn koteli_core::memory::MemoryStore>>,
    /// The world whose version and evidence compiled worker context states
    /// (I-060 S2, S3).
    world: Option<crate::world::WorldService>,
    /// This node and where workers' signed grants are kept (I-058 S2);
    /// `None` where no worker runs (I-098 S5).
    node: Option<(
        koteli_infrastructure::node_identity::NodeIdentity,
        crate::grants::GrantRegistry,
    )>,
    /// The providers a task's own `model` is called through (I-082 F21).
    models: Arc<super::ModelCatalogService>,
}

fn create_behavior_factory(
    backend: Arc<dyn SamplingBackend>,
    repository: Arc<dyn Repository>,
    model_name: String,
    config: &ResolvedDaemonConfig,
    profiles: HashMap<String, AgentProfile>,
    code_graph: Option<CodeGraphService>,
    workers: WorkerServices,
) -> Arc<ApplicationBehaviorFactory> {
    let mut factory = ApplicationBehaviorFactory::with_profiles_and_context(
        backend,
        repository,
        model_name,
        config.llm_provider.clone(),
        config.llm_api_key.clone(),
        config.context_window,
        profiles,
    )
    .with_resumes(workers.resumes)
    .with_prices(Arc::new(config.prices.clone()))
    .with_events(workers.events)
    .with_staging(workers.staging)
    .with_asker(workers.asker)
    .with_models(workers.models);
    if let Some(checker) = workers.change_check {
        factory = factory.with_change_check(checker);
    }
    if let Some(memory) = workers.memory {
        factory = factory.with_memory(memory);
    }
    if let Some(world) = workers.world {
        factory = factory.with_world(world);
    }
    if let Some((node, grants)) = workers.node {
        factory = factory.with_node(node, grants);
    }
    // WHY the task repository, not the project root: workers edit and
    // validate that directory, so its conventions are theirs; in memory
    // mode no directory holds their files.
    if let Some(task_root) = &config.repo_path {
        factory = factory.with_project_instructions(task_root.clone());
    }
    // WHY the daemon's project, not the task repository: the memory is what
    // the user taught in this project's chat (ADR-0019).
    if let Some(home) = memory_home(config) {
        factory = factory.with_taught_memory(&home, &config.project_root);
    }
    Arc::new(match code_graph {
        Some(code_graph) => factory.with_code_graph(code_graph),
        None => factory,
    })
}

/// The `~/.koteli` holding what the user taught (ADR-0019): the one named
/// for it, else the daemon's own home; `None` for a runtime that keeps
/// nothing between runs.
fn memory_home(config: &ResolvedDaemonConfig) -> Option<std::path::PathBuf> {
    config
        .memory_home
        .clone()
        .or_else(|| config.execution_home.clone())
}

/// The code graph task workers read: the chat turns' own when tasks commit to
/// the project, one of its own for another task repository, and none in
/// memory mode.
///
/// WHY share: one index per directory, so a project is parsed once however
/// many turns and tasks ask about it.
fn task_code_graph(
    config: &ResolvedDaemonConfig,
    project_graph: &CodeGraphService,
) -> Option<CodeGraphService> {
    let task_root = config.repo_path.as_ref()?;
    Some(if same_directory(task_root, &config.project_root) {
        project_graph.clone()
    } else {
        code_graph_of(config, task_root)
    })
}

/// The code graph of `root`, kept between runs under the project's runtime
/// directory.
///
/// WHY only with `execution_home`: only the real daemon writes under the
/// user's home.
fn code_graph_of(config: &ResolvedDaemonConfig, root: &Path) -> CodeGraphService {
    match &config.execution_home {
        Some(home) => CodeGraphService::with_cache(
            root.to_path_buf(),
            project_runtime_dir(home, root).join(CODE_GRAPH_CACHE),
        ),
        None => CodeGraphService::new(root.to_path_buf()),
    }
}

/// The code graph's file in a project's runtime directory.
const CODE_GRAPH_CACHE: &str = "code-graph.json";

/// The agent graph's file in a project's runtime directory.
const AGENT_GRAPH_FILE: &str = "agent-graph.json";

/// Remove the agent snapshots a previous run left, and answer the tasks
/// their agents were running: the candidates to resume (ADR-0017).
///
/// WHY removed once read: a snapshot names the agent, not its state (its
/// conversation and edits are in its task's checkpoint), and a resumed task
/// runs under a new agent that saves snapshots of its own.
async fn clear_leftover_snapshots(store: &FileExecutionStore) -> Vec<TaskId> {
    use koteli_core::execution::ExecutionStore;
    let listing = match store.list().await {
        Ok(listing) => listing,
        Err(error) => {
            warn!(%error, "could not list agent snapshots");
            return Vec::new();
        }
    };
    if listing.snapshots.is_empty() && listing.unreadable.is_empty() {
        return Vec::new();
    }
    let mut candidates: Vec<TaskId> = Vec::new();
    for snapshot in &listing.snapshots {
        if !candidates.contains(&snapshot.task_id) {
            candidates.push(snapshot.task_id);
        }
    }
    for snapshot in &listing.snapshots {
        if let Err(error) = store.remove(snapshot.agent_id).await {
            warn!(agent = %snapshot.agent_id, %error, "could not remove an agent snapshot");
        }
    }
    warn!(
        removed = listing.snapshots.len(),
        unreadable = listing.unreadable.len(),
        directory = %store.root().display(),
        "removed the agent snapshots a previous daemon run left; their tasks resume when they can"
    );
    candidates
}

/// Remove every worker checkpoint no retry can resume: one is kept only
/// while its task is unfinished (it returns as interrupted now), or ended
/// interrupted or for an unavailable provider and has not been retried.
async fn clear_stale_checkpoints(
    store: &FileCheckpointStore,
    previous: &[koteli_core::execution::TaskRecord],
) {
    use koteli_core::runtime::{AttemptOutcome, FailureKind};
    let resumable = |task_id| {
        previous.iter().any(|record| {
            record.task.id == task_id
                && (!record.task.state.is_terminal()
                    || record.timing.as_ref().is_some_and(|timing| {
                        timing.attempts.last().is_some_and(|attempt| {
                            matches!(
                                attempt.outcome,
                                AttemptOutcome::Failed(
                                    FailureKind::Interrupted | FailureKind::Provider
                                )
                            )
                        })
                    }))
        })
    };
    let ids = match store.task_ids().await {
        Ok(ids) => ids,
        Err(error) => {
            warn!(%error, "could not list worker checkpoints");
            return;
        }
    };
    for task_id in ids.into_iter().filter(|task_id| !resumable(*task_id)) {
        if let Err(error) = store.remove(task_id).await {
            warn!(task = %task_id, %error, "could not remove a stale worker checkpoint");
        }
    }
}

/// Finished tasks a project keeps across restarts, newest first.
///
/// WHY bounded: every finished task leaves a record with its checks and
/// timing; a long-lived project would otherwise grow them without end.
const FINISHED_TASKS_KEPT: usize = 200;

/// The task records a previous run left: every unfinished one, and the
/// newest `keep` finished ones. Older finished records are deleted;
/// unreadable ones are logged and left in place for a human to inspect.
async fn previous_tasks(
    store: &FileTaskRecordStore,
    keep: usize,
) -> Vec<koteli_core::execution::TaskRecord> {
    use koteli_core::execution::TaskRecordStore;
    let listing = match store.list().await {
        Ok(listing) => listing,
        Err(error) => {
            warn!(%error, "could not list task records");
            return Vec::new();
        }
    };
    for error in &listing.unreadable {
        warn!(%error, directory = %store.root().display(), "a task record could not be read");
    }
    let (mut finished, unfinished): (Vec<_>, Vec<_>) = listing
        .records
        .into_iter()
        .partition(|record| record.task.state.is_terminal());
    finished.sort_by_key(|record| std::cmp::Reverse(record.saved_at));
    for old in finished.split_off(keep.min(finished.len())) {
        if let Err(error) = store.remove(old.task.id).await {
            warn!(task = %old.task.id, %error, "could not delete an old task record");
        }
    }
    if !unfinished.is_empty() {
        warn!(
            count = unfinished.len(),
            "a previous daemon run stopped with unfinished tasks; they return as interrupted"
        );
    }
    unfinished.into_iter().chain(finished).collect()
}

/// Give the plan log the plans the previous run's task records kept, so
/// a restart still shows and counts them (I-021).
fn restore_plans(plans: &PlanLog, records: &[koteli_core::execution::TaskRecord]) {
    for record in records {
        if let Some(plan) = &record.plan {
            plans.restore(record.task.id, plan.clone());
        }
    }
}

/// Delete validation slots no project used within `idle`. They are caches
/// koteli made itself; a deleted one costs its project one cold build.
async fn evict_idle_validation_slots(runtime_root: std::path::PathBuf, idle: std::time::Duration) {
    let evicted = tokio::task::spawn_blocking(move || {
        koteli_infrastructure::validation::evict_idle_slots(&runtime_root, idle)
    })
    .await;
    match evicted {
        Ok(evicted) if evicted.is_empty() => {}
        Ok(evicted) => info!(
            count = evicted.len(),
            "deleted validation slots unused for {} days",
            idle.as_secs() / (24 * 60 * 60)
        ),
        Err(error) => warn!(%error, "validation slot eviction did not finish"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{DaemonConfigOverrides, DaemonFileConfig, resolve_daemon_config};

    fn daemon_on(provider: &str) -> ResolvedDaemonConfig {
        resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some(provider.into()),
                llm_model: Some("daemon-model".into()),
                llm_base_url: Some("http://127.0.0.1:1/v1".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig {
                llm_temperature: Some(0.2),
                context_window: Some(65_536),
                ..DaemonFileConfig::default()
            },
            std::env::temp_dir(),
        )
        .unwrap()
    }

    fn role(provider: &str, model: &str) -> koteli_core::agent::AgentProfile {
        koteli_core::agent::AgentProfile {
            name: "build".into(),
            description: "Build".into(),
            provider: provider.into(),
            model: model.into(),
            api_key: String::new(),
            base_url: None,
            temperature: None,
            context_window: None,
            prompt: "You build.".into(),
            tool_permissions: Default::default(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
            consistency: None,
        }
    }

    #[test]
    fn a_profile_named_auto_is_refused_and_other_names_pass() {
        let named = |name: &str| HashMap::from([(name.to_owned(), role("", ""))]);

        let refused = refuse_reserved_profile_names(&named("auto")).unwrap_err();
        assert!(refused.to_string().contains("[agent.auto]"), "{refused}");
        assert!(refuse_reserved_profile_names(&named("build")).is_ok());
        assert!(refuse_reserved_profile_names(&HashMap::new()).is_ok());
    }

    #[test]
    fn a_profile_naming_no_provider_runs_on_the_daemons_model() {
        let config = daemon_on("lm-studio");

        let mut bare = role("", "");
        inherit_daemon_model(&mut bare, &config);
        assert_eq!(bare.provider, "lm-studio");
        assert_eq!(bare.model, "daemon-model");
        assert_eq!(bare.base_url.as_deref(), Some("http://127.0.0.1:1/v1"));
        assert_eq!(bare.temperature, Some(0.2));
        assert_eq!(bare.context_window, Some(65_536));
        assert_eq!(bare.prompt, "You build.");

        let mut own_model = role("", "qwen");
        inherit_daemon_model(&mut own_model, &config);
        assert_eq!(own_model.provider, "lm-studio");
        assert_eq!(own_model.model, "qwen");
    }

    #[test]
    fn a_profile_naming_a_provider_keeps_its_own_model_settings() {
        let config = daemon_on("lm-studio");
        let mut chosen = role("openai", "");

        inherit_daemon_model(&mut chosen, &config);

        assert_eq!(chosen.provider, "openai");
        assert_eq!(chosen.model, "");
        assert_eq!(chosen.base_url, None);
        assert_eq!(chosen.temperature, None);
        assert_eq!(chosen.context_window, Some(65_536));
    }

    /// I-088 S1: with no provider named or picked the daemon starts with no
    /// model, says so in its status with the setup line, and builds none.
    #[tokio::test]
    async fn a_daemon_with_no_model_starts_and_says_how_to_set_one_up() {
        let project_root = tempfile::tempdir().unwrap();
        let config = resolve_daemon_config(
            DaemonConfigOverrides::default(),
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();

        let status = runtime.application().status().await.unwrap();
        assert_eq!(status.llm_provider, None);
        assert_eq!(status.llm_model, None);
        let provider = status.provider_status.expect("a provider status");
        assert_eq!(provider.state, ProviderReadinessState::InvalidConfig);
        assert!(
            provider
                .last_error_message
                .as_deref()
                .is_some_and(|message| message.starts_with("No model is set up:")),
            "{provider:?}"
        );

        runtime.shutdown().await.unwrap();
    }

    /// I-088 S2: with no model, the status says what a turn meets now: the
    /// setup line names a login made after the daemon started, and once a
    /// model is picked, the status names it instead of the line.
    #[tokio::test]
    async fn a_daemon_with_no_model_reports_later_logins_and_picks() {
        let (project_root, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides::default(),
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.execution_home = Some(home.path().to_path_buf());
        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let application = runtime.application();

        let mut store = koteli_infrastructure::model::provider::CredentialStore::default();
        store.login("lm-studio", None, Some("http://127.0.0.1:9/v1"));
        store.save_in(home.path()).unwrap();
        let status = application.status().await.unwrap();
        assert_eq!(status.llm_provider, None);
        let line = status
            .provider_status
            .and_then(|provider| provider.last_error_message)
            .unwrap_or_default();
        assert!(
            line.starts_with("No model is picked: logged in to") && line.contains("lm-studio"),
            "{line}"
        );

        super::super::DefaultModel::in_home(home.path())
            .save("lm-studio/qwen/coder")
            .unwrap();
        let status = application.status().await.unwrap();
        assert_eq!(status.llm_provider.as_deref(), Some("lm-studio"));
        assert_eq!(status.llm_model.as_deref(), Some("qwen/coder"));
        let provider = status.provider_status.expect("a provider status");
        assert_eq!(provider.state, ProviderReadinessState::Configured);
        assert_eq!(provider.last_error_message, None);

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn default_mock_runtime_bootstraps_and_shuts_down_cleanly() {
        // WHY both: a default daemon builds no task runtime, so it runs and
        // counts no task; with `run_coding_task` it does (I-098 S5).
        for coding in [false, true] {
            // WHY: the resolved repository path is `<project root>/.`, and
            // creating that directory only succeeds when the root already
            // exists. A real project root keeps the bootstrap off the test
            // process' working directory and off platform-specific handling
            // of a trailing `.`.
            let project_root = tempfile::tempdir().unwrap();
            let mut config = resolve_daemon_config(
                DaemonConfigOverrides {
                    llm_provider: Some("mock".into()),
                    llm_api_key: Some("status-must-not-leak-this-secret".into()),
                    ..DaemonConfigOverrides::default()
                },
                DaemonFileConfig::default(),
                project_root.path().to_path_buf(),
            )
            .unwrap();
            config.subagents.run_coding_task = coding;
            let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
            let application = runtime.application();
            let created = application
                .create_test_task(crate::daemon::TaskRequest::new(
                    "status snapshot",
                    ["src/lib.rs"],
                    "test",
                ))
                .await;
            assert_eq!(created.is_ok(), coding, "coding {coding}: {created:?}");
            // I-101 M2: a daemon without coding tasks says so, in the
            // sentence its clients print for the lists it keeps empty.
            if let Err(error) = created {
                assert!(
                    error
                        .to_string()
                        .contains(koteli_protocol::wording::NO_CODING_TASKS),
                    "{error}"
                );
                let world = application.world_entity("src/lib.rs").await.unwrap_err();
                assert!(
                    world
                        .to_string()
                        .contains(koteli_protocol::wording::NO_CODING_TASKS),
                    "{world}"
                );
            }

            let status = application.status().await.unwrap();
            assert_eq!(status.llm_provider.as_deref(), Some("mock"));
            assert_eq!(status.total_tasks, usize::from(coding));
            assert_eq!(status.coding_tasks, Some(coding), "coding {coding}");
            let serialized = serde_json::to_string(&status).unwrap();
            assert!(!serialized.contains("status-must-not-leak-this-secret"));

            runtime.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_restart_brings_unfinished_tasks_back_as_interrupted_and_retryable() {
        use koteli_core::execution::{
            ExecutionSnapshot, ExecutionStore, LifecycleState, TaskRecord, TaskRecordStore,
        };
        use koteli_shared::id::AgentId;
        use koteli_shared::task::TaskState;

        let (project_root, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.subagents.run_coding_task = true;
        config.execution_home = Some(home.path().to_path_buf());
        // What a daemon that stopped mid-task leaves behind.
        let mut task = crate::daemon::build_task(crate::daemon::TaskRequest::new(
            "fix the parser",
            ["src/lib.rs"],
            "implement",
        ))
        .unwrap();
        task.state = TaskState::Running;
        let records = FileTaskRecordStore::for_project(home.path(), &config.project_root);
        records.save(&TaskRecord::new(task.clone())).await.unwrap();
        let snapshots = FileExecutionStore::for_project(home.path(), &config.project_root);
        let left_agent = AgentId::new();
        snapshots
            .save(&ExecutionSnapshot::new(
                left_agent,
                task.id,
                LifecycleState::Running,
            ))
            .await
            .unwrap();

        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let application = runtime.application();
        let tasks = application.tasks();
        let summary = tasks.get_task(task.id).await.unwrap();
        let retry = tasks.retry_task(task.id).await;
        runtime.shutdown().await.unwrap();

        assert_eq!(summary.state, "Failed");
        assert_eq!(summary.description, "fix the parser");
        let attempts = summary.timing.expect("an interrupted attempt").attempts;
        assert_eq!(attempts[0].failure.as_deref(), Some("interrupted"));
        assert!(retry.is_ok(), "{retry:?}");
        // WHY not empty: the shutdown above stops the retry, and keeps its
        // agent's snapshot for the next start (ADR-0017); the one the
        // earlier daemon left is what the start must have cleared.
        let left = snapshots.list().await.unwrap().snapshots;
        assert!(
            left.iter().all(|snapshot| snapshot.agent_id != left_agent),
            "the snapshot the earlier daemon left was cleared at start"
        );
        assert!(
            left.iter().all(|snapshot| snapshot.task_id != task.id),
            "only the stopped retry's may remain: {left:?}"
        );
        let kept = records
            .list()
            .await
            .unwrap()
            .records
            .into_iter()
            .find(|record| record.task.id == task.id)
            .expect("the interrupted task stays on record");
        assert_eq!(kept.task.state, TaskState::Failed);
        assert!(kept.timing.is_some(), "with its interrupted attempt");
        let logged = koteli_core::execution::UsageLog::read(&JsonlUsageLog::for_project(
            home.path(),
            &config.project_root,
        ))
        .await
        .unwrap();
        let interrupted: Vec<_> = logged
            .records
            .iter()
            .filter(|record| record.task_id == task.id)
            .collect();
        assert_eq!(
            interrupted.len(),
            1,
            "logged once, as it failed: {logged:?}"
        );
        assert_eq!(interrupted[0].state, TaskState::Failed);

        // A second restart shows it as it was left: failed, interrupted.
        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let again = runtime.application().tasks().get_task(task.id).await;
        runtime.shutdown().await.unwrap();
        let again = again.unwrap();
        assert_eq!(again.state, "Failed");
        assert_eq!(
            again.timing.unwrap().attempts[0].failure.as_deref(),
            Some("interrupted")
        );
    }

    #[tokio::test]
    async fn a_restart_shows_the_plan_a_task_record_kept_and_keeps_it_on_record() {
        use koteli_core::execution::{StoredComplexity, StoredPlan, TaskRecord, TaskRecordStore};
        use koteli_shared::task::TaskState;

        let (project_root, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.subagents.run_coding_task = true;
        config.execution_home = Some(home.path().to_path_buf());
        let mut task = crate::daemon::build_task(crate::daemon::TaskRequest::new(
            "split the parser",
            ["src/a.rs", "src/b.rs"],
            "implement",
        ))
        .unwrap();
        task.state = TaskState::Running;
        let plan = StoredPlan {
            mode: "small-multi-agent".into(),
            runs_as: "coordinator".into(),
            steps: vec![vec!["src/a.rs".into()], vec!["src/b.rs".into()]],
            reasons: vec!["two uncoupled targets".into()],
            unresolved: Vec::new(),
            complexity: Some(StoredComplexity {
                score: "0.11".into(),
                tier: "fast".into(),
                factors: vec!["files 2 (+0.06)".into()],
            }),
            routed: None,
            after: Vec::new(),
        };
        let records = FileTaskRecordStore::for_project(home.path(), &config.project_root);
        let mut record = TaskRecord::new(task.clone());
        record.plan = Some(plan.clone());
        records.save(&record).await.unwrap();

        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let summary = runtime.application().tasks().get_task(task.id).await;
        runtime.shutdown().await.unwrap();

        let shown = summary.unwrap().plan.expect("the kept plan is shown");
        assert_eq!(shown.mode, "small-multi-agent");
        assert_eq!(shown.steps.len(), 2);
        assert_eq!(shown.complexity.map(|c| c.score).as_deref(), Some("0.11"));
        let kept = records
            .list()
            .await
            .unwrap()
            .records
            .into_iter()
            .find(|record| record.task.id == task.id)
            .unwrap();
        assert_eq!(kept.task.state, TaskState::Failed, "saved again as failed");
        assert_eq!(kept.plan, Some(plan), "with its plan");
    }

    #[tokio::test]
    async fn retrying_an_interrupted_task_resumes_it_unless_its_files_moved_on() {
        use koteli_core::execution::{
            CHECKPOINT_VERSION, CheckpointFile, CheckpointStore, TaskRecord, TaskRecordStore,
            WorkerCheckpoint,
        };
        use koteli_core::repository::content_hash;
        use koteli_shared::task::TaskState;

        let (project_root, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(project_root.path().join("src")).unwrap();
        std::fs::write(project_root.path().join("src/lib.rs"), b"pub fn old() {}\n").unwrap();
        std::fs::write(
            project_root.path().join("src/other.rs"),
            b"pub fn other() {}\n",
        )
        .unwrap();
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.subagents.run_coding_task = true;
        config.execution_home = Some(home.path().to_path_buf());
        let records = FileTaskRecordStore::for_project(home.path(), &config.project_root);
        let checkpoints = FileCheckpointStore::for_project(home.path(), &config.project_root);
        // Two tasks a stopped daemon left mid-attempt, each with a checkpoint.
        let mut interrupted = Vec::new();
        for path in ["src/lib.rs", "src/other.rs"] {
            let mut task = crate::daemon::build_task(crate::daemon::TaskRequest::new(
                "change it",
                [path],
                "implement",
            ))
            .unwrap();
            task.state = TaskState::Running;
            records.save(&TaskRecord::new(task.clone())).await.unwrap();
            let original = std::fs::read(project_root.path().join(path)).unwrap();
            checkpoints
                .save(&WorkerCheckpoint {
                    checkpoint_version: CHECKPOINT_VERSION,
                    asks_taken: 0,
                    task_id: task.id,
                    saved_at: chrono::Utc::now(),
                    turns: 1,
                    tokens_spent: 10,
                    messages: vec![koteli_core::model::Message::user("change it")],
                    files: vec![CheckpointFile {
                        path: path.into(),
                        old_hash: Some(content_hash(&original)),
                        content: "pub fn changed() {}\n".into(),
                    }],
                    handed_off: Vec::new(),
                    disputes: None,
                })
                .await
                .unwrap();
            interrupted.push(task.id);
        }
        // Someone commits to the second task's file after the stop.
        std::fs::write(
            project_root.path().join("src/other.rs"),
            b"pub fn moved() {}\n",
        )
        .unwrap();
        // A checkpoint whose task left no record cannot be resumed.
        let orphan = koteli_shared::id::TaskId::new();
        checkpoints
            .save(&WorkerCheckpoint {
                task_id: orphan,
                ..checkpoints.load(interrupted[0]).await.unwrap().unwrap()
            })
            .await
            .unwrap();

        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let application = runtime.application();
        let tasks = application.tasks();
        let still_there = checkpoints.task_ids().await.unwrap();
        let resumed = tasks.retry_task_with(interrupted[0], false).await;
        let restarted = tasks.retry_task_with(interrupted[1], false).await;
        runtime.shutdown().await.unwrap();

        assert_eq!(
            still_there.len(),
            2,
            "interrupted tasks keep their checkpoints"
        );
        assert!(
            !still_there.contains(&orphan),
            "the orphan was removed at start"
        );
        assert_eq!(
            resumed.unwrap().resume.as_deref(),
            Some("resuming from turn 1 with 1 restored file")
        );
        assert_eq!(
            restarted.unwrap().resume.as_deref(),
            Some("starting over: src/other.rs changed since the interruption")
        );
        let left = checkpoints.task_ids().await.unwrap();
        assert!(
            !left.contains(&interrupted[0]) && !left.contains(&interrupted[1]),
            "both originals' checkpoints are used up: {left:?}"
        );
    }

    #[tokio::test]
    async fn only_the_newest_finished_records_are_kept() {
        use koteli_core::execution::{TaskRecord, TaskRecordStore};
        use koteli_shared::task::TaskState;

        let directory = tempfile::tempdir().unwrap();
        let store = FileTaskRecordStore::new(directory.path());
        let record = |state: TaskState, minutes_ago: i64| {
            let mut task = crate::daemon::build_task(crate::daemon::TaskRequest::new(
                "work",
                ["src/lib.rs"],
                "implement",
            ))
            .unwrap();
            task.state = state;
            let mut record = TaskRecord::finished(task, Vec::new(), None);
            record.saved_at = chrono::Utc::now() - chrono::Duration::minutes(minutes_ago);
            record
        };
        let (oldest, newer, newest, running) = (
            record(TaskState::Merged, 30),
            record(TaskState::Failed, 20),
            record(TaskState::Cancelled, 10),
            record(TaskState::Running, 40),
        );
        for record in [&oldest, &newer, &newest, &running] {
            store.save(record).await.unwrap();
        }

        let previous: Vec<_> = previous_tasks(&store, 2)
            .await
            .into_iter()
            .map(|record| record.task.id)
            .collect();

        assert_eq!(previous, [running.task.id, newest.task.id, newer.task.id]);
        let stored: Vec<_> = store
            .list()
            .await
            .unwrap()
            .records
            .into_iter()
            .map(|record| record.task.id)
            .collect();
        assert!(
            !stored.contains(&oldest.task.id),
            "the oldest finished one is deleted"
        );
        assert_eq!(stored.len(), 3);
    }

    #[tokio::test]
    async fn an_unusable_image_section_stops_startup_and_a_mock_one_starts() {
        let project_root = tempfile::tempdir().unwrap();
        let config = |image: &str| {
            resolve_daemon_config(
                DaemonConfigOverrides {
                    llm_provider: Some("mock".into()),
                    ..DaemonConfigOverrides::default()
                },
                toml::from_str(&format!("[image]\n{image}")).unwrap(),
                project_root.path().to_path_buf(),
            )
            .unwrap()
        };

        let refused = bootstrap_daemon_runtime(&config(
            "provider = \"openai_compat\"\nmodel = \"m\"\napi_key = \"sk-literal\"",
        ))
        .await
        .err()
        .expect("a literal key is refused");
        assert!(
            matches!(&refused, DaemonBootstrapError::ImageGeneration(reason) if reason.contains("$env:NAME")),
            "{refused}"
        );

        let runtime = bootstrap_daemon_runtime(&config("provider = \"mock\""))
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_project_task_creating_a_new_file_starts_its_worker() {
        // WHY: the filesystem repository once reported a missing target as an
        // I/O error, so every task creating a file failed before its worker
        // started. Only a real project-mode daemon exercises that adapter.
        // Whether the change then merges is up to validation, which this test
        // leaves alone: the project is not a Rust workspace.
        let project_root = tempfile::tempdir().unwrap();
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.subagents.run_coding_task = true;
        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let application = runtime.application();

        let task_id = application
            .create_test_task(crate::daemon::TaskRequest::new(
                "create a new file",
                ["notes/new.txt"],
                "auto",
            ))
            .await
            .unwrap();
        let history = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let state = application.tasks().get_task(task_id).await.unwrap().state;
                if matches!(
                    state.as_str(),
                    "Merged" | "Failed" | "RetryExhausted" | "Cancelled"
                ) {
                    break application.events().task_history(task_id).await;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the task reached a terminal state");

        let events: Vec<String> = history
            .iter()
            .map(|record| format!("{:?}", record.event))
            .collect();
        // INVARIANT: the runtime publishes `TaskStarted` only once the
        // task's behavior, and so its worker context, was built.
        assert!(
            events.iter().any(|event| event.starts_with("TaskStarted")),
            "{events:#?}"
        );
        assert!(
            !events.iter().any(|event| event.contains("SpawnFailed")),
            "{events:#?}"
        );
        // The task's evidence reaches clients from the runtime's checks.
        let summary = application.tasks().get_task(task_id).await.unwrap();
        assert!(!summary.checks.is_empty(), "{summary:#?}");
        assert!(summary.verification.is_some(), "{summary:#?}");
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_task_keeps_its_store_under_the_home_and_leaves_the_project_as_it_was() {
        // WHY: working in a repository is not a reason to keep state in it.
        // The worker's snapshot once copied the task's files into
        // `<project>/.koteli/store`, in a project that never asked for one.
        let (project_root, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(project_root.path().join("notes")).unwrap();
        std::fs::write(project_root.path().join("notes/existing.txt"), b"before\n").unwrap();
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.subagents.run_coding_task = true;
        config.execution_home = Some(home.path().to_path_buf());
        // The warm validation slot is not what this test is about.
        config.validation.cache = false;
        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        let application = runtime.application();

        let task_id = application
            .create_test_task(crate::daemon::TaskRequest::new(
                "edit the notes",
                ["notes/existing.txt"],
                "auto",
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let state = application.tasks().get_task(task_id).await.unwrap().state;
                if matches!(
                    state.as_str(),
                    "Merged" | "Failed" | "RetryExhausted" | "Cancelled"
                ) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the task reached a terminal state");
        runtime.shutdown().await.unwrap();

        let mut in_project: Vec<String> = std::fs::read_dir(project_root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        in_project.sort();
        assert_eq!(in_project, ["notes"], "nothing but the project's own files");
        let store = super::super::StateRoot::home(home.path()).store_dir(project_root.path());
        assert!(
            store.join("blobs").is_dir(),
            "the worker's snapshot is stored under the home: {}",
            store.display()
        );
    }

    #[tokio::test]
    async fn the_code_index_is_warmed_at_start_and_closed_at_shutdown() {
        let project_root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project_root.path().join("src")).unwrap();
        std::fs::write(project_root.path().join("src/lib.rs"), "pub fn run() {}\n").unwrap();
        let config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();

        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        // WHY one graph: tasks commit to the project, so workers share the
        // chat turns' index rather than parsing the project twice.
        assert_eq!(runtime.code_graphs.len(), 1);
        let graph = runtime.code_graphs[0].clone();
        tokio::time::timeout(Duration::from_secs(30), async {
            while graph.read().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the index was built without any query");

        runtime.shutdown().await.unwrap();
        assert!(matches!(
            graph.refresh().await,
            Err(crate::code_graph::CodeGraphError::Closed)
        ));
    }

    #[tokio::test]
    async fn the_code_index_is_stored_under_the_project_and_again_at_shutdown() {
        let project_root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project_root.path().join("src")).unwrap();
        std::fs::write(project_root.path().join("src/lib.rs"), "pub fn run() {}\n").unwrap();
        let mut config = resolve_daemon_config(
            DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            project_root.path().to_path_buf(),
        )
        .unwrap();
        config.execution_home = Some(home.path().to_path_buf());
        let cache = project_runtime_dir(home.path(), &config.project_root).join(CODE_GRAPH_CACHE);

        let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            while !cache.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the warmed index was stored");
        // WHY after the warm-up's save: only the shutdown can store this file.
        std::fs::write(
            project_root.path().join("src/later.rs"),
            "pub fn later() {}\n",
        )
        .unwrap();
        runtime.code_graphs[0].refresh().await.unwrap();
        runtime.shutdown().await.unwrap();

        let stored = std::fs::read_to_string(&cache).unwrap();
        assert!(stored.contains("src/later.rs"), "{stored}");
    }
}
