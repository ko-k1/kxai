use std::sync::Arc;

use koteli_application::daemon::{
    DaemonApplication, DaemonConfigOverrides, DaemonFileConfig, DaemonRuntime,
    bootstrap_daemon_runtime, resolve_daemon_config,
};
use tempfile::TempDir;

/// Boots a daemon runtime rooted in a throwaway project directory.
///
/// WHY: the resolved repository path is `<project root>/.`, and creating that
/// directory only succeeds when the root already exists. A real project root
/// keeps the bootstrap off the test process' working directory and off
/// platform-specific handling of a trailing `.`. The returned guard must stay
/// alive for as long as the runtime is used.
pub async fn daemon() -> (TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    let project_root = tempfile::tempdir().unwrap();
    let config = resolve_daemon_config(
        DaemonConfigOverrides::default(),
        DaemonFileConfig::default(),
        project_root.path().to_path_buf(),
    )
    .unwrap();
    let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
    let application = runtime.application();
    (project_root, runtime, application)
}
