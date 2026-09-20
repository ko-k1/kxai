//! Daemon discovery and status DTOs.

use std::fmt;

use serde::{Deserialize, Serialize};

pub use koteli_shared::protocol::status::DaemonStatusResult;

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
}
