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

    /// The daemon stopped while the task was unfinished; a later start found
    /// its record. Nothing resumes it: a human may retry it.
    #[error("Task interrupted: the daemon stopped before it finished; retry it to run it again")]
    Interrupted,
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

    /// The attempt made no progress (I-075 S2): its calls kept failing, it
    /// repeated one call, or it wrote nothing for long.
    #[error("stalled: {0}")]
    Stalled(String),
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

    /// The project path policy refused `path` while resolving it on disk:
    /// a symbolic-link or reparse-point component, an escape from the
    /// project root, or a path the resolver does not accept.
    ///
    /// WHY apart from `InvalidPath`: a tool records this refusal in the
    /// audit trail, and it must not parse text to tell a policy decision
    /// from the state of the filesystem.
    #[error("Invalid repository path {path}: {reason}")]
    PathRefused { path: PathBuf, reason: String },

    #[error("Repository I/O failed while {operation} at {path}: {reason}")]
    Io {
        operation: String,
        path: PathBuf,
        reason: String,
    },

    #[error(
        "Repository contains interrupted transaction state at {path}; inspect or recover it before reopening"
    )]
    InterruptedTransaction { path: PathBuf },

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

    #[error("{0}")]
    ProviderError(Box<ProviderErrorDetails>),

    /// WHY the reason alone: most are koteli's own refusals of a request, not
    /// a provider's malformed answer, and read as sentences.
    #[error("{reason}")]
    InvalidResponse { reason: String },

    /// A request longer than the model's context window; 0 where the
    /// provider did not say how long it was, or how long it may be.
    #[error("{}", context_window_full(*.tokens, *.limit))]
    ContextOverflow { tokens: u64, limit: u64 },

    #[error("Rate limited, retry after {retry_after:?}")]
    RateLimited { retry_after: Duration },
}

fn context_window_full(tokens: u64, limit: u64) -> String {
    let counted = match (tokens, limit) {
        (0, _) | (_, 0) => String::new(),
        _ => format!(": {tokens} tokens, limit {limit}"),
    };
    format!(
        "Context window full{counted}. Start a new session, compact this one (/compact in the \
         TUI), or give the model a larger window"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderErrorDetails {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub kind: ProviderErrorKind,
    #[serde(default)]
    pub status_code: Option<u16>,
    #[serde(default)]
    pub retry_after: Option<Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default)]
    pub attempt_count: usize,
    pub message: String,
}

/// The line every client shows for a failed model call: what happened and
/// what to do about it, then the provider's own words (I-105 S3).
impl std::fmt::Display for ProviderErrorDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            provider, message, ..
        } = self;
        let Some(status) = self.status_code else {
            // No server answered: `message` is the whole story. koteli's own
            // refusals (no model picked) name no provider.
            return match provider.as_str() {
                "" => f.write_str(message),
                provider => write!(f, "{provider}: {message}"),
            };
        };
        match self.kind {
            // WHY apart from 401: the key is known and may not do this, use
            // this model for one, so logging in again changes nothing.
            ProviderErrorKind::Auth if status == 403 => write!(
                f,
                "{provider} does not allow this with your key (HTTP {status}): pick another \
                 model, or check what the key may use"
            ),
            ProviderErrorKind::Auth => write!(
                f,
                "{provider} refused the key (HTTP {status}): log in again with \
                 `koteli-cli login {provider}` (TUI: /login)"
            ),
            ProviderErrorKind::Quota => write!(
                f,
                "{provider} has no credit or quota left for this key (HTTP {status}): add some, \
                 or pick another model"
            ),
            ProviderErrorKind::InvalidRequest if status == 404 => {
                write!(f, "{provider} has no ")?;
                match &self.model {
                    Some(model) => write!(f, "model '{model}'")?,
                    None => f.write_str("such model")?,
                }
                write!(
                    f,
                    " at its address (HTTP {status}): `koteli-cli models` lists those it has \
                     (TUI: /models)"
                )
            }
            ProviderErrorKind::InvalidRequest => {
                write!(f, "{provider} refused the request (HTTP {status})")
            }
            ProviderErrorKind::RateLimit => write!(
                f,
                "{provider} takes no more requests for now (HTTP {status}): wait a little, or \
                 pick another model"
            ),
            ProviderErrorKind::Server
            | ProviderErrorKind::NotReady
            | ProviderErrorKind::Timeout => write!(
                f,
                "{provider} failed (HTTP {status}): try again in a little"
            ),
            ProviderErrorKind::Network | ProviderErrorKind::InvalidResponse => {
                write!(f, "{provider} gave no usable answer (HTTP {status})")
            }
        }?;
        write!(f, ". It answered: {message}")
    }
}

impl LLMError {
    /// The provider could not answer for now: rate limited, overloaded,
    /// unreachable, or too slow. The same request may succeed later, unlike
    /// an auth, quota, or invalid-request error.
    pub fn is_provider_unavailable(&self) -> bool {
        match self {
            Self::Timeout { .. } | Self::RateLimited { .. } => true,
            Self::ProviderError(details) => matches!(
                details.kind,
                ProviderErrorKind::RateLimit
                    | ProviderErrorKind::Server
                    | ProviderErrorKind::Network
                    | ProviderErrorKind::Timeout
                    | ProviderErrorKind::NotReady
            ),
            Self::TokenLimit { .. }
            | Self::InvalidResponse { .. }
            | Self::ContextOverflow { .. } => false,
        }
    }

    pub fn provider_error(
        provider: impl Into<String>,
        kind: ProviderErrorKind,
        status_code: Option<u16>,
        retry_after: Option<Duration>,
        message: impl Into<String>,
    ) -> Self {
        Self::ProviderError(Box::new(ProviderErrorDetails {
            provider: provider.into(),
            model: None,
            kind,
            status_code,
            retry_after,
            request_id: None,
            attempt_count: 0,
            message: message.into(),
        }))
    }

    pub fn with_provider_context(
        mut self,
        model: impl Into<String>,
        request_id: Option<String>,
        attempt_count: usize,
    ) -> Self {
        if let Self::ProviderError(details) = &mut self {
            details.model = Some(model.into());
            details.request_id = request_id;
            details.attempt_count = attempt_count;
        }
        self
    }

    pub fn attempt_count(&self) -> usize {
        match self {
            Self::ProviderError(details) => details.attempt_count,
            _ => 0,
        }
    }

    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::ProviderError(details) => details.request_id.as_deref(),
            _ => None,
        }
    }

    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::ProviderError(details) => details.status_code,
            _ => None,
        }
    }

    pub fn provider_kind(&self) -> ProviderErrorKind {
        match self {
            Self::Timeout { .. } => ProviderErrorKind::Timeout,
            Self::ProviderError(details) => details.kind,
            Self::InvalidResponse { .. } => ProviderErrorKind::InvalidResponse,
            Self::RateLimited { .. } => ProviderErrorKind::RateLimit,
            Self::TokenLimit { .. } | Self::ContextOverflow { .. } => {
                ProviderErrorKind::InvalidRequest
            }
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::ProviderError(details) => details.retry_after,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_error_keeps_legacy_wire_shape_with_new_fields_defaulted() {
        let legacy = serde_json::json!({
            "ProviderError": {
                "provider": "test",
                "kind": "server",
                "status_code": 500,
                "retry_after": null,
                "message": "failed"
            }
        });

        let error: LLMError = serde_json::from_value(legacy).unwrap();
        assert_eq!(error.attempt_count(), 0);
        assert_eq!(error.request_id(), None);
        let encoded = serde_json::to_value(error).unwrap();
        assert_eq!(encoded["ProviderError"]["provider"], "test");
        assert_eq!(encoded["ProviderError"]["status_code"], 500);
    }

    /// I-105 S3: a user reads this line in every client, so it is one plain
    /// sentence with the next step, then what the provider said.
    #[test]
    fn a_providers_refusal_says_what_happened_and_what_to_do() {
        let text = |kind, status, message: &str| {
            LLMError::provider_error("acme", kind, status, None, message)
                .with_provider_context("large", None, 1)
                .to_string()
        };
        for (kind, status, expected) in [
            (
                ProviderErrorKind::Auth,
                401,
                "acme refused the key (HTTP 401): log in again with `koteli-cli login acme` \
                 (TUI: /login). It answered: no",
            ),
            (
                ProviderErrorKind::Auth,
                403,
                "acme does not allow this with your key (HTTP 403): pick another model, or check \
                 what the key may use. It answered: no",
            ),
            (
                ProviderErrorKind::Quota,
                402,
                "acme has no credit or quota left for this key (HTTP 402): add some, or pick \
                 another model. It answered: no",
            ),
            (
                ProviderErrorKind::InvalidRequest,
                404,
                "acme has no model 'large' at its address (HTTP 404): `koteli-cli models` lists \
                 those it has (TUI: /models). It answered: no",
            ),
            (
                ProviderErrorKind::InvalidRequest,
                400,
                "acme refused the request (HTTP 400). It answered: no",
            ),
            (
                ProviderErrorKind::RateLimit,
                429,
                "acme takes no more requests for now (HTTP 429): wait a little, or pick another \
                 model. It answered: no",
            ),
            (
                ProviderErrorKind::Server,
                503,
                "acme failed (HTTP 503): try again in a little. It answered: no",
            ),
        ] {
            assert_eq!(text(kind, Some(status), "no"), expected);
        }
        assert_eq!(
            text(ProviderErrorKind::Network, None, "cannot reach http://h:1"),
            "acme: cannot reach http://h:1"
        );
        // koteli's own words for a turn with no model name no provider.
        let setup = LLMError::provider_error("", ProviderErrorKind::Auth, None, None, "No model");
        assert_eq!(setup.to_string(), "No model");
        let refused = LLMError::InvalidResponse {
            reason: "this daemon serves /a".into(),
        };
        assert_eq!(refused.to_string(), "this daemon serves /a");
    }

    #[test]
    fn only_a_provider_that_may_answer_later_is_unavailable() {
        let provider = |kind| LLMError::provider_error("p", kind, None, None, "x");
        for kind in [
            ProviderErrorKind::RateLimit,
            ProviderErrorKind::Server,
            ProviderErrorKind::Network,
            ProviderErrorKind::Timeout,
            ProviderErrorKind::NotReady,
        ] {
            assert!(provider(kind).is_provider_unavailable(), "{kind:?}");
        }
        for kind in [
            ProviderErrorKind::Auth,
            ProviderErrorKind::Quota,
            ProviderErrorKind::InvalidRequest,
            ProviderErrorKind::InvalidResponse,
        ] {
            assert!(!provider(kind).is_provider_unavailable(), "{kind:?}");
        }
        assert!(
            LLMError::RateLimited {
                retry_after: Duration::from_secs(1)
            }
            .is_provider_unavailable()
        );
        assert!(
            !LLMError::TokenLimit {
                requested: 2,
                max: 1
            }
            .is_provider_unavailable()
        );
    }
}
