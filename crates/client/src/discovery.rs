//! Finding a daemon to talk to.
//!
//! WHY: this module reads endpoint records; it does not write them. The daemon
//! owns publication (`kotelid::endpoint::file`), so a server never has to
//! depend on a client. Reading is deliberately the lenient half of that
//! contract: legacy records still resolve, and a malformed one is a diagnostic
//! rather than a failure, so it cannot hide a usable lower-precedence daemon.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use koteli_protocol::{CURRENT_ENDPOINT_VERSION, ClientToken, DaemonEndpoint};

use koteli_shared::config_dir;

use crate::error::ClientError;

pub const DEFAULT_DAEMON_PORT: u16 = 42137;

/// Where a daemon endpoint candidate came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoverySource {
    Project(PathBuf),
    User(PathBuf),
    Default,
}

impl fmt::Display for DiscoverySource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project(path) => write!(formatter, "project file {}", path.display()),
            Self::User(path) => write!(formatter, "user file {}", path.display()),
            Self::Default => formatter.write_str("default endpoint"),
        }
    }
}

/// One validated endpoint candidate in discovery precedence order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDaemon {
    pub endpoint: DaemonEndpoint,
    pub source: DiscoverySource,
}

/// An endpoint file that existed but could not be read or validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryIssue {
    pub source: DiscoverySource,
    pub reason: String,
}

/// Ordered connection candidates and non-fatal discovery diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub candidates: Vec<DiscoveredDaemon>,
    pub issues: Vec<DiscoveryIssue>,
}

/// Testable policy for project, user-wide, and fallback daemon discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonDiscovery {
    user_endpoint_path: Option<PathBuf>,
    default_endpoint: DaemonEndpoint,
}

impl DaemonDiscovery {
    /// Use the platform user endpoint and the conventional loopback fallback.
    pub fn system() -> Self {
        Self::new(user_daemon_path(), default_daemon_endpoint())
    }

    /// Build an explicit policy for embedded clients and deterministic tests.
    pub fn new(user_endpoint_path: Option<PathBuf>, default_endpoint: DaemonEndpoint) -> Self {
        Self {
            user_endpoint_path,
            default_endpoint,
        }
    }

    pub fn discover(&self, start_dir: &Path) -> DiscoveryReport {
        discover_daemons_report_with_policy(
            start_dir,
            self.user_endpoint_path.as_deref(),
            &self.default_endpoint,
        )
    }
}

impl Default for DaemonDiscovery {
    fn default() -> Self {
        Self::system()
    }
}

/// Walk up from `start_dir` looking for `koteli.toml`, stopping at the home
/// directory. Returns the directory containing the file, or `None`.
pub fn find_project_root(start_dir: &Path) -> Option<PathBuf> {
    // The walk stops at the home directory: `~/.koteli` is the user level, so
    // treating it as a project root would make every directory under the home
    // that has no `.koteli` of its own claim the whole home as its project.
    let home = config_dir::home_root();
    let mut current = Some(start_dir.to_path_buf());
    while let Some(dir) = current {
        if home.as_deref() == Some(dir.as_path()) {
            return None;
        }
        if config_dir::project(&dir)
            .join(config_dir::CONFIG_FILE)
            .exists()
        {
            return Some(dir);
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    None
}

/// Return daemon candidates in deterministic precedence order:
///
/// 1. valid project endpoint files from the nearest directory to the root;
/// 2. the platform user-wide endpoint;
/// 3. the loopback default endpoint.
///
/// Duplicate host/port pairs retain only their highest-precedence source.
pub fn discover_daemons(start_dir: &Path) -> Vec<DiscoveredDaemon> {
    discover_daemons_report(start_dir).candidates
}

/// Discover endpoints without hiding malformed project or user files.
pub fn discover_daemons_report(start_dir: &Path) -> DiscoveryReport {
    DaemonDiscovery::system().discover(start_dir)
}

fn discover_daemons_report_with_policy(
    start_dir: &Path,
    user_path: Option<&Path>,
    default_endpoint: &DaemonEndpoint,
) -> DiscoveryReport {
    let mut candidates = Vec::new();
    let mut issues = Vec::new();
    // The upward walk stops at the home directory for the same reason
    // project-root discovery does: `~/.koteli/daemon.json` is the user
    // endpoint, and reaching it here would rank it as a project's own.
    let home = config_dir::home_root();
    let mut current = Some(start_dir.to_path_buf());
    while let Some(dir) = current {
        if home.as_deref() == Some(dir.as_path()) {
            break;
        }
        let path = daemon_endpoint_path(&dir);
        collect_discovered_endpoint(
            &path,
            DiscoverySource::Project(path.clone()),
            &mut candidates,
            &mut issues,
        );
        current = dir.parent().map(Path::to_path_buf);
    }

    if let Some(path) = user_path {
        collect_discovered_endpoint(
            path,
            DiscoverySource::User(path.to_path_buf()),
            &mut candidates,
            &mut issues,
        );
    }

    candidates.push(DiscoveredDaemon {
        endpoint: default_endpoint.clone(),
        source: DiscoverySource::Default,
    });

    let mut seen = HashSet::new();
    candidates.retain(|candidate| {
        seen.insert((
            candidate.endpoint.host.to_ascii_lowercase(),
            candidate.endpoint.port,
        ))
    });
    DiscoveryReport { candidates, issues }
}

fn collect_discovered_endpoint(
    path: &Path,
    source: DiscoverySource,
    candidates: &mut Vec<DiscoveredDaemon>,
    issues: &mut Vec<DiscoveryIssue>,
) {
    match read_endpoint_file(path) {
        Ok(endpoint) => candidates.push(DiscoveredDaemon { endpoint, source }),
        Err(error) if endpoint_file_is_missing(&error) => {}
        Err(error) => issues.push(DiscoveryIssue {
            source,
            reason: error.to_string(),
        }),
    }
}

fn endpoint_file_is_missing(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::EndpointFile { source, .. }
            if source.kind() == std::io::ErrorKind::NotFound
    )
}

/// Walk up from `start_dir` and return the nearest valid project endpoint.
pub fn find_daemon(start_dir: &Path) -> Option<DaemonEndpoint> {
    // Stops at the home directory; the user endpoint has its own lookup.
    let home = config_dir::home_root();
    let mut current = Some(start_dir.to_path_buf());
    while let Some(dir) = current {
        if home.as_deref() == Some(dir.as_path()) {
            return None;
        }
        if let Some(endpoint) = read_info_file(&daemon_endpoint_path(&dir)) {
            return Some(endpoint);
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    None
}

/// Read the user-wide daemon endpoint used by clients outside a daemon project.
pub fn find_user_daemon() -> Option<DaemonEndpoint> {
    user_daemon_path().and_then(|path| read_info_file(&path))
}

/// Path to the user-wide daemon endpoint, when a home directory is available.
pub fn user_daemon_path() -> Option<PathBuf> {
    config_dir::user_endpoint()
}

/// Path to the endpoint file within a project root.
pub fn daemon_endpoint_path(project_root: &Path) -> PathBuf {
    config_dir::project_endpoint(project_root)
}

/// The client token of the daemon on TCP `port`, from the user's token file.
///
/// `None` when there is no home directory or no readable token: a daemon
/// that requires one then refuses the connection and says where to look.
pub fn read_auth_token(port: u16) -> Option<ClientToken> {
    let path = config_dir::auth_token(port)?;
    let token = std::fs::read_to_string(path).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| ClientToken::new(token))
}

/// Read and validate `daemon.json` from a specific path.
pub fn read_endpoint_file(path: &Path) -> Result<DaemonEndpoint, ClientError> {
    let contents = std::fs::read_to_string(path)
        .map_err(|source| endpoint_file_error("read", path, source))?;
    let endpoint: DaemonEndpoint =
        serde_json::from_str(&contents).map_err(|error| ClientError::InvalidEndpointFile {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    if let Err(error) = validate_endpoint(&endpoint) {
        return match error {
            ClientError::InvalidEndpoint { reason, .. } => Err(ClientError::InvalidEndpointFile {
                path: path.to_path_buf(),
                reason,
            }),
            error => Err(error),
        };
    }
    Ok(endpoint)
}

fn read_info_file(path: &Path) -> Option<DaemonEndpoint> {
    read_endpoint_file(path).ok()
}

pub(crate) fn validate_endpoint(endpoint: &DaemonEndpoint) -> Result<(), ClientError> {
    if endpoint.endpoint_version > CURRENT_ENDPOINT_VERSION {
        return Err(ClientError::UnsupportedEndpointVersion {
            version: endpoint.endpoint_version,
            maximum: CURRENT_ENDPOINT_VERSION,
        });
    }
    endpoint
        .validate()
        .map_err(|reason| ClientError::InvalidEndpoint {
            endpoint: endpoint.to_string(),
            reason: reason.to_owned(),
        })
}

fn endpoint_file_error(
    operation: &'static str,
    path: &Path,
    source: std::io::Error,
) -> ClientError {
    ClientError::EndpointFile {
        operation,
        path: path.to_path_buf(),
        source,
    }
}

/// Return the loopback default endpoint used as the final discovery fallback.
pub fn default_daemon_endpoint() -> DaemonEndpoint {
    DaemonEndpoint::loopback(DEFAULT_DAEMON_PORT)
}

#[deprecated(note = "use default_daemon_endpoint")]
pub fn default_daemon_info() -> DaemonEndpoint {
    default_daemon_endpoint()
}

#[deprecated(note = "use daemon_endpoint_path")]
pub fn daemon_port_path(project_root: &Path) -> PathBuf {
    daemon_endpoint_path(project_root)
}

#[deprecated(note = "use read_endpoint_file")]
pub fn read_port_file(path: &Path) -> Result<DaemonEndpoint, ClientError> {
    read_endpoint_file(path)
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{CURRENT_ENDPOINT_VERSION, LEGACY_ENDPOINT_VERSION};

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "koteli-discovery-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    /// Put `endpoint` on disk without the daemon's atomic writer.
    ///
    /// WHY: these tests exercise reading and precedence. Publication is the
    /// daemon's job, so staging here stays a plain write.
    fn stage_endpoint(path: &Path, endpoint: &DaemonEndpoint) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec_pretty(endpoint).unwrap()).unwrap();
    }

    fn endpoint(pid: u32, host: &str, port: u16, instance_id: Option<&str>) -> DaemonEndpoint {
        DaemonEndpoint {
            host: host.into(),
            port,
            pid,
            version: "test".into(),
            endpoint_version: CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(koteli_protocol::CURRENT_PROTOCOL_VERSION),
            instance_id: instance_id.map(str::to_owned),
            started_at_unix_ms: Some(pid.into()),
            project_root: Some("project".into()),
            http_port: None,
            auth_token: None,
        }
    }

    #[test]
    fn old_endpoint_file_loads_with_loopback_host() {
        let root = test_dir("legacy");
        let path = daemon_endpoint_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"pid":7,"port":41001,"version":"legacy"}"#).unwrap();

        let loaded = read_endpoint_file(&path).unwrap();

        assert_eq!(loaded.host, "127.0.0.1");
        assert_eq!(loaded.port, 41001);
        assert_eq!(loaded.endpoint_version, LEGACY_ENDPOINT_VERSION);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn discovery_order_is_nearest_projects_then_user_then_default() {
        let root = test_dir("order");
        let project = root.join("project");
        let nested = project.join("nested");
        let user_path = root.join("user").join("daemon.json");
        std::fs::create_dir_all(&nested).unwrap();

        let parent = endpoint(1, "192.0.2.1", 41001, Some("parent"));
        let nearest = endpoint(2, "192.0.2.2", 41002, Some("nearest"));
        let user = endpoint(3, "192.0.2.3", 41003, Some("user"));
        stage_endpoint(&daemon_endpoint_path(&root), &parent);
        stage_endpoint(&daemon_endpoint_path(&project), &nearest);
        stage_endpoint(&user_path, &user);

        let candidates = DaemonDiscovery::new(
            Some(user_path),
            DaemonEndpoint::loopback(DEFAULT_DAEMON_PORT),
        )
        .discover(&nested)
        .candidates;

        assert_eq!(candidates[0].endpoint, nearest);
        assert!(matches!(candidates[0].source, DiscoverySource::Project(_)));
        assert_eq!(candidates[1].endpoint, parent);
        assert!(matches!(candidates[1].source, DiscoverySource::Project(_)));
        assert_eq!(candidates[2].endpoint, user);
        assert!(matches!(candidates[2].source, DiscoverySource::User(_)));
        assert_eq!(
            candidates[3].endpoint,
            DaemonEndpoint::loopback(DEFAULT_DAEMON_PORT)
        );
        assert_eq!(candidates[3].source, DiscoverySource::Default);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_host_port_candidates_keep_the_highest_precedence_source() {
        let root = test_dir("duplicate");
        let user_path = root.join("user").join("daemon.json");
        let project = endpoint(1, "DAEMON.EXAMPLE", 41001, Some("project"));
        let user = endpoint(2, "daemon.example", 41001, Some("user"));
        stage_endpoint(&daemon_endpoint_path(&root), &project);
        stage_endpoint(&user_path, &user);

        let report = DaemonDiscovery::new(
            Some(user_path),
            DaemonEndpoint::new("daemon.example", 41001),
        )
        .discover(&root);

        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].endpoint, project);
        assert!(matches!(
            report.candidates[0].source,
            DiscoverySource::Project(_)
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_nearest_project_endpoint_does_not_hide_valid_parent() {
        let root = test_dir("malformed");
        let nested = root.join("nested");
        std::fs::create_dir_all(nested.join(".koteli")).unwrap();
        std::fs::write(daemon_endpoint_path(&nested), "{not-json").unwrap();
        let parent = endpoint(4, "192.0.2.4", 41004, Some("parent"));
        stage_endpoint(&daemon_endpoint_path(&root), &parent);

        let report = DaemonDiscovery::new(None, DaemonEndpoint::loopback(DEFAULT_DAEMON_PORT))
            .discover(&nested);

        assert_eq!(report.candidates[0].endpoint, parent);
        assert_eq!(report.issues.len(), 1);
        assert!(matches!(
            &report.issues[0].source,
            DiscoverySource::Project(path) if path == &daemon_endpoint_path(&nested)
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn find_daemon_returns_a_staged_endpoint_and_nothing_without_one() {
        let root = test_dir("find");
        let staged = endpoint(10, "127.0.0.1", 41001, Some("staged"));
        stage_endpoint(&daemon_endpoint_path(&root), &staged);

        assert_eq!(find_daemon(&root).unwrap(), staged);

        std::fs::remove_file(daemon_endpoint_path(&root)).unwrap();
        assert!(find_daemon(&root).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_endpoint_file_is_rejected() {
        let root = test_dir("invalid");
        let path = daemon_endpoint_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"pid":7,"host":"","port":0,"version":"bad"}"#).unwrap();

        assert!(matches!(
            read_endpoint_file(&path),
            Err(ClientError::InvalidEndpointFile { .. })
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn future_endpoint_schema_is_rejected_clearly() {
        let root = test_dir("future-schema");
        let path = daemon_endpoint_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut future = endpoint(7, "127.0.0.1", 41001, Some("future"));
        future.endpoint_version = CURRENT_ENDPOINT_VERSION + 1;
        std::fs::write(&path, serde_json::to_vec(&future).unwrap()).unwrap();

        assert!(matches!(
            read_endpoint_file(&path),
            Err(ClientError::UnsupportedEndpointVersion {
                version,
                maximum: CURRENT_ENDPOINT_VERSION
            }) if version == CURRENT_ENDPOINT_VERSION + 1
        ));
        let _ = std::fs::remove_dir_all(root);
    }
}
