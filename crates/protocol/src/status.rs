//! Daemon discovery and status DTOs.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::provider::ProviderStatus;

/// Endpoint schema assigned to legacy `daemon.json` files with no version.
pub const LEGACY_ENDPOINT_VERSION: u16 = 0;
/// Endpoint schema emitted by the current daemon.
pub const CURRENT_ENDPOINT_VERSION: u16 = 1;

const fn legacy_endpoint_version() -> u16 {
    LEGACY_ENDPOINT_VERSION
}

fn loopback_host() -> String {
    "127.0.0.1".to_owned()
}

/// Complete daemon connection identity persisted in `daemon.json`.
///
/// `host`, `endpoint_version`, and the optional identity fields all have
/// compatibility defaults so endpoint files written before Phase 8 continue
/// to decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonEndpoint {
    #[serde(default = "loopback_host")]
    pub host: String,
    pub port: u16,
    pub pid: u32,
    pub version: String,
    #[serde(default = "legacy_endpoint_version")]
    pub endpoint_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<String>,
    /// Loopback port of the daemon's HTTP API and dashboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_port: Option<u16>,
    /// The token a client authenticates with; `None` looks it up by port.
    ///
    /// WHY skipped: endpoint records are written into project directories
    /// other users may read, and the secret must never reach one.
    #[serde(skip)]
    pub auth_token: Option<crate::ClientToken>,
    /// The SHA-256 fingerprint (`sha256:<hex>`) of the daemon's TLS
    /// certificate: when set, the client connects over TLS and accepts only
    /// that certificate (ADR-0016 Decision 4).
    ///
    /// WHY skipped: it comes from the user's stored remote, never from an
    /// endpoint record.
    #[serde(skip)]
    pub tls_fingerprint: Option<String>,
}

impl DaemonEndpoint {
    /// Construct an address-only endpoint for an explicit/manual connection.
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            pid: 0,
            version: "unknown".to_owned(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: None,
            instance_id: None,
            started_at_unix_ms: None,
            project_root: None,
            http_port: None,
            auth_token: None,
            tls_fingerprint: None,
        }
    }

    /// Construct the conventional loopback endpoint.
    pub fn loopback(port: u16) -> Self {
        Self::new(loopback_host(), port)
    }

    /// Host and port formatted for diagnostics.
    pub fn authority(&self) -> String {
        if self.host.contains(':') && !(self.host.starts_with('[') && self.host.ends_with(']')) {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.host.trim().is_empty() || self.host.trim() != self.host {
            return Err("host must be non-empty and contain no surrounding whitespace");
        }
        if self.port == 0 {
            return Err("port cannot be zero");
        }
        if self.instance_id.as_deref().is_some_and(str::is_empty) {
            return Err("instance_id must be omitted or non-empty");
        }
        Ok(())
    }

    /// Whether two endpoint records identify the same daemon process instance.
    ///
    /// Current records compare their opaque instance IDs. Two legacy records
    /// fall back to the old PID/address tuple. A legacy/current mixture never
    /// compares equal, preventing an old replacement file from being removed.
    pub fn same_instance(&self, other: &Self) -> bool {
        match (&self.instance_id, &other.instance_id) {
            (Some(left), Some(right)) => left == right,
            (None, None) => {
                self.pid == other.pid
                    && self.host.eq_ignore_ascii_case(&other.host)
                    && self.port == other.port
            }
            _ => false,
        }
    }
}

impl fmt::Display for DaemonEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.authority())
    }
}

/// Compatibility name for Rust callers migrating from the pre-Phase 8 API.
#[deprecated(note = "use DaemonEndpoint")]
pub type DaemonInfo = DaemonEndpoint;

/// Public daemon status snapshot.
///
/// Process-local API keys, provider endpoints, and sampling parameters are not
/// representable by this DTO.
///
/// ```compile_fail
/// use koteli_protocol::DaemonStatusResult;
/// let mut status: DaemonStatusResult = serde_json::from_str("{}").unwrap();
/// status.llm_api_key = Some("secret".into());
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatusResult {
    #[serde(default)]
    pub total_tasks: usize,
    /// This daemon's node id and rank (I-058 S2); absent from older
    /// daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_rank: Option<u32>,
    /// The public key peers verify this node's requests with (I-059 S2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_public_key: Option<String>,
    pub running_tasks: usize,
    pub queued_tasks: usize,
    pub total_events: usize,
    pub uptime_secs: u64,
    #[serde(default)]
    pub subscriber_count: usize,
    #[serde(default)]
    pub project_root: Option<String>,
    #[serde(default)]
    pub llm_provider: Option<String>,
    #[serde(default)]
    pub llm_model: Option<String>,
    #[serde(default)]
    pub provider_status: Option<ProviderStatus>,
    #[serde(default)]
    pub provider_statuses: HashMap<String, ProviderStatus>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub auto_compact: bool,
    #[serde(default)]
    pub auto_compact_threshold: Option<u8>,
    /// The agent profile clients start a new conversation with
    /// (`default_agent` in the user's `koteli.toml`), [`crate::AUTO_AGENT`]
    /// when unset; daemons older than I-049 send none, and older ones than
    /// auto mode send `build` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
    /// Protocol features this daemon speaks beyond the base methods, by
    /// name ([`SESSION_METHODS`]). A client uses a feature only when it is
    /// listed, so an older daemon, which lists none, is spoken to as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Whether this daemon runs coding tasks, and with them tasks, agents,
    /// and the world (`[subagents] run_coding_task`, I-098 S5), so a client
    /// can say why it lists none (I-101 M2). Absent from older daemons, of
    /// which a client then says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_tasks: Option<bool>,
}

/// The daemon answers the `session.*` methods
/// ([`crate::session_wire`]); without it a client uses the names they
/// replace.
pub const SESSION_METHODS: &str = "session_methods";

/// The daemon answers `session.fork` (I-094, ADR-0022); without it a
/// client says `/fork` needs a newer daemon and sends nothing.
pub const SESSION_FORK: &str = "session_fork";

/// The daemon answers `session.side_question` (I-094, ADR-0022); without it
/// a client says `/btw` needs a newer daemon and sends nothing.
pub const SIDE_QUESTIONS: &str = "side_questions";

/// The daemon lists a project's `.mcp.json` servers in `mcp.list` and
/// answers `mcp.approve` and `mcp.revoke` (I-097 S2, ADR-0023); without it
/// a client says approving needs a newer daemon and sends nothing.
pub const PROJECT_MCP_SERVERS: &str = "project_mcp_servers";

/// The daemon answers `extension.list` (I-097 S3, ADR-0023); without it a
/// client says `/plugins` needs a newer daemon and sends nothing.
pub const EXTENSIONS: &str = "extensions";

/// The daemon answers `session.steer`: a message sent into a running turn
/// joins it at its next model call; without it a client holds the message
/// and sends it as the next turn.
pub const TURN_STEERING: &str = "turn_steering";

/// The daemon sends heartbeats on an attach stream that asks for
/// [`crate::EVENT_HEARTBEAT`] (I-092, D37); without it a client cannot tell
/// a silent link from a quiet turn.
pub const HEARTBEATS: &str = "heartbeats";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_endpoint_defaults_to_loopback_and_legacy_schema() {
        let endpoint: DaemonEndpoint = serde_json::from_value(serde_json::json!({
            "pid": 41,
            "port": 42137,
            "version": "0.0.10"
        }))
        .unwrap();

        assert_eq!(endpoint.host, "127.0.0.1");
        assert_eq!(endpoint.endpoint_version, LEGACY_ENDPOINT_VERSION);
        assert!(endpoint.protocol_version.is_none());
        assert!(endpoint.instance_id.is_none());
    }

    #[test]
    fn instance_identity_prevents_pid_and_port_reuse_from_matching() {
        let mut first = DaemonEndpoint::loopback(42137);
        first.pid = 41;
        first.instance_id = Some("first".to_owned());
        let mut replacement = first.clone();
        replacement.instance_id = Some("replacement".to_owned());

        assert!(!first.same_instance(&replacement));
        assert!(replacement.same_instance(&replacement));
    }

    #[test]
    fn ipv6_authority_is_bracketed_for_diagnostics() {
        assert_eq!(DaemonEndpoint::new("::1", 42137).authority(), "[::1]:42137");
    }

    /// I-101 M2: an older daemon's status says nothing of coding tasks, and
    /// reads as not saying, never as running none.
    #[test]
    fn coding_tasks_reads_as_unknown_when_a_daemon_does_not_say() {
        let base = serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0
        });
        let older: DaemonStatusResult = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(older.coding_tasks, None);
        assert!(
            !serde_json::to_string(&older)
                .unwrap()
                .contains("coding_tasks")
        );
        let mut off = base;
        off["coding_tasks"] = serde_json::json!(false);
        let off: DaemonStatusResult = serde_json::from_value(off).unwrap();
        assert_eq!(off.coding_tasks, Some(false));
    }

    #[test]
    fn legacy_secret_fields_decode_as_unknown_and_cannot_reencode() {
        let status: DaemonStatusResult = serde_json::from_value(serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0,
            "llm_provider": "test",
            "llm_api_key": "super-secret",
            "llm_base_url": "https://private.example",
            "llm_temperature": 1.2,
            "provider_status": {
                "provider": "test",
                "model": "test-model",
                "base_url": "https://provider-private.example",
                "state": "configured",
                "updated_at": "now"
            }
        }))
        .unwrap();

        let serialized = serde_json::to_string(&status).unwrap();
        assert!(!serialized.contains("super-secret"));
        assert!(!serialized.contains("llm_api_key"));
        assert!(!serialized.contains("llm_base_url"));
        assert!(!serialized.contains("llm_temperature"));
        assert!(!serialized.contains("private.example"));
        assert!(!serialized.contains("base_url"));
    }
}
