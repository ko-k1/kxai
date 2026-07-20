use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::capability::Capability;
use crate::id::{AgentId, CommitId, ResourceId, SnapshotId, TaskId, TraitId};
use crate::task::TaskState;

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum SystemError {
    #[error("Task error: {0}")]
    Task(#[from] TaskError),

    #[error("Agent error: {0}")]
    Agent(#[from] AgentError),

    #[error("Repository error: {0}")]
    Repository(#[from] RepoError),

    #[error("Build error: {0}")]
    Build(#[from] BuildError),

    #[error("LLM error: {0}")]
    LLM(#[from] LLMError),

    #[error("Consistency error: {0}")]
    Consistency(#[from] ConsistencyError),

    #[error("Capability violation: {0}")]
    Capability(#[from] CapabilityViolation),

    #[error("Resource error: {0}")]
    Resource(#[from] ResourceError),

    #[error("Timeout: {operation} after {duration:?}")]
    Timeout {
        operation: String,
        duration: Duration,
    },

    #[error("Internal error: {0}")]
    Internal(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum TaskError {
    #[error("Dependency failed: {task_id} - {reason}")]
    DependencyFailed { task_id: TaskId, reason: String },

    #[error("Task cancelled by user: {task_id}")]
    Cancelled { task_id: TaskId },

    #[error("Budget exceeded: {kind} limit {limit}, actual {actual}")]
    BudgetExceeded {
        kind: BudgetKind,
        limit: u64,
        actual: u64,
    },

    #[error("Invalid state transition: expected {expected:?}, actual {actual:?}")]
    InvalidState {
        expected: TaskState,
        actual: TaskState,
    },

    #[error("Retry exhausted after {attempts} attempts: {last_error}")]
    RetryExhausted {
        attempts: u8,
        last_error: Box<SystemError>,
    },

    #[error("Validation failed: {reasons:?} (fatal: {is_fatal})")]
    ValidationFailed {
        reasons: Vec<String>,
        is_fatal: bool,
    },

    #[error("Task timeout after {0:?}")]
    Timeout(Duration),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum BudgetKind {
    Tokens,
    Duration,
    Retries,
}

impl std::fmt::Display for BudgetKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BudgetKind::Tokens => write!(f, "tokens"),
            BudgetKind::Duration => write!(f, "duration"),
            BudgetKind::Retries => write!(f, "retries"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum AgentError {
    #[error("Spawn failed: {0}")]
    SpawnFailed(String),

    #[error("Mailbox full for {agent_id}, dropped {dropped_messages} messages")]
    MailboxFull {
        agent_id: AgentId,
        dropped_messages: u64,
    },

    #[error("Capability violation: {0}")]
    CapabilityViolation(#[from] CapabilityViolation),

    #[error("Unexpected termination for {agent_id}, exit code: {exit_code}")]
    UnexpectedTermination { agent_id: AgentId, exit_code: i32 },

    #[error("Mailbox timeout for {agent_id}, waited {waited:?}")]
    MailboxTimeout { agent_id: AgentId, waited: Duration },
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum RepoError {
    #[error("Snapshot stale: {snapshot_id} is behind current head {current_head}")]
    SnapshotStale {
        snapshot_id: SnapshotId,
        current_head: CommitId,
    },

    #[error("File not found: {0}")]
    FileNotFound(PathBuf),

    #[error("Invalid repository path {path}: {reason}")]
    InvalidPath { path: PathBuf, reason: String },

    #[error("Repository I/O failed while {operation} at {path}: {reason}")]
    Io {
        operation: String,
        path: PathBuf,
        reason: String,
    },

    #[error("Write denied: {path} by {agent} - {capability:?}")]
    WriteDenied {
        path: PathBuf,
        agent: AgentId,
        capability: Capability,
    },

    #[error("Merge conflict: {path} - {details}")]
    MergeConflict { path: PathBuf, details: String },

    #[error("Rollback failed for {snapshot}: {reason}")]
    RollbackFailed {
        snapshot: SnapshotId,
        reason: String,
    },

    #[error("Lock poisoned: {0}")]
    LockPoisoned(String),

    #[error("Invalid glob pattern: {0}")]
    InvalidGlobPattern(String),

    #[error("Blob too large: {size} bytes (max {max})")]
    BlobTooLarge { size: u64, max: u64 },

    #[error("Corrupt content blob {id}: actual hash is {actual}")]
    CorruptBlob { id: String, actual: String },

    #[error("Corrupt repository tree {id}: actual hash is {actual}")]
    CorruptTree { id: String, actual: String },

    #[error(
        "Semantic conflict: affected traits {affected_traits:?}, impacted agents {impacted_agents:?}"
    )]
    SemanticConflict {
        affected_traits: Vec<TraitId>,
        impacted_agents: Vec<AgentId>,
    },

    #[error("Proposal not found: {0:?}")]
    ProposalNotFound(crate::id::ProposalId),
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum BuildError {
    #[error("Compilation failed for {target}: {errors:?}")]
    Compilation {
        target: String,
        errors: Vec<CompileError>,
    },

    #[error("Test failure: {test} - {output}")]
    TestFailure { test: String, output: String },

    #[error("Lint violation in {file}: {violations:?}")]
    LintViolation {
        file: PathBuf,
        violations: Vec<LintViolation>,
    },

    #[error("Security policy violation: {file} - {policy}")]
    SecurityPolicy { file: PathBuf, policy: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompileError {
    pub line: u32,
    pub column: u32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintViolation {
    pub line: u32,
    pub rule: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderErrorKind {
    Auth,
    RateLimit,
    Quota,
    Network,
    Timeout,
    #[default]
    Server,
    InvalidRequest,
    NotReady,
    InvalidResponse,
}

impl ProviderErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::RateLimit => "rate_limit",
            Self::Quota => "quota",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Server => "server",
            Self::InvalidRequest => "invalid_request",
            Self::NotReady => "not_ready",
            Self::InvalidResponse => "invalid_response",
        }
    }
}

impl std::fmt::Display for ProviderErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum LLMError {
    #[error("LLM timeout for model {model} after {duration:?}")]
    Timeout { model: String, duration: Duration },

    #[error("Token limit: requested {requested}, max {max}")]
    TokenLimit { requested: u64, max: u64 },

    #[error("Provider error: {provider} - {status_code:?} - {kind} - {message}")]
    ProviderError {
        provider: String,
        #[serde(default)]
        kind: ProviderErrorKind,
        status_code: Option<u16>,
        #[serde(default)]
        retry_after: Option<Duration>,
        message: String,
    },

    #[error("Invalid response: {reason}")]
    InvalidResponse { reason: String },

    #[error("Context overflow: {tokens} tokens, limit {limit}")]
    ContextOverflow { tokens: u64, limit: u64 },

    #[error("Rate limited, retry after {retry_after:?}")]
    RateLimited { retry_after: Duration },
}

impl LLMError {
    pub fn provider_error(
        provider: impl Into<String>,
        kind: ProviderErrorKind,
        status_code: Option<u16>,
        retry_after: Option<Duration>,
        message: impl Into<String>,
    ) -> Self {
        Self::ProviderError {
            provider: provider.into(),
            kind,
            status_code,
            retry_after,
            message: message.into(),
        }
    }

    pub fn provider_kind(&self) -> ProviderErrorKind {
        match self {
            Self::Timeout { .. } => ProviderErrorKind::Timeout,
            Self::ProviderError { kind, .. } => *kind,
            Self::InvalidResponse { .. } => ProviderErrorKind::InvalidResponse,
            Self::RateLimited { .. } => ProviderErrorKind::RateLimit,
            Self::TokenLimit { .. } | Self::ContextOverflow { .. } => {
                ProviderErrorKind::InvalidRequest
            }
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::ProviderError { retry_after, .. } => *retry_after,
            Self::RateLimited { retry_after } => Some(*retry_after),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum ConsistencyError {
    #[error("Deadlock detected: agents {agents:?} on resources {resources:?}")]
    DeadlockDetected {
        agents: Vec<AgentId>,
        resources: Vec<ResourceId>,
    },

    #[error("Lock conflict: {resource} held by {held_by}, requested by {requested_by}")]
    LockConflict {
        resource: ResourceId,
        held_by: AgentId,
        requested_by: AgentId,
    },

    #[error("Lock timeout: {resource} held by {holder} for {duration:?}")]
    LockTimeout {
        resource: ResourceId,
        holder: AgentId,
        duration: Duration,
    },

    #[error("Snapshot stale: expected {expected}, actual {actual}")]
    SnapshotStale {
        expected: SnapshotId,
        actual: SnapshotId,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum CapabilityViolation {
    #[error("Insufficient permissions for {agent}: required {required:?}, has {actual:?}")]
    InsufficientPermissions {
        agent: AgentId,
        required: Capability,
        actual: Vec<Capability>,
    },

    #[error("Resource out of scope: {agent} tried to access {path}, task scope {task_scope:?}")]
    ResourceOutOfScope {
        agent: AgentId,
        path: PathBuf,
        task_scope: Vec<PathBuf>,
    },

    #[error("Action denied: {agent} cannot {action:?} on {resource}")]
    ActionDenied {
        agent: AgentId,
        action: super::capability::Action,
        resource: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Error)]
pub enum ResourceError {
    #[error("Token budget exceeded: budget {budget}, consumed {consumed}")]
    TokenBudgetExceeded { budget: u64, consumed: u64 },

    #[error("Concurrency limit reached: limit {limit} for domain {domain}")]
    ConcurrencyLimitReached { limit: u64, domain: String },

    #[error("Disk quota exceeded: {path}, quota {quota}")]
    DiskQuotaExceeded { path: PathBuf, quota: u64 },

    #[error("Memory quota exceeded for {agent}: quota {quota}")]
    MemoryQuotaExceeded { agent: AgentId, quota: u64 },
}
