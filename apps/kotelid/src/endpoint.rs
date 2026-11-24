//! Daemon endpoint file lifetime.
//!
//! WHY: endpoint publication is filesystem/discovery infrastructure, not
//! process supervision. Keeping it in `server.rs` mixed I/O + DTO mapping
//! with the `run()` select/join policy and made the RAII guard untestable
//! without pulling in the whole lifecycle.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use koteli_protocol::{CURRENT_ENDPOINT_VERSION, CURRENT_PROTOCOL_VERSION, DaemonEndpoint};
use tracing::{info, warn};

pub(crate) mod file;

/// Build the endpoint DTO published for CLI/TUI/GUI discovery.
pub(crate) fn build_daemon_endpoint(
    tcp_address: SocketAddr,
    http_port: u16,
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
        http_port: Some(http_port),
        // WHY: the token reaches clients through the user's token file only.
        auth_token: None,
        tls_fingerprint: None,
    }
}

/// RAII guard for the project's and the user's endpoint records.
///
/// WHY: dropping the guard must never delete a replacement daemon's file,
/// so removal is conditional on identity match (see test).
pub(crate) struct EndpointFiles {
    /// The directory the daemon keeps for its project, when it has a home.
    state_dir: Option<PathBuf>,
    endpoint: DaemonEndpoint,
    project_endpoint_written: bool,
    user_endpoint_written: bool,
}

impl EndpointFiles {
    /// Publish the project's endpoint record in `state_dir`, and the user
    /// endpoint best-effort.
    ///
    /// WHY not in the project: working in a repository is not a reason to
    /// keep state in it. The record sits in the directory the daemon keeps
    /// for its project under `~/.koteli/runtime`, carrying the project root,
    /// by which a client started in the project or below it finds it.
    pub(crate) fn publish(
        state_dir: Option<&Path>,
        endpoint: DaemonEndpoint,
    ) -> anyhow::Result<Self> {
        let project_endpoint_written = match state_dir {
            Some(state_dir) => {
                let path = file::write_project_endpoint(state_dir, &endpoint)?;
                info!("project daemon endpoint written to {}", path.display());
                true
            }
            None => {
                info!("project daemon endpoint skipped: no home directory to keep it in");
                false
            }
        };
        let mut files = Self {
            state_dir: state_dir.map(Path::to_path_buf),
            endpoint,
            project_endpoint_written,
            user_endpoint_written: false,
        };
        match file::write_user_endpoint(&files.endpoint) {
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
        if self.project_endpoint_written
            && let Some(state_dir) = &self.state_dir
        {
            file::remove_project_endpoint_if_matches(state_dir, &self.endpoint);
        }
        if self.user_endpoint_written {
            file::remove_user_endpoint_if_matches(&self.endpoint);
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
    use koteli_shared::config_dir;
    use tempfile::TempDir;

    use super::*;

    fn endpoint(root: &Path, pid: u32, port: u16, instance_id: &str) -> DaemonEndpoint {
        DaemonEndpoint {
            host: "127.0.0.1".to_owned(),
            port,
            pid,
            version: instance_id.to_owned(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(CURRENT_PROTOCOL_VERSION),
            instance_id: Some(instance_id.to_owned()),
            started_at_unix_ms: Some(pid.into()),
            project_root: Some(root.to_string_lossy().into_owned()),
            http_port: None,
            auth_token: None,
            tls_fingerprint: None,
        }
    }

    fn guard(root: &Path, endpoint: DaemonEndpoint) -> EndpointFiles {
        EndpointFiles {
            state_dir: Some(root.to_path_buf()),
            endpoint,
            project_endpoint_written: true,
            user_endpoint_written: false,
        }
    }

    #[test]
    fn endpoint_guard_removes_its_own_endpoint() {
        let root = TempDir::new().unwrap();
        let owned = endpoint(root.path(), 10, 41_001, "owned");
        file::write_project_endpoint(root.path(), &owned).unwrap();

        drop(guard(root.path(), owned));

        assert!(!root.path().join(config_dir::ENDPOINT_FILE).exists());
    }

    #[test]
    fn endpoint_guard_preserves_a_replacement_endpoint() {
        let root = TempDir::new().unwrap();
        let owned = endpoint(root.path(), 10, 41_001, "owned");
        let replacement = endpoint(root.path(), 11, 41_002, "replacement");
        file::write_project_endpoint(root.path(), &owned).unwrap();
        let guard = guard(root.path(), owned);
        file::write_project_endpoint(root.path(), &replacement).unwrap();

        drop(guard);

        let contents =
            std::fs::read_to_string(root.path().join(config_dir::ENDPOINT_FILE)).unwrap();
        assert_eq!(
            serde_json::from_str::<DaemonEndpoint>(&contents).unwrap(),
            replacement
        );
    }
}
