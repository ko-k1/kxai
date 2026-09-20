use std::path::PathBuf;
use std::sync::Arc;

use koteli_application::daemon::{
    DaemonApplication, DaemonConfigOverrides, DaemonFileConfig, DaemonRuntime,
    bootstrap_daemon_runtime, resolve_daemon_config,
};

pub async fn daemon() -> (DaemonRuntime, Arc<DaemonApplication>) {
    let config = resolve_daemon_config(
        DaemonConfigOverrides::default(),
        DaemonFileConfig::default(),
        PathBuf::from("test-project"),
    )
    .unwrap();
    let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
    let application = runtime.application();
    (runtime, application)
}
