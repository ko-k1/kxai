use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub use koteli_core::authority::SpawnLimits;
pub use koteli_core::usage::{ModelPrice, PriceTable};
use koteli_infrastructure::event_journal::EventJournalSettings;
pub use koteli_infrastructure::model::image::ImageGenerationConfig;
use koteli_infrastructure::model::provider;
pub use koteli_infrastructure::process::{AgentSandboxConfig, AgentShellConfig};
use koteli_infrastructure::repository::RepositoryStoreConfig;
pub use koteli_infrastructure::tools::CommandToolConfig;
use koteli_shared::config_dir;
use serde::Deserialize;

pub const DEFAULT_PORT: u16 = 42137;
pub const DEFAULT_WORKERS: usize = 5;
pub const DEFAULT_HTTP_PORT: u16 = 42138;
pub const DEFAULT_AUTO_COMPACT_THRESHOLD: u8 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryMode {
    #[default]
    Project,
    Memory,
}

/// `[orchestration]`: how far agents may spawn sub-agents (Roadmap 4.1).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct OrchestrationConfig {
    pub max_depth: Option<usize>,
    pub max_children_per_task: Option<usize>,
}

/// `[validation]`: how delegated changes are built and tested.
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ValidationFileConfig {
    /// Keep a warm build directory per project (default true).
    pub cache: Option<bool>,
    /// The limit per check for a warm slot's first build (default 900).
    pub cold_timeout_secs: Option<u64>,
    /// Delete slots unused this many days at start (default 14; 0 keeps them).
    pub idle_slot_days: Option<u64>,
    /// Where cargo checks run (default `host`).
    pub sandbox: Option<ValidationSandbox>,
}

/// `[consistency]`: how a delegated change's moved files are treated at
/// commit (I-056 S4).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ConsistencyFileConfig {
    /// `strong`, `causal` (default), or `eventual`.
    pub level: Option<koteli_core::workflow::ConsistencyLevel>,
}

/// `[node]`: this daemon's place in a node hierarchy (I-058 S2).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct NodeFileConfig {
    /// 0 (default) is the root.
    pub rank: Option<u32>,
}

/// `[scheduler]`: how many tasks of one domain run at once (I-057 S2).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SchedulerFileConfig {
    /// The limit of every domain (default 0: none).
    pub domain_limit: Option<usize>,
    /// The limit of named domains (`"crates/core" = 1`), over the default.
    pub domains: Option<std::collections::HashMap<String, usize>>,
    /// What a domain may spend over a window (I-073 S2).
    pub spend: Option<SpendFileConfig>,
    /// Domains named by path prefix (I-073 S3).
    pub named_domains: Option<std::collections::HashMap<String, NamedDomainFileConfig>>,
}

/// `[scheduler.named_domains."<name>"]`: the path prefixes of one domain.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct NamedDomainFileConfig {
    pub paths: Vec<String>,
}

/// The named domains of `[scheduler.named_domains]`, refused when a name is
/// not a path-like word, has no paths, or two names claim one prefix.
fn named_domains(
    named: Option<std::collections::HashMap<String, NamedDomainFileConfig>>,
) -> Result<koteli_core::scheduler::NamedDomains, DaemonConfigError> {
    let invalid = |message: String| Err(DaemonConfigError::Invalid(message));
    let mut domains: Vec<(String, Vec<String>)> = Vec::new();
    let mut claimed: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut named: Vec<_> = named.unwrap_or_default().into_iter().collect();
    named.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, domain) in named {
        let word = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
        if !word {
            return invalid(format!(
                "[scheduler.named_domains] {name:?} is not a domain name: use letters, digits, '-', '_', '.', or '/'"
            ));
        }
        let mut prefixes = Vec::new();
        for path in &domain.paths {
            let prefix = path.replace('\\', "/").trim_matches('/').to_owned();
            if prefix.is_empty() || prefix.split('/').any(|segment| segment == "..") {
                return invalid(format!(
                    "[scheduler.named_domains.{name:?}] paths: {path:?} is not a project path prefix"
                ));
            }
            if let Some(other) = claimed.insert(prefix.clone(), name.clone()) {
                return invalid(format!(
                    "[scheduler.named_domains] {other:?} and {name:?} both claim {prefix:?}"
                ));
            }
            prefixes.push(prefix);
        }
        if prefixes.is_empty() {
            return invalid(format!(
                "[scheduler.named_domains.{name:?}] needs at least one path"
            ));
        }
        domains.push((name, prefixes));
    }
    Ok(koteli_core::scheduler::NamedDomains { domains })
}

/// `[scheduler.spend]`: every domain's spend caps and the window, and
/// `[scheduler.spend.domains."<domain>"]` one domain's (I-073 S2).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SpendFileConfig {
    pub max_tokens: Option<u64>,
    pub max_usd: Option<f64>,
    pub window_hours: Option<u32>,
    pub domains: Option<std::collections::HashMap<String, SpendDomainFileConfig>>,
}

/// One domain's spend caps; 0 or absent is no cap.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SpendDomainFileConfig {
    pub max_tokens: Option<u64>,
    pub max_usd: Option<f64>,
}

/// `usd` in millionths of a dollar; refused when negative or not a number.
fn micro_usd(usd: Option<f64>) -> Result<u64, DaemonConfigError> {
    match usd {
        None => Ok(0),
        Some(usd) if usd.is_finite() && usd >= 0.0 => Ok((usd * 1_000_000.0).round() as u64),
        Some(usd) => Err(DaemonConfigError::Invalid(format!(
            "[scheduler.spend] max_usd must be a dollar amount of 0 or more, not {usd}"
        ))),
    }
}

fn spend_limits(
    spend: Option<SpendFileConfig>,
) -> Result<koteli_core::domain_spend::SpendLimits, DaemonConfigError> {
    use koteli_core::domain_spend::{DEFAULT_WINDOW_HOURS, SpendLimit, SpendLimits};
    let Some(spend) = spend else {
        return Ok(SpendLimits::default());
    };
    let mut domains = std::collections::HashMap::new();
    for (domain, limit) in spend.domains.unwrap_or_default() {
        domains.insert(
            domain,
            SpendLimit {
                max_tokens: limit.max_tokens.unwrap_or(0),
                max_micro_usd: micro_usd(limit.max_usd)?,
            },
        );
    }
    Ok(SpendLimits {
        every: SpendLimit {
            max_tokens: spend.max_tokens.unwrap_or(0),
            max_micro_usd: micro_usd(spend.max_usd)?,
        },
        domains,
        window_hours: spend.window_hours.unwrap_or(DEFAULT_WINDOW_HOURS).max(1),
    })
}

/// `[router]`: how chat turns are routed (I-056 S5).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RouterFileConfig {
    /// `off` (default) or `advise`; `decide` is read as `advise`.
    pub mode: Option<RouterModeSetting>,
}

/// `[router] mode` as `koteli.toml` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouterModeSetting {
    Advise,
    /// Delegated a `new_task` turn with no model call until I-087 S2; read
    /// as `advise` with a warning ([`router_mode`]).
    Decide,
    Off,
}

/// The warning for a `[router] mode = "decide"` setting.
const DECIDE_READ_AS_ADVISE: &str = "koteli.toml's [router] mode = \"decide\" is read as \"advise\": \
     the daemon no longer delegates a message without a model call; the old value is \
     read until the next release";

/// The mode `[router]` sets, and a warning for each value read as another.
///
/// WHY `decide` still loads (I-087 S2): a configuration written for it must
/// not stop the daemon, and `advise` is what remains of it, the route told
/// to the turn's model and shown to the user.
///
/// WHY `off` unset (I-098 A1): no reference harness sends the model a
/// verdict about the user's message, and the router's verdict scoped
/// follow-ups as ephemeral answers, which then left the model's context.
pub fn router_mode(router: Option<RouterFileConfig>) -> (crate::router::RouterMode, Vec<String>) {
    use crate::router::RouterMode;
    match router.and_then(|router| router.mode) {
        Some(RouterModeSetting::Advise) => (RouterMode::Advise, Vec::new()),
        None | Some(RouterModeSetting::Off) => (RouterMode::Off, Vec::new()),
        Some(RouterModeSetting::Decide) => (RouterMode::Advise, vec![DECIDE_READ_AS_ADVISE.into()]),
    }
}

/// `[tester]`: the Tester step of delegated tasks (I-052 S2).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct TesterFileConfig {
    /// Give elevated and high-risk Rust tasks a Tester step (default true).
    pub enabled: Option<bool>,
}

/// `[validation] sandbox`: where a delegated change's cargo checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSandbox {
    /// As host processes, with the daemon user's permissions.
    #[default]
    Host,
    /// In the `[agent_sandbox]` container, with no network.
    Oci,
    /// In a Firecracker microVM per check, from `[firecracker]` (I-058 S3).
    Firecracker,
}

/// `[firecracker]`: the microVM a check runs in (I-058 S3).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct FirecrackerFileConfig {
    /// The `firecracker` binary (default: `firecracker` on `PATH`).
    pub binary: Option<PathBuf>,
    /// The guest kernel (an uncompressed `vmlinux`).
    pub kernel: Option<PathBuf>,
    /// The guest's root filesystem, holding the toolchain and the init that
    /// runs the check (its contract is in the security model).
    pub rootfs: Option<PathBuf>,
    /// Virtual CPUs (default 2).
    pub vcpus: Option<u32>,
    /// Memory in MiB (default 2048).
    pub memory_mib: Option<u32>,
}

/// `[events]`: how long the durable event journal keeps events.
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct EventsFileConfig {
    /// Delete event segments older than this many days (default 7).
    pub max_age_days: Option<u64>,
    /// Delete the oldest segments past this many bytes per project
    /// (default 268435456, 256 MiB).
    pub max_bytes: Option<u64>,
}

/// `[conversations]`: what a prompt does while no client can answer it
/// (ADR-0015 Decision 4).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SessionsFileConfig {
    /// `wait` (the default) or `automate`, for a conversation that never
    /// chose a mode.
    pub unattended: Option<koteli_protocol::UnattendedMode>,
    /// Seconds a prompt waits while no client is attached, in `wait` mode
    /// (default 86400, 24 h).
    pub unattended_wait: Option<u64>,
    /// `refuse` (the default) or `merge`: the merge gate in `automate` mode.
    pub automate_merge: Option<super::chat::AutomateMerge>,
}

/// `[subagents]`: how the `agent` tool's agents run (ADR-0024 Decisions 5
/// and 6).
#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SubagentsFileConfig {
    /// Change agents that run at once on a provider running on this machine
    /// (default 1, at most 8).
    pub local_at_once: Option<usize>,
    /// Offer `run_coding_task` in chat turns again, beside `agent` (default
    /// false).
    pub run_coding_task: Option<bool>,
}

/// `[tools]`: what a turn is offered beyond the default set (I-098 A4).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ToolsFileConfig {
    /// Tools offered again by name: `find_symbol`, `find_references`,
    /// `call_graph`, `module_graph`, `data_analyze`, `describe_image`.
    pub extra: Option<Vec<crate::chat_tools::ExtraTool>>,
}

/// `[telemetry]`: where traces go (I-042). Like every daemon setting it is
/// read from `~/.koteli/koteli.toml` only, so a repository cannot send its
/// user's traces elsewhere.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct TelemetryFileConfig {
    /// The OTLP/HTTP base endpoint traces are exported to, for example
    /// `http://127.0.0.1:4318`; none exports nothing.
    pub otlp_endpoint: Option<String>,
}

/// The agent clients start a new conversation with when `default_agent` is
/// not set: auto mode, which picks no role profile and routes each turn.
pub const DEFAULT_AGENT: &str = koteli_protocol::AUTO_AGENT;

/// `[remote]`: the opt-in TLS listener for clients on other machines
/// (ADR-0016 Decision 4). Like every daemon setting it is read from
/// `~/.koteli/koteli.toml` only, so a repository can never open its user's
/// daemon to the network.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RemoteFileConfig {
    /// The address the TLS listener binds, `<ip>:<port>` (for example
    /// `0.0.0.0:42139`); absent, nothing listens beyond loopback.
    pub listen: Option<String>,
    /// How many authenticated remote connections may be open at once
    /// (default [`DEFAULT_REMOTE_MAX_CLIENTS`], at most [`MAX_REMOTE_MAX_CLIENTS`]).
    pub max_clients: Option<u16>,
}

/// Remote connections open at once when `[remote] max_clients` is unset.
pub const DEFAULT_REMOTE_MAX_CLIENTS: u16 = 8;
/// The largest `[remote] max_clients`.
pub const MAX_REMOTE_MAX_CLIENTS: u16 = 64;

/// Resolved `[remote]`: the TLS listener to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteListenerSettings {
    pub listen: std::net::SocketAddr,
    pub max_clients: usize,
}

/// The environment variable an OTLP endpoint is taken from when
/// `[telemetry] otlp_endpoint` is not set: the OpenTelemetry standard one.
pub const OTLP_ENDPOINT_ENV: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";

/// `[prices]`: what models cost, for costing tasks' usage. Like every daemon
/// setting it is read from `~/.koteli/koteli.toml` only.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PricesFileConfig {
    /// When the prices were taken, shown beside every cost.
    pub as_of: Option<String>,
    /// `[prices.models."<model>"]`: USD per million tokens, by the model
    /// name `task status` shows.
    pub models: Option<std::collections::BTreeMap<String, ModelPrice>>,
}

/// Resolved `[validation]` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationSettings {
    pub cache: bool,
    pub cold_timeout: std::time::Duration,
    /// How long a slot may sit unused before the daemon deletes it at
    /// start; `None` keeps every slot.
    pub idle_slot: Option<std::time::Duration>,
    pub sandbox: ValidationSandbox,
}

/// The default `[validation] idle_slot_days`.
pub const DEFAULT_IDLE_SLOT_DAYS: u64 = 14;

/// The default `[validation] cold_timeout_secs`: a cold build of a large
/// workspace compiles every dependency (measured 120 s for this one).
pub const DEFAULT_COLD_TIMEOUT_SECS: u64 = 900;

/// Optional values read from `koteli.toml`, at either configuration level.
#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DaemonFileConfig {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub auto_compact: Option<bool>,
    pub auto_compact_threshold: Option<u8>,
    /// The agent profile clients start a new conversation with; auto mode
    /// (`auto`) when absent.
    pub default_agent: Option<String>,
    pub repository_mode: Option<RepositoryMode>,
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<RepositoryStoreConfig>,
    pub agent_sandbox: Option<AgentSandboxConfig>,
    pub agent_shell: Option<AgentShellConfig>,
    /// Where `create_image` generates; without it the tool is not offered.
    pub image: Option<ImageGenerationConfig>,
    /// Operator-declared tools, `[[command_tool]]`, offered to turns with `bash`.
    pub command_tool: Option<Vec<CommandToolConfig>>,
    /// MCP servers the user runs, `[mcp_servers.<name>]`, whose tools go to
    /// turns with `bash` (ADR-0021).
    pub mcp_servers:
        Option<std::collections::BTreeMap<String, koteli_infrastructure::mcp::McpServerConfig>>,
    /// Limits on sub-agents; without it the runtime's defaults apply.
    pub orchestration: Option<OrchestrationConfig>,
    /// Run destructive tool calls without asking for confirmation first.
    pub allow_destructive: Option<bool>,
    /// How delegated changes are validated.
    pub validation: Option<ValidationFileConfig>,
    /// Whether delegated tasks get a Tester step.
    pub tester: Option<TesterFileConfig>,
    /// How moved files are treated at commit.
    pub consistency: Option<ConsistencyFileConfig>,
    /// How chat turns are routed.
    pub router: Option<RouterFileConfig>,
    /// How many tasks of one domain run at once.
    pub scheduler: Option<SchedulerFileConfig>,
    /// This daemon's rank.
    pub node: Option<NodeFileConfig>,
    /// The microVM checks run in under `[validation] sandbox = "firecracker"`.
    pub firecracker: Option<FirecrackerFileConfig>,
    /// What models cost; without it tasks show tokens only.
    pub prices: Option<PricesFileConfig>,
    /// How long the durable event journal keeps events.
    pub events: Option<EventsFileConfig>,
    /// Where traces are exported.
    pub telemetry: Option<TelemetryFileConfig>,
    /// What a prompt does while no client can answer it (`[sessions]`).
    pub sessions: Option<SessionsFileConfig>,
    /// `[sessions]` by its name before 2026-12, read with a warning for one
    /// migration release ([`session_table`]).
    pub conversations: Option<SessionsFileConfig>,
    /// The opt-in TLS listener for clients on other machines.
    pub remote: Option<RemoteFileConfig>,
    /// How the `agent` tool's agents run.
    pub subagents: Option<SubagentsFileConfig>,
    /// What a turn is offered beyond the default set.
    pub tools: Option<ToolsFileConfig>,
}

impl fmt::Debug for DaemonFileConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DaemonFileConfig")
            .field("port", &self.port)
            .field("workers", &self.workers)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("auto_compact", &self.auto_compact)
            .field("auto_compact_threshold", &self.auto_compact_threshold)
            .field("default_agent", &self.default_agent)
            .field("repository_mode", &self.repository_mode)
            .field("repo_path", &self.repo_path)
            .field("http_port", &self.http_port)
            .field("sandbox", &self.sandbox)
            .field("agent_sandbox", &self.agent_sandbox)
            .field("agent_shell", &self.agent_shell)
            .field("image", &self.image)
            .field("command_tool", &self.command_tool)
            .field("orchestration", &self.orchestration)
            .field("validation", &self.validation)
            .field("tester", &self.tester)
            .field("consistency", &self.consistency)
            .field("router", &self.router)
            .field("scheduler", &self.scheduler)
            .field("node", &self.node)
            .field("firecracker", &self.firecracker)
            .field("events", &self.events)
            .field("prices", &self.prices)
            .field("telemetry", &self.telemetry)
            .field("remote", &self.remote)
            .field("subagents", &self.subagents)
            .field("tools", &self.tools)
            .finish()
    }
}

/// Explicit process/CLI overrides. `None` preserves file/default precedence.
#[derive(Clone, Default)]
pub struct DaemonConfigOverrides {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub repo_path: Option<PathBuf>,
    pub repository_mode: Option<RepositoryMode>,
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub http_port: Option<u16>,
}

impl fmt::Debug for DaemonConfigOverrides {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DaemonConfigOverrides")
            .field("port", &self.port)
            .field("workers", &self.workers)
            .field("repo_path", &self.repo_path)
            .field("repository_mode", &self.repository_mode)
            .field("llm_provider", &self.llm_provider)
            .field(
                "llm_api_key",
                &self.llm_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("llm_model", &self.llm_model)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("http_port", &self.http_port)
            .finish()
    }
}

/// Fully resolved daemon/application settings.
#[derive(Clone)]
pub struct ResolvedDaemonConfig {
    pub project_root: PathBuf,
    pub port: u16,
    /// Whether a flag or a file named `port`. One nobody chose gives way to
    /// a free port when it is taken.
    pub port_chosen: bool,
    pub workers: usize,
    pub repository_mode: RepositoryMode,
    pub repo_path: Option<PathBuf>,
    /// The provider of the daemon's own model; empty when none is set up:
    /// no `--llm-provider` and no model picked (I-088 S1). A turn then
    /// runs only on a model it names.
    pub llm_provider: String,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    /// The agent profile clients start a new conversation with.
    pub default_agent: String,
    pub http_port: u16,
    /// Whether a flag or a file named `http_port`, as [`Self::port_chosen`].
    pub http_port_chosen: bool,
    pub sandbox: Option<RepositoryStoreConfig>,
    pub agent_sandbox: Option<AgentSandboxConfig>,
    pub agent_shell: Option<AgentShellConfig>,
    pub image: Option<ImageGenerationConfig>,
    pub command_tools: Vec<CommandToolConfig>,
    /// The `[mcp_servers]` entries, already validated, in name order.
    pub mcp_servers: Vec<koteli_infrastructure::mcp::McpServerEntry>,
    pub spawn_limits: SpawnLimits,
    /// The `~/.koteli` under which agents' execution snapshots are saved
    /// (ADR-0014); `None` keeps them in memory. Set by the daemon binary
    /// only, so a daemon started by a test never writes under a user's home.
    pub execution_home: Option<PathBuf>,
    /// The `~/.koteli` whose `MEMORY.md` files hold what the user taught
    /// (ADR-0019), and whose runtime directory keeps the user's approvals of
    /// a project's MCP servers (I-097 S2); `None` uses `execution_home`, or
    /// the runtime's temporary state. Set by `koteli-cli chat`, whose
    /// in-process runtime keeps nothing else between runs (I-093 D22).
    pub memory_home: Option<PathBuf>,
    /// How delegated changes are validated; the warm slot also needs
    /// `execution_home`.
    pub validation: ValidationSettings,
    /// Whether elevated and high-risk Rust tasks get a Tester step
    /// (`[tester] enabled`, default true).
    pub tester: bool,
    /// How a delegated change's moved files are treated at commit
    /// (`[consistency] level`, default `causal`, I-056 S4).
    pub consistency: koteli_core::workflow::ConsistencyLevel,
    /// How chat turns are routed (`[router] mode`, default `off`, I-056
    /// S5, I-087 S2, I-098 A1).
    pub router: crate::router::RouterMode,
    /// How many tasks of one domain run at once (`[scheduler]`, I-057 S2).
    pub domain_limits: koteli_core::scheduler::DomainLimits,
    /// What a domain may spend over a window (`[scheduler.spend]`, I-073 S2).
    pub spend_limits: koteli_core::domain_spend::SpendLimits,
    /// Domains named by path prefix (`[scheduler.named_domains]`, I-073 S3).
    pub named_domains: koteli_core::scheduler::NamedDomains,
    /// This daemon's rank (`[node] rank`, default 0, I-058 S2).
    pub node_rank: u32,
    /// The microVM checks run in, when `[validation] sandbox` asks for one
    /// (I-058 S3).
    pub firecracker: Option<koteli_infrastructure::process::firecracker::FirecrackerSettings>,
    /// What models cost; empty when the user priced none.
    pub prices: PriceTable,
    /// Retention of the durable event journal, which also needs
    /// `execution_home`.
    pub events: EventJournalSettings,
    /// The OTLP/HTTP base endpoint traces are exported to; `None` exports
    /// nothing and starts nothing.
    pub otlp_endpoint: Option<String>,
    /// What a prompt does while no client can answer it.
    pub conversations: super::chat::SessionSettings,
    /// The TLS listener for remote clients; `None` binds nothing beyond
    /// loopback.
    pub remote: Option<RemoteListenerSettings>,
    /// How the `agent` tool's agents run (`[subagents]`).
    pub subagents: super::chat::SubagentSettings,
    /// What a turn is offered beyond the default set (`[tools] extra`).
    pub extra_tools: crate::chat_tools::ExtraTools,
}

impl ResolvedDaemonConfig {
    /// Take the OTLP endpoint from `env` (the value of
    /// [`OTLP_ENDPOINT_ENV`]) when `[telemetry] otlp_endpoint` set none.
    pub fn with_otlp_endpoint_env(
        mut self,
        env: Option<String>,
    ) -> Result<Self, DaemonConfigError> {
        if self.otlp_endpoint.is_none() {
            self.otlp_endpoint = otlp_endpoint(TelemetryFileConfig::default(), env)?;
        }
        Ok(self)
    }

    /// The directory this daemon keeps for its project under
    /// `execution_home`, or `None` when it keeps nothing between runs.
    ///
    /// WHY exposed: the daemon binary publishes its endpoint record there,
    /// and may not depend on the infrastructure crate that names the layout.
    pub fn project_state_dir(&self) -> Option<PathBuf> {
        self.execution_home.as_deref().map(|home| {
            koteli_infrastructure::execution_store::project_runtime_dir(home, &self.project_root)
        })
    }
}

impl fmt::Debug for ResolvedDaemonConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedDaemonConfig")
            .field("project_root", &self.project_root)
            .field("port", &self.port)
            .field("port_chosen", &self.port_chosen)
            .field("workers", &self.workers)
            .field("repository_mode", &self.repository_mode)
            .field("repo_path", &self.repo_path)
            .field("llm_provider", &self.llm_provider)
            .field(
                "llm_api_key",
                &self.llm_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("llm_model", &self.llm_model)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("auto_compact", &self.auto_compact)
            .field("auto_compact_threshold", &self.auto_compact_threshold)
            .field("default_agent", &self.default_agent)
            .field("http_port", &self.http_port)
            .field("http_port_chosen", &self.http_port_chosen)
            .field("sandbox", &self.sandbox)
            .field("agent_sandbox", &self.agent_sandbox)
            .field("agent_shell", &self.agent_shell)
            .field("image", &self.image)
            .field("command_tools", &self.command_tools)
            .field(
                "mcp_servers",
                &self
                    .mcp_servers
                    .iter()
                    .map(|entry| entry.name.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("spawn_limits", &self.spawn_limits)
            .field("execution_home", &self.execution_home)
            .field("validation", &self.validation)
            .field("tester", &self.tester)
            .field("consistency", &self.consistency)
            .field("router", &self.router)
            .field("domain_limits", &self.domain_limits)
            .field("spend_limits", &self.spend_limits)
            .field("named_domains", &self.named_domains)
            .field("node_rank", &self.node_rank)
            .field("firecracker", &self.firecracker)
            .field("events", &self.events)
            .field("prices", &self.prices)
            .field("otlp_endpoint", &self.otlp_endpoint)
            .field("remote", &self.remote)
            .field("subagents", &self.subagents)
            .field("extra_tools", &self.extra_tools)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonConfigError {
    #[error("failed to initialize project configuration at {path}: {source}")]
    Initialize {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to load environment file {path}: {message}")]
    Environment { path: PathBuf, message: String },
    #[error("failed to read daemon config {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse daemon config {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("daemon config is invalid: {0}")]
    Invalid(String),
    #[error("logged-in providers are unavailable: {0}")]
    Credentials(#[from] provider::CredentialStoreError),
}

pub fn load_daemon_config(
    overrides: DaemonConfigOverrides,
    project_root: impl Into<PathBuf>,
) -> Result<ResolvedDaemonConfig, DaemonConfigError> {
    let project_root = project_root.into();
    // The daemon scaffolds `~/.koteli` and nothing else, ever. Starting a
    // daemon in a directory is not a request to configure that directory, and
    // a project `.koteli` is written by the TUI's `/init` alone. It is read
    // there too: the daemon's own settings come from `~/.koteli` only.
    koteli_infrastructure::agent_profiles::generate_user_config_template().map_err(|source| {
        DaemonConfigError::Initialize {
            path: config_dir::home().unwrap_or_else(|| PathBuf::from(config_dir::DIR_NAME)),
            source,
        }
    })?;

    if let Some(environment_path) = user_config_path(config_dir::ENV_FILE)
        && environment_path.exists()
    {
        dotenvy::from_path_override(&environment_path).map_err(|error| {
            DaemonConfigError::Environment {
                path: environment_path,
                message: error.to_string(),
            }
        })?;
    }

    let file_config = load_user_daemon_file()?;
    let provider_flag = overrides.llm_provider.is_some();
    let mut config = resolve_daemon_config(overrides, file_config, project_root)?;
    if !provider_flag && let Some(home) = config_dir::home() {
        apply_remembered_model(&mut config, super::DefaultModel::in_home(&home).load());
    }
    apply_logged_in_provider(&mut config, &provider::CredentialStore::load_user()?);
    Ok(config)
}

/// Run the daemon on the model last chosen (`/models`, `ask --model`) when
/// no `--llm-provider` named one (I-082 S10): its key comes from the
/// provider's environment, then the login ([`apply_logged_in_provider`]).
///
/// WHY a warning for an unreadable choice: it loses a preference, not the
/// daemon, which then has no model and says so in its status and turns.
pub fn apply_remembered_model(
    config: &mut ResolvedDaemonConfig,
    remembered: Result<Option<String>, String>,
) {
    let model = match remembered {
        Ok(Some(model)) => model,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%error, "the last chosen model is unreadable; the daemon has no model until one is picked");
            return;
        }
    };
    let Some((provider_name, model_id)) = koteli_protocol::split_model_id(&model) else {
        tracing::warn!(%model, "the last chosen model is not provider/model; the daemon has no model until one is picked");
        return;
    };
    config.llm_provider = provider_name.to_owned();
    config.llm_model = Some(model_id.to_owned());
    config.llm_api_key = provider::resolve_api_key(provider_name, None).or_else(|| {
        std::env::var("KOTELI_LLM_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
    });
    config.llm_base_url = None;
}

/// Fill what the daemon's provider still lacks from `koteli-cli login`.
///
/// WHY after resolution: a key or base URL from a flag, `koteli.toml`, or the
/// provider's environment variables was already resolved and wins; the store
/// only answers what none of them named, so logging in never silently
/// replaces a key the user set on purpose.
pub fn apply_logged_in_provider(
    config: &mut ResolvedDaemonConfig,
    store: &provider::CredentialStore,
) {
    let Some(stored) = store.provider(&config.llm_provider) else {
        return;
    };
    if config.llm_api_key.is_none() {
        config.llm_api_key = stored.api_key.clone();
    }
    if config.llm_base_url.is_none() {
        config.llm_base_url = stored.base_url.clone();
    }
}

/// Read the daemon's `koteli.toml` from `~/.koteli` and nowhere else.
///
/// The daemon is a user-level process that happens to be launched from some
/// directory; that directory is the repository it serves, not a statement
/// about how the daemon should be configured. A project's `.koteli` is the
/// client's to apply — the TUI reads it for the project it has open, whether
/// that came from `/init` or from the directory it started in — so a daemon
/// started inside a checkout no longer inherits settings from it.
pub fn load_user_daemon_file() -> Result<DaemonFileConfig, DaemonConfigError> {
    let path = user_config_path(config_dir::CONFIG_FILE);
    merge_config_files(
        path.clone().into_iter().collect(),
        path.unwrap_or_else(|| PathBuf::from(config_dir::CONFIG_FILE)),
    )
}

/// Read `koteli.toml` from the home and project levels and merge the two.
///
/// A key the project sets wins; a key it leaves out keeps the user's value, so
/// a project states only its differences. Merging is by top-level key: a
/// project that writes `[agent_sandbox]` replaces that table outright rather
/// than inheriting half of the user's sandbox and half of its own.
///
/// This is the client's view of a project's settings. The daemon reads
/// [`load_user_daemon_file`] instead.
pub fn load_daemon_file(project_root: &Path) -> Result<DaemonFileConfig, DaemonConfigError> {
    merge_config_files(
        config_dir::config_files(project_root),
        config_dir::project(project_root).join(config_dir::CONFIG_FILE),
    )
}

/// A file inside the user's `~/.koteli`, when there is a home directory.
fn user_config_path(name: &str) -> Option<PathBuf> {
    config_dir::home().map(|dir| dir.join(name))
}

/// Merge `paths` in order, letting later files override the keys they set.
///
/// `unknown_key_path` names the file an unrecognized setting is reported
/// against: the merged table no longer knows which level a key came from, so
/// the blame goes to the most specific file in play.
fn merge_config_files(
    paths: Vec<PathBuf>,
    unknown_key_path: PathBuf,
) -> Result<DaemonFileConfig, DaemonConfigError> {
    let mut merged = toml::value::Table::new();
    for path in paths {
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(source) if source.kind() == ErrorKind::NotFound => continue,
            Err(source) => return Err(DaemonConfigError::Read { path, source }),
        };
        let table: toml::value::Table =
            toml::from_str(&contents).map_err(|source| DaemonConfigError::Parse {
                path: path.clone(),
                source: Box::new(source),
            })?;
        refuse_moved_keys(&path, &table)?;
        merged.extend(table);
    }

    toml::Value::Table(merged)
        .try_into()
        .map_err(|source| DaemonConfigError::Parse {
            path: unknown_key_path,
            source: Box::new(source),
        })
}

/// The `koteli.toml` keys that chose the model before I-082 S10.
pub(crate) const MOVED_MODEL_KEYS: [&str; 4] =
    ["llm_provider", "llm_model", "llm_api_key", "llm_base_url"];

/// Refuse a file that still sets a model key, naming what replaced it.
///
/// WHY not serde's "unknown field": the key was valid until this release,
/// and the user needs the way to move it, not a hint at a typo (I-082 S10,
/// the user's choice to remove the keys rather than keep them).
pub(crate) fn refuse_moved_keys(
    path: &Path,
    table: &toml::value::Table,
) -> Result<(), DaemonConfigError> {
    let found: Vec<&str> = MOVED_MODEL_KEYS
        .into_iter()
        .filter(|key| table.contains_key(*key))
        .collect();
    if found.is_empty() {
        return Ok(());
    }
    Err(DaemonConfigError::Invalid(format!(
        "{}: {} no longer choose the model in koteli.toml. Log in with `koteli-cli login <provider> --key - [--base-url <url>]` (or /login in the TUI), pick a model with /models or `koteli-cli ask --model <provider>/<model>`, and remove {} from this file (see docs/migrations/2026-12-models-leave-koteli-toml.md)",
        path.display(),
        found.join(", "),
        if found.len() == 1 { "it" } else { "them" }
    )))
}

pub fn resolve_daemon_config(
    overrides: DaemonConfigOverrides,
    file: DaemonFileConfig,
    project_root: PathBuf,
) -> Result<ResolvedDaemonConfig, DaemonConfigError> {
    let chosen_port = overrides.port.or(file.port);
    let port = chosen_port.unwrap_or(DEFAULT_PORT);
    if port == 0 {
        return Err(DaemonConfigError::Invalid(
            "port must be greater than zero".into(),
        ));
    }
    let workers = overrides
        .workers
        .or(file.workers)
        .unwrap_or(DEFAULT_WORKERS);
    if workers == 0 {
        return Err(DaemonConfigError::Invalid(
            "workers must be greater than zero".into(),
        ));
    }

    // WHY flags only: since I-082 S10 the file names no model; the daemon's
    // own model is a flag, else the last one chosen (`load_daemon_config`).
    // WHY none rather than `mock` when neither names one (I-088 S1, D4): a
    // fresh install answered every message `[mock response to: …]` without
    // saying no model was set up; the offline model now runs only named.
    let llm_provider = match overrides.llm_provider {
        Some(provider) => non_empty(provider, "llm_provider")?,
        None => String::new(),
    };
    let configured_api_key = overrides.llm_api_key;
    let llm_api_key = provider::resolve_api_key(&llm_provider, configured_api_key).or_else(|| {
        std::env::var("KOTELI_LLM_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
    });
    let context_window = overrides.context_window.or(file.context_window);
    if context_window == Some(0) {
        return Err(DaemonConfigError::Invalid(
            "context_window must be greater than zero".into(),
        ));
    }
    // WHY one setting: the TUI, the GUI, and `koteli-cli ask` each started on
    // a different agent, so one first message did different things (I-049 G2).
    let default_agent = match file.default_agent.as_deref().map(str::trim) {
        None => DEFAULT_AGENT.to_owned(),
        Some("") => {
            return Err(DaemonConfigError::Invalid(
                "default_agent must name an agent profile".into(),
            ));
        }
        Some(name) => name.to_owned(),
    };
    let auto_compact_threshold = file
        .auto_compact_threshold
        .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD);
    if !(51..=95).contains(&auto_compact_threshold) {
        return Err(DaemonConfigError::Invalid(
            "auto_compact_threshold must be between 51 and 95".into(),
        ));
    }
    let llm_temperature = overrides.llm_temperature.or(file.llm_temperature);
    if llm_temperature.is_some_and(|temperature| !temperature.is_finite()) {
        return Err(DaemonConfigError::Invalid(
            "llm_temperature must be finite".into(),
        ));
    }
    let chosen_http_port = overrides.http_port.or(file.http_port);
    let http_port = chosen_http_port.unwrap_or(DEFAULT_HTTP_PORT);
    if http_port == 0 {
        return Err(DaemonConfigError::Invalid(
            "http_port must be greater than zero".into(),
        ));
    }
    if http_port == port {
        return Err(DaemonConfigError::Invalid(
            "port and http_port must be different".into(),
        ));
    }

    let command_tools = file.command_tool.unwrap_or_default();
    koteli_infrastructure::tools::validate_command_tools(
        &command_tools,
        crate::chat_tools::BUILT_IN_TURN_TOOLS,
    )
    .map_err(DaemonConfigError::Invalid)?;
    let mcp_servers =
        koteli_infrastructure::mcp::mcp_server_entries(file.mcp_servers.unwrap_or_default())
            .map_err(DaemonConfigError::Invalid)?;

    let spawn_limits = spawn_limits(file.orchestration.unwrap_or_default())?;
    let validation = validation_settings(file.validation.unwrap_or_default())?;
    // WHY refused here: the design requires both, and a daemon that started
    // without them would validate nothing in the container it was told to
    // use.
    if validation.sandbox == ValidationSandbox::Oci {
        if file.agent_sandbox.is_none() {
            return Err(DaemonConfigError::Invalid(
                "validation.sandbox = \"oci\" requires [agent_sandbox] with a local image".into(),
            ));
        }
        if !validation.cache {
            return Err(DaemonConfigError::Invalid(
                "validation.sandbox = \"oci\" requires validation.cache = true".into(),
            ));
        }
    }
    let prices = price_table(file.prices.unwrap_or_default())?;
    let events = event_settings(file.events.unwrap_or_default())?;
    let (table, mut warnings) = session_table(file.sessions, file.conversations);
    let (router, router_warnings) = router_mode(file.router);
    warnings.extend(router_warnings);
    warnings.extend(
        file.agent_shell
            .as_ref()
            .and_then(AgentShellConfig::warning),
    );
    for warning in &warnings {
        tracing::warn!("{warning}");
    }
    let conversations = conversation_settings(table.unwrap_or_default())?;
    // WHY no environment here: daemons in tests resolve their config too,
    // and must never export to a collector a developer's shell names; only
    // the real daemon adds the fallback (`with_otlp_endpoint_env`).
    let otlp_endpoint = otlp_endpoint(file.telemetry.unwrap_or_default(), None)?;
    let remote = remote_listener(file.remote.unwrap_or_default())?;
    let subagents = subagent_settings(file.subagents.unwrap_or_default())?;
    let extra_tools = file
        .tools
        .unwrap_or_default()
        .extra
        .unwrap_or_default()
        .into_iter()
        .collect();

    let repository_mode = overrides
        .repository_mode
        .or(file.repository_mode)
        .unwrap_or_default();
    let configured_repo_path = overrides.repo_path.or(file.repo_path);
    if repository_mode == RepositoryMode::Memory && configured_repo_path.is_some() {
        return Err(DaemonConfigError::Invalid(
            "repo_path is only valid when repository_mode = \"project\"".into(),
        ));
    }
    let repo_path = match repository_mode {
        RepositoryMode::Memory => None,
        RepositoryMode::Project => {
            let path = configured_repo_path.unwrap_or_else(|| PathBuf::from("."));
            Some(if path.is_absolute() {
                path
            } else {
                project_root.join(path)
            })
        }
    };

    Ok(ResolvedDaemonConfig {
        project_root,
        port,
        port_chosen: chosen_port.is_some(),
        workers,
        repository_mode,
        repo_path,
        llm_provider,
        llm_api_key,
        llm_model: overrides.llm_model,
        llm_base_url: overrides.llm_base_url,
        llm_temperature,
        context_window,
        auto_compact: file.auto_compact.unwrap_or(true),
        auto_compact_threshold,
        default_agent,
        http_port,
        http_port_chosen: chosen_http_port.is_some(),
        sandbox: file.sandbox,
        agent_sandbox: file.agent_sandbox,
        agent_shell: file.agent_shell,
        image: file.image,
        command_tools,
        mcp_servers,
        spawn_limits,
        execution_home: None,
        memory_home: None,
        validation,
        tester: file
            .tester
            .and_then(|tester| tester.enabled)
            .unwrap_or(true),
        consistency: file
            .consistency
            .and_then(|consistency| consistency.level)
            .unwrap_or_default(),
        router,
        node_rank: file.node.and_then(|node| node.rank).unwrap_or(0),
        firecracker: file.firecracker.clone().map(|firecracker| {
            koteli_infrastructure::process::firecracker::FirecrackerSettings {
                binary: firecracker
                    .binary
                    .unwrap_or_else(|| PathBuf::from("firecracker")),
                // WHY empty when unset: the start-up check names a missing
                // kernel or rootfs, with the rest of what is missing.
                kernel: firecracker.kernel.unwrap_or_default(),
                rootfs: firecracker.rootfs.unwrap_or_default(),
                vcpus: firecracker.vcpus.unwrap_or(2),
                memory_mib: firecracker.memory_mib.unwrap_or(2048),
            }
        }),
        spend_limits: spend_limits(file.scheduler.clone().unwrap_or_default().spend)?,
        named_domains: named_domains(file.scheduler.clone().unwrap_or_default().named_domains)?,
        domain_limits: {
            let scheduler = file.scheduler.clone().unwrap_or_default();
            koteli_core::scheduler::DomainLimits {
                default: scheduler.domain_limit.unwrap_or(0),
                by_domain: scheduler.domains.unwrap_or_default(),
            }
        },
        prices,
        events,
        otlp_endpoint,
        conversations,
        remote,
        subagents,
        extra_tools,
    })
}

/// The `[subagents]` settings in effect.
fn subagent_settings(
    file: SubagentsFileConfig,
) -> Result<super::chat::SubagentSettings, DaemonConfigError> {
    let defaults = super::chat::SubagentSettings::default();
    let local_at_once = file.local_at_once.unwrap_or(defaults.local_at_once);
    if !(1..=crate::chat_tools::agent::MAX_PARTS).contains(&local_at_once) {
        return Err(DaemonConfigError::Invalid(format!(
            "subagents.local_at_once must be from 1 to {}",
            crate::chat_tools::agent::MAX_PARTS
        )));
    }
    Ok(super::chat::SubagentSettings {
        local_at_once,
        run_coding_task: file.run_coding_task.unwrap_or(defaults.run_coding_task),
    })
}

/// The TLS listener `[remote]` asks for, or `None` without `listen`.
fn remote_listener(
    file: RemoteFileConfig,
) -> Result<Option<RemoteListenerSettings>, DaemonConfigError> {
    let Some(listen) = file.listen else {
        // WHY refuse: a cap alone suggests a listener the user believes is
        // configured; say what is missing instead of ignoring it.
        if file.max_clients.is_some() {
            return Err(DaemonConfigError::Invalid(
                "remote.max_clients needs remote.listen".into(),
            ));
        }
        return Ok(None);
    };
    let listen = listen.trim().parse().map_err(|_| {
        DaemonConfigError::Invalid(format!(
            "remote.listen must be <ip>:<port>, such as \"0.0.0.0:42139\", not {listen:?}"
        ))
    })?;
    let max_clients = file.max_clients.unwrap_or(DEFAULT_REMOTE_MAX_CLIENTS);
    if max_clients == 0 || max_clients > MAX_REMOTE_MAX_CLIENTS {
        return Err(DaemonConfigError::Invalid(format!(
            "remote.max_clients must be 1 to {MAX_REMOTE_MAX_CLIENTS}, not {max_clients}"
        )));
    }
    Ok(Some(RemoteListenerSettings {
        listen,
        max_clients: usize::from(max_clients),
    }))
}

/// The endpoint traces go to: `[telemetry] otlp_endpoint`, else `env`;
/// blank counts as unset.
///
/// WHY refused when not http(s): a daemon that started with a mistyped
/// endpoint would drop every span while the user believes traces flow.
fn otlp_endpoint(
    config: TelemetryFileConfig,
    env: Option<String>,
) -> Result<Option<String>, DaemonConfigError> {
    let Some(endpoint) = config
        .otlp_endpoint
        .or(env)
        .map(|endpoint| endpoint.trim().to_owned())
        .filter(|endpoint| !endpoint.is_empty())
    else {
        return Ok(None);
    };
    koteli_infrastructure::otlp::traces_url(&endpoint).map_err(|_| {
        DaemonConfigError::Invalid(format!(
            "telemetry.otlp_endpoint must be an http:// or https:// URL, not {endpoint:?}"
        ))
    })?;
    Ok(Some(endpoint))
}

/// The `[sessions]` table in effect, and a warning for each use of its old
/// name `[conversations]`.
///
/// WHY `[sessions]` wins when both are set: it is the name a user writes
/// today, and a `[conversations]` beside it is a leftover, not a choice.
pub fn session_table(
    sessions: Option<SessionsFileConfig>,
    conversations: Option<SessionsFileConfig>,
) -> (Option<SessionsFileConfig>, Vec<String>) {
    match (sessions, conversations) {
        (Some(sessions), Some(_)) => (
            Some(sessions),
            vec![
                "koteli.toml sets both [sessions] and [conversations], its old name; \
                 [sessions] applies and [conversations] is ignored"
                    .into(),
            ],
        ),
        (None, Some(old)) => (
            Some(old),
            vec![
                "koteli.toml's [conversations] is now [sessions]; the old name is read \
                 until the next release"
                    .into(),
            ],
        ),
        (sessions, None) => (sessions, Vec::new()),
    }
}

fn conversation_settings(
    config: SessionsFileConfig,
) -> Result<super::chat::SessionSettings, DaemonConfigError> {
    let defaults = super::chat::SessionSettings::default();
    let unattended_wait = match config.unattended_wait {
        Some(0) => {
            return Err(DaemonConfigError::Invalid(
                "sessions.unattended_wait must be greater than zero".into(),
            ));
        }
        Some(seconds) => std::time::Duration::from_secs(seconds),
        None => defaults.unattended_wait,
    };
    Ok(super::chat::SessionSettings {
        unattended: config.unattended.unwrap_or(defaults.unattended),
        unattended_wait,
        automate_merge: config.automate_merge.unwrap_or(defaults.automate_merge),
    })
}

fn event_settings(config: EventsFileConfig) -> Result<EventJournalSettings, DaemonConfigError> {
    let defaults = EventJournalSettings::default();
    let max_age = match config.max_age_days {
        Some(0) => {
            return Err(DaemonConfigError::Invalid(
                "events.max_age_days must be greater than zero".into(),
            ));
        }
        Some(days) => std::time::Duration::from_secs(days.saturating_mul(24 * 60 * 60)),
        None => defaults.max_age,
    };
    let max_bytes = match config.max_bytes {
        Some(0) => {
            return Err(DaemonConfigError::Invalid(
                "events.max_bytes must be greater than zero".into(),
            ));
        }
        Some(bytes) => bytes,
        None => defaults.max_bytes,
    };
    Ok(EventJournalSettings { max_age, max_bytes })
}

pub(super) fn price_table(config: PricesFileConfig) -> Result<PriceTable, DaemonConfigError> {
    let models = config.models.unwrap_or_default();
    if let Some((model, _)) = models.iter().find(|(_, price)| !price.is_valid()) {
        return Err(DaemonConfigError::Invalid(format!(
            "prices.models.\"{model}\" needs finite prices of at least zero"
        )));
    }
    Ok(PriceTable {
        as_of: config.as_of.filter(|as_of| !as_of.trim().is_empty()),
        models,
    })
}

fn validation_settings(
    config: ValidationFileConfig,
) -> Result<ValidationSettings, DaemonConfigError> {
    let cold_timeout_secs = config
        .cold_timeout_secs
        .unwrap_or(DEFAULT_COLD_TIMEOUT_SECS);
    if cold_timeout_secs == 0 {
        return Err(DaemonConfigError::Invalid(
            "validation.cold_timeout_secs must be greater than zero".into(),
        ));
    }
    let idle_slot_days = config.idle_slot_days.unwrap_or(DEFAULT_IDLE_SLOT_DAYS);
    Ok(ValidationSettings {
        cache: config.cache.unwrap_or(true),
        cold_timeout: std::time::Duration::from_secs(cold_timeout_secs),
        idle_slot: (idle_slot_days > 0)
            .then(|| std::time::Duration::from_secs(idle_slot_days.saturating_mul(24 * 60 * 60))),
        sandbox: config.sandbox.unwrap_or_default(),
    })
}

fn spawn_limits(config: OrchestrationConfig) -> Result<SpawnLimits, DaemonConfigError> {
    let defaults = SpawnLimits::default();
    let max_depth = config.max_depth.unwrap_or(defaults.max_depth);
    if !(SpawnLimits::MIN_DEPTH..=SpawnLimits::MAX_DEPTH).contains(&max_depth) {
        return Err(DaemonConfigError::Invalid(format!(
            "orchestration.max_depth must be between {} and {}",
            SpawnLimits::MIN_DEPTH,
            SpawnLimits::MAX_DEPTH
        )));
    }
    let max_children = config
        .max_children_per_task
        .unwrap_or(defaults.max_children);
    if !(1..=SpawnLimits::MAX_CHILDREN).contains(&max_children) {
        return Err(DaemonConfigError::Invalid(format!(
            "orchestration.max_children_per_task must be between 1 and {}",
            SpawnLimits::MAX_CHILDREN
        )));
    }
    Ok(SpawnLimits {
        max_depth,
        max_children,
    })
}

fn non_empty(value: String, name: &str) -> Result<String, DaemonConfigError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DaemonConfigError::Invalid(format!(
            "{name} must be non-empty"
        )));
    }
    Ok(trimmed.to_owned())
}

/// Create the project's `.koteli` directory from the same templates the daemon
/// writes, returning that directory.
///
/// WHY: a project initialized from a client used to get a hand-rolled
/// three-line `koteli.toml` while one initialized any other way got the
/// documented settings. One generator, one set of contents.
/// Write the `.gitignore` that keeps a project's personal settings and
/// commit staging out of version control, unless `koteli_dir` has one.
pub fn write_project_gitignore(koteli_dir: &Path) -> std::io::Result<()> {
    koteli_infrastructure::agent_profiles::write_project_gitignore(koteli_dir)
}

pub fn initialize_project_config(root: &Path) -> std::io::Result<PathBuf> {
    koteli_infrastructure::agent_profiles::generate_project_config_template(root)?;
    Ok(config_dir::project(root))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// I-088 S1: with no `--llm-provider` the daemon has no model, not
    /// `mock`.
    #[test]
    fn defaults_to_no_model() {
        let resolved = resolve_daemon_config(
            DaemonConfigOverrides::default(),
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap();

        assert_eq!(resolved.llm_provider, "");
        assert_eq!(resolved.workers, DEFAULT_WORKERS);
        assert_eq!(resolved.repository_mode, RepositoryMode::Project);
        assert_eq!(resolved.repo_path, Some(PathBuf::from("project").join(".")));
    }

    #[test]
    fn a_logged_in_provider_fills_only_what_nothing_else_named() {
        let resolve = |key: Option<&str>| {
            resolve_daemon_config(
                DaemonConfigOverrides {
                    llm_provider: Some("koteli-login-test".into()),
                    llm_api_key: key.map(str::to_owned),
                    ..DaemonConfigOverrides::default()
                },
                DaemonFileConfig::default(),
                PathBuf::from("project"),
            )
            .unwrap()
        };
        let mut store = provider::CredentialStore::default();
        store.login(
            "koteli-login-test",
            Some("stored"),
            Some("http://127.0.0.1:9/v1"),
        );

        let mut fresh = resolve(None);
        apply_logged_in_provider(&mut fresh, &store);
        assert_eq!(fresh.llm_api_key.as_deref(), Some("stored"));
        assert_eq!(fresh.llm_base_url.as_deref(), Some("http://127.0.0.1:9/v1"));

        let mut flagged = resolve(Some("flag"));
        apply_logged_in_provider(&mut flagged, &store);
        assert_eq!(flagged.llm_api_key.as_deref(), Some("flag"));

        let mut other = resolve(None);
        apply_logged_in_provider(&mut other, &provider::CredentialStore::default());
        assert_eq!(other.llm_api_key, None);
    }

    #[test]
    fn memory_mode_is_explicit_and_cannot_have_a_path() {
        let memory = resolve_daemon_config(
            DaemonConfigOverrides {
                repository_mode: Some(RepositoryMode::Memory),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap();
        assert_eq!(memory.repository_mode, RepositoryMode::Memory);
        assert!(memory.repo_path.is_none());

        let error = resolve_daemon_config(
            DaemonConfigOverrides {
                repository_mode: Some(RepositoryMode::Memory),
                repo_path: Some(PathBuf::from(".")),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap_err();
        assert!(matches!(error, DaemonConfigError::Invalid(_)));
    }

    /// I-105 S1: only a port a flag or a file named is the user's choice.
    #[test]
    fn a_port_is_chosen_when_a_flag_or_a_file_names_it() {
        let chosen = |flags: DaemonConfigOverrides, file: DaemonFileConfig| {
            let resolved = resolve_daemon_config(flags, file, PathBuf::from("project")).unwrap();
            (resolved.port_chosen, resolved.http_port_chosen)
        };
        let (flags, file) = (DaemonConfigOverrides::default, DaemonFileConfig::default);

        assert_eq!(chosen(flags(), file()), (false, false));
        let port = DaemonConfigOverrides {
            port: Some(DEFAULT_PORT),
            ..flags()
        };
        assert_eq!(chosen(port, file()), (true, false));
        let http_port = DaemonConfigOverrides {
            http_port: Some(7001),
            ..flags()
        };
        assert_eq!(chosen(http_port, file()), (false, true));
        let both = DaemonFileConfig {
            port: Some(7000),
            http_port: Some(7001),
            ..file()
        };
        assert_eq!(chosen(flags(), both), (true, true));
    }

    #[test]
    fn explicit_overrides_win_over_file_values() {
        let resolved = resolve_daemon_config(
            DaemonConfigOverrides {
                port: Some(7000),
                workers: Some(3),
                llm_provider: Some("mock".into()),
                llm_model: Some("override".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig {
                port: Some(5000),
                workers: Some(9),
                ..DaemonFileConfig::default()
            },
            PathBuf::from("project"),
        )
        .unwrap();

        assert_eq!(resolved.port, 7000);
        assert_eq!(resolved.workers, 3);
        assert_eq!(resolved.llm_provider, "mock");
        assert_eq!(resolved.llm_model.as_deref(), Some("override"));
    }

    #[test]
    fn malformed_file_is_a_startup_error() {
        let root = std::env::temp_dir().join(format!(
            "koteli-application-config-test-{}",
            koteli_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".koteli")).unwrap();
        fs::write(root.join(".koteli/koteli.toml"), "workers = [broken").unwrap();

        // WHY this file alone: `load_daemon_file` also reads the developer's
        // own `~/.koteli`, which a hermetic test must not depend on.
        let path = root.join(".koteli/koteli.toml");
        let error = merge_config_files(vec![path.clone()], path).unwrap_err();

        assert!(matches!(error, DaemonConfigError::Parse { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_file_setting_is_a_startup_error() {
        let root = std::env::temp_dir().join(format!(
            "koteli-application-config-unknown-test-{}",
            koteli_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".koteli")).unwrap();
        fs::write(root.join(".koteli/koteli.toml"), "future_setting = true").unwrap();

        // WHY this file alone: `load_daemon_file` also reads the developer's
        // own `~/.koteli`, which a hermetic test must not depend on.
        let path = root.join(".koteli/koteli.toml");
        let error = merge_config_files(vec![path.clone()], path).unwrap_err();

        assert!(matches!(error, DaemonConfigError::Parse { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_image_section_reaches_the_resolved_config_and_rejects_unknown_keys() {
        let file: DaemonFileConfig = toml::from_str(
            "[image]\nprovider = \"openai_compat\"\nmodel = \"gpt-image-1\"\napi_key = \"$env:OPENAI_API_KEY\"",
        )
        .unwrap();
        let resolved =
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .unwrap();
        assert!(!format!("{resolved:?}").contains("OPENAI_API_KEY"));
        let image = resolved.image.expect("[image] is kept");
        assert_eq!(image.model.as_deref(), Some("gpt-image-1"));

        let unset = resolve_daemon_config(
            DaemonConfigOverrides::default(),
            DaemonFileConfig::default(),
            PathBuf::from("/p"),
        )
        .unwrap();
        assert!(unset.image.is_none());
        assert!(
            toml::from_str::<DaemonFileConfig>("[image]\nprovider = \"mock\"\nsize = 1").is_err()
        );
    }

    #[test]
    fn default_agent_is_auto_unless_the_user_names_one() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).unwrap();
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
        };
        assert_eq!(resolve_with("").unwrap().default_agent, "auto");
        assert_eq!(
            resolve_with("default_agent = \"auto\"")
                .unwrap()
                .default_agent,
            "auto"
        );
        assert_eq!(
            resolve_with("default_agent = \"planner\"")
                .unwrap()
                .default_agent,
            "planner"
        );
        let refused = resolve_with("default_agent = \"  \"").unwrap_err();
        assert!(refused.to_string().contains("default_agent"), "{refused}");
    }

    #[test]
    fn the_remote_listener_is_opt_in_and_checked() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).unwrap();
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
        };
        assert_eq!(resolve_with("").unwrap().remote, None);
        assert_eq!(
            resolve_with("[remote]\nlisten = \"0.0.0.0:42139\"")
                .unwrap()
                .remote,
            Some(RemoteListenerSettings {
                listen: "0.0.0.0:42139".parse().unwrap(),
                max_clients: 8,
            })
        );
        assert_eq!(
            resolve_with("[remote]\nlisten = \"[::]:42139\"\nmax_clients = 2")
                .unwrap()
                .remote
                .unwrap()
                .max_clients,
            2
        );
        for (section, says) in [
            ("[remote]\nmax_clients = 4", "needs remote.listen"),
            ("[remote]\nlisten = \"example.com:42139\"", "remote.listen"),
            ("[remote]\nlisten = \"0.0.0.0\"", "remote.listen"),
            (
                "[remote]\nlisten = \"0.0.0.0:1\"\nmax_clients = 0",
                "1 to 64",
            ),
            (
                "[remote]\nlisten = \"0.0.0.0:1\"\nmax_clients = 65",
                "1 to 64",
            ),
        ] {
            let refused = resolve_with(section).unwrap_err();
            assert!(refused.to_string().contains(says), "{section}: {refused}");
        }
        assert!(toml::from_str::<DaemonFileConfig>("[remote]\nport = 1").is_err());
    }

    #[test]
    fn telemetry_takes_the_file_then_the_environment_and_refuses_non_http() {
        let file = |endpoint: Option<&str>| TelemetryFileConfig {
            otlp_endpoint: endpoint.map(str::to_owned),
        };
        assert_eq!(otlp_endpoint(file(None), None).unwrap(), None);
        assert_eq!(otlp_endpoint(file(None), Some("  ".into())).unwrap(), None);
        assert_eq!(
            otlp_endpoint(file(None), Some("http://127.0.0.1:4318".into())).unwrap(),
            Some("http://127.0.0.1:4318".into())
        );
        assert_eq!(
            otlp_endpoint(
                file(Some("http://collector:4318")),
                Some("http://env:4318".into())
            )
            .unwrap(),
            Some("http://collector:4318".into()),
            "the file wins over the environment"
        );
        let refused = otlp_endpoint(file(Some("collector:4318")), None).unwrap_err();
        assert!(
            refused.to_string().contains("telemetry.otlp_endpoint"),
            "{refused}"
        );

        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).unwrap();
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
        };
        let resolved = resolve_with("[telemetry]\notlp_endpoint = \"http://file:4318\"").unwrap();
        assert_eq!(resolved.otlp_endpoint.as_deref(), Some("http://file:4318"));
        let kept = resolved
            .with_otlp_endpoint_env(Some("http://env:4318".into()))
            .unwrap();
        assert_eq!(kept.otlp_endpoint.as_deref(), Some("http://file:4318"));
        let unset = resolve_with("").unwrap();
        assert_eq!(
            unset.otlp_endpoint, None,
            "the resolver never reads the environment"
        );
        let from_env = unset
            .with_otlp_endpoint_env(Some("http://env:4318".into()))
            .unwrap();
        assert_eq!(from_env.otlp_endpoint.as_deref(), Some("http://env:4318"));

        let parsed: DaemonFileConfig =
            toml::from_str("[telemetry]\notlp_endpoint = \"http://127.0.0.1:4318\"").unwrap();
        assert_eq!(
            parsed.telemetry.unwrap().otlp_endpoint.as_deref(),
            Some("http://127.0.0.1:4318")
        );
        assert!(toml::from_str::<DaemonFileConfig>("[telemetry]\nendpoint = \"x\"").is_err());
    }

    #[test]
    fn the_prices_section_prices_models_and_refuses_bad_prices() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert!(resolve_with("").unwrap().prices.is_empty());

        let prices = resolve_with(
            "[prices]\nas_of = \"2026-11-03\"\n\
             [prices.models.\"deepseek-chat\"]\ninput = 0.27\ncached_input = 0.07\noutput = 1.1",
        )
        .unwrap()
        .prices;
        assert_eq!(prices.as_of.as_deref(), Some("2026-11-03"));
        let price = prices.models["deepseek-chat"];
        assert_eq!((price.input, price.output), (0.27, 1.1));
        assert_eq!((price.cached_input, price.cache_write), (Some(0.07), None));

        assert!(resolve_with("[prices.models.m]\ninput = -1.0\noutput = 1.0").is_err());
        assert!(
            resolve_with("[prices.models.m]\ninput = 1.0").is_err(),
            "output required"
        );
        assert!(resolve_with("[prices.models.m]\ninput = 1.0\noutput = 1.0\nextra = 2").is_err());
        assert!(resolve_with("[prices]\ncurrency = \"EUR\"").is_err());
    }

    #[test]
    fn the_consistency_level_is_causal_unless_set_and_a_bad_one_is_refused() {
        use koteli_core::workflow::ConsistencyLevel;
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert_eq!(
            resolve_with("").unwrap().consistency,
            ConsistencyLevel::Causal
        );
        for (value, level) in [
            ("strong", ConsistencyLevel::Strong),
            ("causal", ConsistencyLevel::Causal),
            ("eventual", ConsistencyLevel::Eventual),
        ] {
            assert_eq!(
                resolve_with(&format!("[consistency]\nlevel = \"{value}\""))
                    .unwrap()
                    .consistency,
                level
            );
        }
        assert!(resolve_with("[consistency]\nlevel = \"loose\"").is_err());
        assert!(resolve_with("[consistency]\nlvl = \"strong\"").is_err());
    }

    /// I-087 S2, I-098 A1: the router is off unless set to advise,
    /// `decide` read as `advise`.
    #[test]
    fn the_router_is_off_unless_set_to_advise_and_a_bad_mode_is_refused() {
        use crate::router::RouterMode;
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert_eq!(resolve_with("").unwrap().router, RouterMode::Off);
        assert_eq!(resolve_with("[router]").unwrap().router, RouterMode::Off);
        for mode in ["advise", "decide"] {
            assert_eq!(
                resolve_with(&format!("[router]\nmode = \"{mode}\""))
                    .unwrap()
                    .router,
                RouterMode::Advise,
                "{mode}"
            );
        }
        assert_eq!(
            resolve_with("[router]\nmode = \"off\"").unwrap().router,
            RouterMode::Off
        );
        assert!(resolve_with("[router]\nmode = \"maybe\"").is_err());
    }

    /// I-098 A4: `[tools] extra` offers the tools it names; an unknown
    /// name, `world_why` included, refuses the file naming the six it takes.
    #[test]
    fn tools_extra_names_the_tools_offered_beyond_the_default_set() {
        use crate::chat_tools::ExtraTool;
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig =
                toml::from_str(section).map_err(|error| error.to_string())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|error| error.to_string())
        };

        assert!(resolve_with("").unwrap().extra_tools.is_empty());
        assert_eq!(
            resolve_with("[tools]\nextra = [\"describe_image\", \"find_symbol\", \"find_symbol\"]")
                .unwrap()
                .extra_tools
                .into_iter()
                .collect::<Vec<_>>(),
            [ExtraTool::FindSymbol, ExtraTool::DescribeImage]
        );
        for refused in ["world_why", "read_file", "graph"] {
            let error =
                resolve_with(&format!("[tools]\nextra = [\"{refused}\"]")).expect_err(refused);
            assert!(
                error.contains("find_symbol") && error.contains("describe_image"),
                "{refused}: {error}"
            );
        }
        assert!(resolve_with("[tools]\nmore = []").is_err());
    }

    /// Only `decide` warns, and the warning says what it is read as.
    #[test]
    fn a_decide_setting_warns_that_it_is_read_as_advise() {
        let warnings = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).expect("a valid section");
            router_mode(file.router).1
        };
        for quiet in [
            "",
            "[router]",
            "[router]\nmode = \"advise\"",
            "[router]\nmode = \"off\"",
        ] {
            assert!(
                warnings(quiet).is_empty(),
                "{quiet:?}: {:?}",
                warnings(quiet)
            );
        }
        let decide = warnings("[router]\nmode = \"decide\"");
        assert_eq!(decide.len(), 1, "{decide:?}");
        assert!(
            decide[0].contains("[router] mode = \"decide\" is read as \"advise\""),
            "{decide:?}"
        );
    }

    #[test]
    fn domain_limits_are_read_from_the_scheduler_section() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert_eq!(resolve_with("").unwrap().domain_limits, Default::default());
        let limits = resolve_with(
            "[scheduler]\ndomain_limit = 2\n[scheduler.domains]\n\"crates/core\" = 1\n",
        )
        .unwrap()
        .domain_limits;
        assert_eq!(limits.default, 2);
        assert_eq!(limits.by_domain["crates/core"], 1);
        assert!(resolve_with("[scheduler]\nlimit = 2").is_err());
    }

    #[test]
    fn spend_limits_are_read_from_the_scheduler_spend_section() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        let none = resolve_with("").unwrap().spend_limits;
        assert!(!none.any());
        assert_eq!(none.window_hours, 24);
        let limits = resolve_with(
            "[scheduler.spend]\nmax_tokens = 1000\nwindow_hours = 6\n\
             [scheduler.spend.domains.\"crates/auth\"]\nmax_usd = 2.5\n",
        )
        .unwrap()
        .spend_limits;
        assert_eq!(limits.every.max_tokens, 1000);
        assert_eq!(limits.window_hours, 6);
        assert_eq!(limits.of("crates/auth").max_micro_usd, 2_500_000);
        assert_eq!(
            limits.of("crates/auth").max_tokens,
            0,
            "its own caps replace every domain's"
        );
        assert!(resolve_with("[scheduler.spend]\nmax_usd = -1").is_err());
        assert!(resolve_with("[scheduler.spend]\ntokens = 1").is_err());
    }

    #[test]
    fn named_domains_are_read_and_bad_ones_refused() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert_eq!(resolve_with("").unwrap().named_domains, Default::default());
        let named = resolve_with(
            "[scheduler.named_domains.auth]\npaths = [\"src/auth/\", \"crates/login\"]\n",
        )
        .unwrap()
        .named_domains;
        assert_eq!(
            named.domains,
            [(
                "auth".to_owned(),
                vec!["src/auth".to_owned(), "crates/login".to_owned()]
            )]
        );
        assert_eq!(named.of_target("src/auth/a.rs"), "auth");
        for bad in [
            "[scheduler.named_domains.auth]\npaths = []\n",
            "[scheduler.named_domains.auth]\npaths = [\"../x\"]\n",
            "[scheduler.named_domains.\"a b\"]\npaths = [\"src\"]\n",
            "[scheduler.named_domains.a]\npaths = [\"src\"]\n[scheduler.named_domains.b]\npaths = [\"src/\"]\n",
        ] {
            assert!(resolve_with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_firecracker_sandbox_and_its_section_are_read() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        let resolved = resolve_with(
            "[validation]\nsandbox = \"firecracker\"\n[firecracker]\nkernel = \"/vm/vmlinux\"\nrootfs = \"/vm/rootfs.ext4\"\nvcpus = 4\n",
        )
        .unwrap();
        assert_eq!(resolved.validation.sandbox, ValidationSandbox::Firecracker);
        let firecracker = resolved.firecracker.unwrap();
        assert_eq!(firecracker.kernel, PathBuf::from("/vm/vmlinux"));
        assert_eq!(firecracker.binary, PathBuf::from("firecracker"));
        assert_eq!((firecracker.vcpus, firecracker.memory_mib), (4, 2048));
        assert!(
            resolve_with("[firecracker]\nkernal = \"/x\"").is_err(),
            "a misspelled key is refused"
        );
    }

    #[test]
    fn the_tester_is_on_unless_turned_off() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert!(resolve_with("").unwrap().tester);
        assert!(resolve_with("[tester]\nenabled = true").unwrap().tester);
        assert!(!resolve_with("[tester]\nenabled = false").unwrap().tester);
        assert!(
            resolve_with("[tester]\nenable = false").is_err(),
            "a misspelled key is refused"
        );
    }

    #[test]
    fn the_validation_section_sets_the_cache_and_cold_limit() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        let defaults = resolve_with("").unwrap().validation;
        assert!(defaults.cache);
        assert_eq!(
            defaults.cold_timeout,
            std::time::Duration::from_secs(DEFAULT_COLD_TIMEOUT_SECS)
        );

        let set = resolve_with("[validation]\ncache = false\ncold_timeout_secs = 60")
            .unwrap()
            .validation;
        assert!(!set.cache);
        assert_eq!(set.cold_timeout, std::time::Duration::from_secs(60));
        assert_eq!(
            defaults.idle_slot,
            Some(std::time::Duration::from_secs(
                DEFAULT_IDLE_SLOT_DAYS * 24 * 60 * 60
            ))
        );
        let kept = resolve_with("[validation]\nidle_slot_days = 0")
            .unwrap()
            .validation;
        assert_eq!(kept.idle_slot, None);

        assert!(resolve_with("[validation]\ncold_timeout_secs = 0").is_err());
        assert!(resolve_with("[validation]\nslots = 2").is_err());
    }

    #[test]
    fn container_validation_needs_a_sandbox_image_and_the_warm_slot() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig =
                toml::from_str(section).map_err(|error| error.to_string())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|error| error.to_string())
        };
        assert_eq!(
            resolve_with("").unwrap().validation.sandbox,
            ValidationSandbox::Host
        );
        let image = "[agent_sandbox]\nimage = \"local/rust\"\n";
        assert_eq!(
            resolve_with(&format!("{image}[validation]\nsandbox = \"oci\""))
                .unwrap()
                .validation
                .sandbox,
            ValidationSandbox::Oci
        );

        let no_image = resolve_with("[validation]\nsandbox = \"oci\"").unwrap_err();
        assert!(no_image.contains("requires [agent_sandbox]"), "{no_image}");
        let no_cache = resolve_with(&format!(
            "{image}[validation]\nsandbox = \"oci\"\ncache = false"
        ))
        .unwrap_err();
        assert!(no_cache.contains("validation.cache = true"), "{no_cache}");
        assert!(resolve_with("[validation]\nsandbox = \"vm\"").is_err());
    }

    /// ADR-0024 Decisions 5 and 6: `[subagents]` raises how many change
    /// agents run at once on a local model, within 1 to 8, and brings
    /// `run_coding_task` back.
    #[test]
    fn the_subagents_section_sets_local_agents_and_run_coding_task() {
        use super::super::chat::SubagentSettings;
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map(|config| config.subagents)
                .map_err(|_| ())
        };
        let cases = [
            (
                "",
                Ok(SubagentSettings {
                    local_at_once: 1,
                    run_coding_task: false,
                }),
            ),
            (
                "[subagents]\nlocal_at_once = 8\nrun_coding_task = true",
                Ok(SubagentSettings {
                    local_at_once: 8,
                    run_coding_task: true,
                }),
            ),
            ("[subagents]\nlocal_at_once = 0", Err(())),
            ("[subagents]\nlocal_at_once = 9", Err(())),
            ("[subagents]\nremote_at_once = 2", Err(())),
        ];
        for (section, expected) in cases {
            assert_eq!(resolve_with(section), expected, "{section}");
        }
    }

    #[test]
    fn the_sessions_section_sets_what_an_unanswered_prompt_does() {
        use super::super::chat::{AutomateMerge, SessionSettings};
        use koteli_protocol::UnattendedMode;
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map(|config| config.conversations)
                .map_err(|_| ())
        };
        let set = SessionSettings {
            unattended: UnattendedMode::Automate,
            unattended_wait: std::time::Duration::from_secs(600),
            automate_merge: AutomateMerge::Merge,
        };
        // WHY both names: `[conversations]` is read the same for one
        // migration release.
        for table in ["[sessions]", "[conversations]"] {
            let cases = [
                ("", Ok(SessionSettings::default())),
                (
                    "\nunattended = \"automate\"\nunattended_wait = 600\nautomate_merge = \"merge\"",
                    Ok(set),
                ),
                ("\nunattended_wait = 0", Err(())),
                ("\nunattended = \"never\"", Err(())),
                ("\nautomate_merge = \"always\"", Err(())),
                ("\nwait = 5", Err(())),
            ];
            for (body, expected) in cases {
                let section = if body.is_empty() {
                    String::new()
                } else {
                    format!("{table}{body}")
                };
                assert_eq!(resolve_with(&section), expected, "{section}");
            }
        }
        let both = "[sessions]\nunattended = \"automate\"\n[conversations]\nunattended = \"wait\"";
        assert_eq!(
            resolve_with(both).unwrap().unattended,
            UnattendedMode::Automate,
            "[sessions] wins over its old name"
        );
        assert_eq!(
            SessionSettings::default().unattended_wait,
            std::time::Duration::from_secs(86_400)
        );
    }

    /// The old table name is warned about, alone or beside the new one; the
    /// new name alone is not.
    #[test]
    fn the_old_sessions_table_name_is_warned_about() {
        let table = |text: &str| -> Option<SessionsFileConfig> {
            let file: DaemonFileConfig = toml::from_str(text).unwrap();
            file.sessions.or(file.conversations)
        };
        let new = table("[sessions]\nunattended = \"wait\"");
        let old = table("[conversations]\nunattended = \"wait\"");

        assert!(session_table(new, None).1.is_empty());
        assert!(session_table(None, None).1.is_empty());
        let (used, warned) = session_table(None, old);
        assert!(used.is_some());
        assert!(warned[0].contains("now [sessions]"), "{warned:?}");
        let (_, warned) = session_table(new, old);
        assert!(
            warned[0].contains("[conversations] is ignored"),
            "{warned:?}"
        );
    }

    #[test]
    fn the_events_section_sets_the_journal_retention() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).map_err(|_| ())?;
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
                .map_err(|_| ())
        };
        assert_eq!(
            resolve_with("").unwrap().events,
            EventJournalSettings::default()
        );
        let set = resolve_with(
            "[events]
max_age_days = 2
max_bytes = 1048576",
        )
        .unwrap()
        .events;
        assert_eq!(
            set.max_age,
            std::time::Duration::from_secs(2 * 24 * 60 * 60)
        );
        assert_eq!(set.max_bytes, 1_048_576);

        assert!(
            resolve_with(
                "[events]
max_age_days = 0"
            )
            .is_err()
        );
        assert!(
            resolve_with(
                "[events]
max_bytes = 0"
            )
            .is_err()
        );
        assert!(
            resolve_with(
                "[events]
keep = true"
            )
            .is_err()
        );
    }

    #[test]
    fn the_orchestration_section_sets_spawn_limits_within_their_bounds() {
        let resolve_with = |section: &str| {
            let file: DaemonFileConfig = toml::from_str(section).unwrap();
            resolve_daemon_config(DaemonConfigOverrides::default(), file, PathBuf::from("/p"))
        };

        assert_eq!(
            resolve_with("").unwrap().spawn_limits,
            SpawnLimits::default()
        );
        let set = resolve_with("[orchestration]\nmax_depth = 5\nmax_children_per_task = 1")
            .unwrap()
            .spawn_limits;
        assert_eq!(
            set,
            SpawnLimits {
                max_depth: 5,
                max_children: 1
            }
        );
        for (section, key) in [
            ("[orchestration]\nmax_depth = 1", "max_depth"),
            ("[orchestration]\nmax_depth = 6", "max_depth"),
            (
                "[orchestration]\nmax_children_per_task = 0",
                "max_children_per_task",
            ),
            (
                "[orchestration]\nmax_children_per_task = 17",
                "max_children_per_task",
            ),
        ] {
            let Err(DaemonConfigError::Invalid(message)) = resolve_with(section) else {
                panic!("{section}: expected a startup error");
            };
            assert!(message.contains(key), "{message}");
        }
        assert!(toml::from_str::<DaemonFileConfig>("[orchestration]\nmax_width = 2").is_err());
    }

    #[test]
    fn command_tools_resolve_and_a_broken_one_stops_startup_naming_it() {
        let resolve = |toml_text: &str| {
            resolve_daemon_config(
                DaemonConfigOverrides::default(),
                toml::from_str(toml_text).unwrap(),
                PathBuf::from("/p"),
            )
        };
        let entry = |name: &str, args: &str| {
            format!(
                "[[command_tool]]\nname = \"{name}\"\ndescription = \"d\"\nprogram = \"python3\"\nargs = {args}\n[command_tool.parameters]\nvalue = \"v\"\n"
            )
        };

        let resolved = resolve(&entry("convert_units", r#"["convert.py", "{value}"]"#)).unwrap();
        assert_eq!(resolved.command_tools.len(), 1);
        assert_eq!(resolved.command_tools[0].name, "convert_units");
        assert!(
            resolve_daemon_config(
                DaemonConfigOverrides::default(),
                DaemonFileConfig::default(),
                PathBuf::from("/p"),
            )
            .unwrap()
            .command_tools
            .is_empty()
        );

        for (text, expected) in [
            (
                entry("bash", r#"["{value}"]"#),
                "'bash': the name belongs to a built-in tool",
            ),
            (
                entry("convert_units", r#"["{other}"]"#),
                "'convert_units': {other} names no",
            ),
        ] {
            let Err(DaemonConfigError::Invalid(reason)) = resolve(&text) else {
                panic!("expected a startup error for {expected}");
            };
            assert!(reason.contains(expected), "{expected}: {reason}");
        }
    }

    #[test]
    fn the_working_directorys_project_config_does_not_reach_the_daemon() {
        let root = std::env::temp_dir().join(format!(
            "koteli-application-config-env-test-{}",
            koteli_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".koteli")).unwrap();
        // Both files would fail the daemon outright if it still read them.
        fs::write(root.join(".koteli/.env"), "BROKEN='unterminated").unwrap();
        fs::write(root.join(".koteli/koteli.toml"), "workers = [broken").unwrap();

        let result = load_daemon_config(DaemonConfigOverrides::default(), &root);

        // The user's own `~/.koteli` still applies, so a home config that is
        // itself broken may fail here; what must not appear is this project.
        if let Err(error) = result {
            let rendered = error.to_string();
            assert!(
                !rendered.contains(&root.display().to_string()),
                "daemon read the working directory's project config: {rendered}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn debug_output_redacts_api_keys() {
        let config = DaemonConfigOverrides {
            llm_api_key: Some("super-secret".into()),
            ..DaemonConfigOverrides::default()
        };

        let rendered = format!("{config:?}");

        assert!(!rendered.contains("super-secret"));
        assert!(rendered.contains("<redacted>"));
    }

    /// I-082 S10: a file that still sets a model key is refused, naming the
    /// keys and how to move them; a file without one loads.
    #[test]
    fn a_model_key_in_koteli_toml_is_refused_with_the_way_to_move_it() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("koteli.toml");
        fs::write(
            &path,
            "workers = 2\nllm_provider = \"kilo\"\nllm_api_key = \"k\"\n",
        )
        .unwrap();

        let Err(DaemonConfigError::Invalid(message)) =
            merge_config_files(vec![path.clone()], path.clone())
        else {
            panic!("expected the moved keys to be refused");
        };
        assert!(message.contains("llm_provider, llm_api_key"), "{message}");
        assert!(message.contains("koteli-cli login"), "{message}");
        assert!(
            message.contains("2026-12-models-leave-koteli-toml.md"),
            "{message}"
        );
        assert!(
            !message.contains("\"k\""),
            "the key's value is never repeated"
        );

        fs::write(&path, "workers = 2\n").unwrap();
        assert_eq!(
            merge_config_files(vec![path.clone()], path)
                .unwrap()
                .workers,
            Some(2)
        );
    }

    /// I-082 S10: with no `--llm-provider`, the daemon runs on the model
    /// chosen last; an unreadable choice leaves it with no model (I-088).
    #[test]
    fn the_daemon_runs_on_the_model_chosen_last() {
        let resolve = || {
            resolve_daemon_config(
                DaemonConfigOverrides::default(),
                DaemonFileConfig::default(),
                PathBuf::from("project"),
            )
            .unwrap()
        };
        let mut config = resolve();
        apply_remembered_model(&mut config, Ok(Some("kilo/nvidia/nemotron:free".into())));
        assert_eq!(config.llm_provider, "kilo");
        assert_eq!(config.llm_model.as_deref(), Some("nvidia/nemotron:free"));

        for unusable in [
            Ok(None),
            Err("broken".to_owned()),
            Ok(Some("no-slash".into())),
        ] {
            let mut config = resolve();
            apply_remembered_model(&mut config, unusable);
            assert_eq!(config.llm_provider, "");
        }
    }

    #[test]
    fn rejects_unusable_or_colliding_listener_ports() {
        for (port, http_port) in [(0, 42138), (42137, 0), (42137, 42137)] {
            let error = resolve_daemon_config(
                DaemonConfigOverrides {
                    port: Some(port),
                    http_port: Some(http_port),
                    ..DaemonConfigOverrides::default()
                },
                DaemonFileConfig::default(),
                PathBuf::from("project"),
            )
            .unwrap_err();

            assert!(matches!(error, DaemonConfigError::Invalid(_)));
        }
    }
}
