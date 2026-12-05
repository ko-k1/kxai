//! Writing and removing the daemon endpoint record.
//!
//! WHY: the daemon is the only writer of `daemon.json`; clients only read it.
//! Keeping the writer here — rather than in `koteli-client`, where it used to
//! live — removes the server's dependency on the client. The two halves stay
//! compatible through `config_dir` for the path and `koteli-protocol` for the
//! record, which both sides already depend on.
//!
//! Writer and reader are deliberately asymmetric: this side accepts only a
//! complete current-schema endpoint, while the reader tolerates legacy records.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use koteli_protocol::{CURRENT_ENDPOINT_VERSION, DaemonEndpoint};
use koteli_shared::config_dir;
use tempfile::NamedTempFile;
use tracing::warn;

/// Atomically write or replace the endpoint record in `state_dir`, the
/// directory the daemon keeps for its project, and return its path.
pub(crate) fn write_project_endpoint(
    state_dir: &Path,
    endpoint: &DaemonEndpoint,
) -> Result<PathBuf> {
    let path = state_dir.join(config_dir::ENDPOINT_FILE);
    write_endpoint(&path, endpoint)?;
    Ok(path)
}

/// Atomically write the user-wide daemon endpoint.
///
/// Returns `None` when no home directory is available, which is a documented
/// degraded mode rather than a failure: clients can still find the project
/// endpoint.
pub(crate) fn write_user_endpoint(endpoint: &DaemonEndpoint) -> Result<Option<PathBuf>> {
    let Some(path) = config_dir::user_endpoint() else {
        return Ok(None);
    };
    write_endpoint(&path, endpoint)?;
    Ok(Some(path))
}

/// Remove the endpoint record in `state_dir` only when it still describes
/// this daemon.
pub(crate) fn remove_project_endpoint_if_matches(state_dir: &Path, endpoint: &DaemonEndpoint) {
    remove_endpoint_if_matches(&state_dir.join(config_dir::ENDPOINT_FILE), endpoint);
}

/// Remove the user endpoint only when it still describes this daemon.
pub(crate) fn remove_user_endpoint_if_matches(endpoint: &DaemonEndpoint) {
    if let Some(path) = config_dir::user_endpoint() {
        remove_endpoint_if_matches(&path, endpoint);
    }
}

fn write_endpoint(path: &Path, endpoint: &DaemonEndpoint) -> Result<()> {
    validate_persisted_endpoint(endpoint)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create parent directory for {}", path.display()))?;

    let mut bytes = serde_json::to_vec_pretty(endpoint)?;
    bytes.push(b'\n');
    atomic_replace(path, &bytes)
}

/// Reject records that would publish an address without a daemon identity.
///
/// WHY: `DaemonEndpoint` also models a bare address (a discovery fallback, a
/// connect target). Persisting one would advertise a daemon that cleanup can
/// never prove it owns, so a replacement's file could be deleted by a
/// predecessor's guard.
fn validate_persisted_endpoint(endpoint: &DaemonEndpoint) -> Result<()> {
    if let Err(reason) = endpoint.validate() {
        bail!("invalid daemon endpoint {endpoint}: {reason}");
    }
    let reason = if endpoint.endpoint_version != CURRENT_ENDPOINT_VERSION {
        Some("only the current endpoint schema can be written")
    } else if endpoint.pid == 0 {
        Some("pid cannot be zero in a persisted endpoint")
    } else if endpoint.version.trim().is_empty() {
        Some("daemon version cannot be empty in a persisted endpoint")
    } else if endpoint
        .instance_id
        .as_deref()
        .is_none_or(|instance_id| instance_id.trim().is_empty())
    {
        Some("instance_id is required in a persisted endpoint")
    } else if endpoint.started_at_unix_ms.is_none() {
        Some("started_at_unix_ms is required in a persisted endpoint")
    } else {
        None
    };

    match reason {
        Some(reason) => bail!("invalid daemon endpoint {endpoint}: {reason}"),
        None => Ok(()),
    }
}

/// Replace `path` with `bytes`, readable by the daemon's user only: its
/// directory is made 0700 on Unix, and the temporary-file writer creates the
/// file 0600, so it is never readable by others, not even for a moment. On
/// Windows the file inherits the user profile's access list, which admits
/// only that user and administrators.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to restrict {}", parent.display()))?;
    }
    atomic_replace(path, bytes)
}

/// Replace `path` in one step so a reader never observes a partial record.
pub(crate) fn atomic_replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    // INVARIANT: the temporary shares the destination's directory, so `persist`
    // is a same-filesystem rename and cannot degrade into a copy.
    let mut temporary = NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temporary file for {}", path.display()))?;
    temporary
        .write_all(bytes)
        .with_context(|| format!("failed to write {}", path.display()))?;
    temporary
        .as_file()
        .sync_all()
        .with_context(|| format!("failed to flush {}", path.display()))?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("failed to replace {}", path.display()))?;

    // WHY: on Unix the rename itself is durable only after the directory entry
    // is flushed; without this a crash can leave no endpoint file at all.
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("failed to flush parent directory for {}", path.display()))?;

    Ok(())
}

/// Delete `path` only when it still names `expected`'s instance.
///
/// WHY: a restarting daemon overwrites the file before the old process drops
/// its guard. Removing unconditionally would erase the live daemon's endpoint.
fn remove_endpoint_if_matches(path: &Path, expected: &DaemonEndpoint) {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            warn!(
                path = %path.display(),
                %error,
                "could not read daemon endpoint before cleanup"
            );
            return;
        }
    };
    let actual: DaemonEndpoint = match serde_json::from_str(&contents) {
        Ok(actual) => actual,
        Err(error) => {
            // Someone else's malformed file: leave it rather than guess.
            warn!(
                path = %path.display(),
                %error,
                "could not parse daemon endpoint before cleanup"
            );
            return;
        }
    };
    if actual.same_instance(expected)
        && let Err(error) = std::fs::remove_file(path)
    {
        warn!(
            path = %path.display(),
            %error,
            "failed to remove owned daemon endpoint"
        );
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::CURRENT_PROTOCOL_VERSION;
    use tempfile::TempDir;

    use super::*;

    fn endpoint(pid: u32, port: u16, instance_id: &str) -> DaemonEndpoint {
        DaemonEndpoint {
            host: "127.0.0.1".to_owned(),
            port,
            pid,
            version: "test".to_owned(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(CURRENT_PROTOCOL_VERSION),
            instance_id: Some(instance_id.to_owned()),
            started_at_unix_ms: Some(pid.into()),
            project_root: Some("project".to_owned()),
            http_port: None,
            auth_token: None,
            tls_fingerprint: None,
        }
    }

    fn read_back(project_root: &Path) -> DaemonEndpoint {
        let contents =
            std::fs::read_to_string(project_root.join(config_dir::ENDPOINT_FILE)).unwrap();
        serde_json::from_str(&contents).unwrap()
    }

    #[test]
    fn replacement_is_complete_and_leaves_no_temporary_file() {
        let root = TempDir::new().unwrap();
        let first = endpoint(1, 41_001, "first");
        let second = endpoint(2, 41_002, "second");

        write_project_endpoint(root.path(), &first).unwrap();
        write_project_endpoint(root.path(), &second).unwrap();

        assert_eq!(read_back(root.path()), second);
        let entries = std::fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(entries, [config_dir::ENDPOINT_FILE]);
    }

    #[test]
    fn an_address_only_endpoint_is_not_persisted_as_a_daemon_identity() {
        let root = TempDir::new().unwrap();

        let error = write_project_endpoint(root.path(), &DaemonEndpoint::loopback(41_001))
            .expect_err("a bare address carries no instance identity");

        assert!(
            error.to_string().contains("pid cannot be zero"),
            "unexpected error: {error}"
        );
        assert!(!root.path().join(config_dir::ENDPOINT_FILE).exists());
    }

    #[test]
    fn a_future_schema_is_not_written() {
        let root = TempDir::new().unwrap();
        let mut future = endpoint(1, 41_001, "future");
        future.endpoint_version = CURRENT_ENDPOINT_VERSION + 1;

        let error = write_project_endpoint(root.path(), &future)
            .expect_err("only the current schema may be written");

        assert!(
            error.to_string().contains("current endpoint schema"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn cleanup_removes_an_owned_endpoint() {
        let root = TempDir::new().unwrap();
        let owned = endpoint(10, 41_001, "owned");
        write_project_endpoint(root.path(), &owned).unwrap();

        remove_project_endpoint_if_matches(root.path(), &owned);

        assert!(!root.path().join(config_dir::ENDPOINT_FILE).exists());
    }

    #[test]
    fn cleanup_preserves_a_replacement_endpoint() {
        let root = TempDir::new().unwrap();
        let owned = endpoint(10, 41_001, "owned");
        let replacement = endpoint(11, 41_001, "replacement");
        write_project_endpoint(root.path(), &replacement).unwrap();

        remove_project_endpoint_if_matches(root.path(), &owned);

        assert_eq!(read_back(root.path()), replacement);
    }

    #[test]
    fn cleanup_tolerates_a_missing_endpoint() {
        let root = TempDir::new().unwrap();

        remove_project_endpoint_if_matches(root.path(), &endpoint(10, 41_001, "owned"));

        assert!(!root.path().join(config_dir::ENDPOINT_FILE).exists());
    }

    #[test]
    fn cleanup_leaves_an_unparseable_endpoint_alone() {
        let root = TempDir::new().unwrap();
        let path = root.path().join(config_dir::ENDPOINT_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not-json").unwrap();

        remove_project_endpoint_if_matches(root.path(), &endpoint(10, 41_001, "owned"));

        assert!(path.exists(), "another writer's file must survive cleanup");
    }
}
