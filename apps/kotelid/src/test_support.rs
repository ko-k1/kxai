use std::sync::Arc;

use koteli_application::daemon::{
    DaemonApplication, DaemonConfigOverrides, DaemonFileConfig, DaemonRuntime,
    bootstrap_daemon_runtime, resolve_daemon_config,
};
use koteli_protocol::{AuthenticateParams, RequestEnvelope, ResponseEnvelope, RpcMethod, frame};
use tempfile::TempDir;
use tokio::net::TcpStream;

use crate::auth::AuthToken;

/// The client token test daemons are served with.
pub const TEST_TOKEN: &str = "test-token";

pub fn token() -> AuthToken {
    AuthToken::fixed(TEST_TOKEN)
}

/// The per-start [`TEST_TOKEN`] with no client tokens.
pub fn authenticator() -> crate::auth::Authenticator {
    authenticator_with(crate::client_tokens::ClientTokens::new(None))
}

/// The per-start [`TEST_TOKEN`] beside `clients`.
pub fn authenticator_with(
    clients: crate::client_tokens::ClientTokens,
) -> crate::auth::Authenticator {
    crate::auth::Authenticator::new(token(), std::sync::Arc::new(clients))
}

/// Authenticate a raw test connection with [`TEST_TOKEN`].
pub async fn authenticate(stream: &mut TcpStream) {
    let request = RequestEnvelope::new(
        0,
        RpcMethod::Authenticate.to_string(),
        serde_json::to_value(AuthenticateParams {
            token: TEST_TOKEN.into(),
        })
        .unwrap(),
    );
    frame::send_frame(stream, &request).await.unwrap();
    let response: ResponseEnvelope =
        serde_json::from_value(frame::recv_frame(stream).await.unwrap().unwrap()).unwrap();
    assert!(response.error.is_none(), "{:?}", response.error);
}

/// Boots a daemon runtime rooted in a throwaway project directory.
///
/// WHY: the resolved repository path is `<project root>/.`, and creating that
/// directory only succeeds when the root already exists. A real project root
/// keeps the bootstrap off the test process' working directory and off
/// platform-specific handling of a trailing `.`. The returned guard must stay
/// alive for as long as the runtime is used.
pub async fn daemon() -> (TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    daemon_with(DaemonConfigOverrides::default()).await
}

/// [`daemon`], configured with `overrides`; on the offline `mock` unless
/// they name a provider, as a daemon has no model of its own (I-088 S1).
pub async fn daemon_with(
    overrides: DaemonConfigOverrides,
) -> (TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    daemon_running(overrides, false).await
}

/// [`daemon`] with `[subagents] run_coding_task = true`, the only daemon
/// that builds a task runtime (I-098 S5).
pub async fn coding_daemon() -> (TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    daemon_running(DaemonConfigOverrides::default(), true).await
}

async fn daemon_running(
    mut overrides: DaemonConfigOverrides,
    coding: bool,
) -> (TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    if overrides.llm_provider.is_none() {
        overrides.llm_provider = Some("mock".into());
    }
    let project_root = tempfile::tempdir().unwrap();
    let mut config = resolve_daemon_config(
        overrides,
        DaemonFileConfig::default(),
        project_root.path().to_path_buf(),
    )
    .unwrap();
    config.subagents.run_coding_task = coding;
    let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
    let application = runtime.application();
    (project_root, runtime, application)
}

/// [`daemon`], keeping its state, the durable event journal included, under
/// the returned throwaway home (the second guard).
pub async fn daemon_with_home() -> (TempDir, TempDir, DaemonRuntime, Arc<DaemonApplication>) {
    let project_root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut config = resolve_daemon_config(
        DaemonConfigOverrides {
            llm_provider: Some("mock".into()),
            ..DaemonConfigOverrides::default()
        },
        DaemonFileConfig::default(),
        project_root.path().to_path_buf(),
    )
    .unwrap();
    config.execution_home = Some(home.path().to_path_buf());
    let runtime = bootstrap_daemon_runtime(&config).await.unwrap();
    let application = runtime.application();
    (project_root, home, runtime, application)
}
