//! Daemon endpoint file lifetime.
//!
//! WHY: endpoint publication is filesystem/discovery infrastructure, not
//! process supervision. Keeping it in `server.rs` mixed I/O + DTO mapping
//! with the `run()` select/join policy and made the RAII guard untestable
//! without pulling in the whole lifecycle.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use koteli_client::discovery;
use koteli_protocol::{CURRENT_ENDPOINT_VERSION, CURRENT_PROTOCOL_VERSION, DaemonEndpoint};
use koteli_shared::config_dir;
use tracing::{info, warn};

/// Build the endpoint DTO published for CLI/TUI/GUI discovery.
pub(crate) fn build_daemon_endpoint(
    tcp_address: SocketAddr,
    project_root: &Path,
) -> DaemonEndpoint {
    let started_at_unix_ms = current_unix_time_ms();
    DaemonEndpoint {
        host: tcp_address.ip().to_string(),
        port: tcp_address.port(),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        endpoint_version: CURRENT_ENDPOINT_VERSION,
        protocol_version: Some(CURRENT_PROTOCOL_VERSION),
        instance_id: Some(format!(
            "{}-{}",
            std::process::id(),
            current_unix_time_nanos()
        )),
        started_at_unix_ms: Some(started_at_unix_ms),
        project_root: Some(project_root.to_string_lossy().into_owned()),
    }
}

/// RAII guard for project + user endpoint files.
///
/// WHY: dropping the guard must never delete a replacement daemon's file,
/// so removal is conditional on identity match (see test).
pub(crate) struct EndpointFiles {
    project_root: PathBuf,
    endpoint: DaemonEndpoint,
    project_endpoint_written: bool,
    user_endpoint_written: bool,
}

impl EndpointFiles {
    /// Publish the project endpoint when the project has a `.koteli`, and the
    /// user endpoint best-effort.
    ///
    /// WHY: a project that never asked to be configured should not acquire a
    /// `.koteli` merely because a daemon started in it. Clients still find the
    /// daemon through `~/.koteli/daemon.json`, which carries the project root.
    pub(crate) fn publish(project_root: &Path, endpoint: DaemonEndpoint) -> anyhow::Result<Self> {
        let project_endpoint_written = config_dir::project(project_root).is_dir();
        if project_endpoint_written {
            discovery::write_endpoint_file(project_root, &endpoint)?;
            info!(
                "project daemon endpoint written to {}",
                discovery::daemon_endpoint_path(project_root).display()
            );
        } else {
            info!(
                "project daemon endpoint skipped: {} does not exist",
                config_dir::project(project_root).display()
            );
        }
        let mut files = Self {
            project_root: project_root.to_path_buf(),
            endpoint,
            project_endpoint_written,
            user_endpoint_written: false,
        };
        match discovery::write_user_endpoint_file(&files.endpoint) {
            Ok(Some(path)) => {
                files.user_endpoint_written = true;
                info!("user daemon endpoint written to {}", path.display());
            }
            Ok(None) => {
                warn!("user daemon endpoint unavailable: no user data directory");
            }
            Err(error) => {
                warn!("failed to write user daemon endpoint: {error}");
            }
        }
        Ok(files)
    }
}

impl Drop for EndpointFiles {
    fn drop(&mut self) {
        if self.project_endpoint_written {
            discovery::remove_endpoint_file_if_matches(&self.project_root, &self.endpoint);
        }
        if self.user_endpoint_written {
            discovery::remove_user_endpoint_file(&self.endpoint);
        }
    }
}

fn current_unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn current_unix_time_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_guard_preserves_a_replacement_endpoint() {
        let root = std::env::temp_dir().join(format!(
            "kotelid-endpoint-guard-{}",
            koteli_shared::id::TaskId::new()
        ));
        let owned = DaemonEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 41_001,
            pid: 10,
            version: "owned".into(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(CURRENT_PROTOCOL_VERSION),
            instance_id: Some("owned".to_owned()),
            started_at_unix_ms: Some(10),
            project_root: Some(root.to_string_lossy().into_owned()),
        };
        let replacement = DaemonEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 41_002,
            pid: 11,
            version: "replacement".into(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(CURRENT_PROTOCOL_VERSION),
            instance_id: Some("replacement".to_owned()),
            started_at_unix_ms: Some(11),
            project_root: Some(root.to_string_lossy().into_owned()),
        };
        discovery::write_endpoint_file(&root, &owned).unwrap();
        let guard = EndpointFiles {
            project_root: root.clone(),
            endpoint: owned,
            project_endpoint_written: true,
            user_endpoint_written: false,
        };
        discovery::write_endpoint_file(&root, &replacement).unwrap();

        drop(guard);

        let actual =
            discovery::read_endpoint_file(&discovery::daemon_endpoint_path(&root)).unwrap();
        assert_eq!(actual, replacement);
        discovery::remove_endpoint_file_if_matches(&root, &replacement);
        let _ = std::fs::remove_dir_all(root);
    }
}
