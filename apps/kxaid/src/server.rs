//! Daemon process lifecycle and owned transport supervision.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use kxai_application::daemon::{DaemonApplication, bootstrap_daemon_runtime, load_daemon_config};
use kxai_client::discovery;
use kxai_protocol::{CURRENT_ENDPOINT_VERSION, CURRENT_PROTOCOL_VERSION, DaemonEndpoint};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, info, warn};

use crate::config::Cli;
use crate::handler::handle_connection;

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let project_root = std::env::current_dir().context("failed to determine current directory")?;
    let config = load_daemon_config(cli.into_overrides(), project_root)?;

    info!("kxaid v{} starting", env!("CARGO_PKG_VERSION"));
    let tcp_listener = TcpListener::bind(("127.0.0.1", config.port)).await?;
    let http_listener = TcpListener::bind(("127.0.0.1", config.http_port)).await?;
    let tcp_address = tcp_listener.local_addr()?;
    let http_address = http_listener.local_addr()?;
    info!("daemon TCP listening on {tcp_address}");
    info!("HTTP dashboard listening on http://{}", http_address);

    let runtime = bootstrap_daemon_runtime(&config).await?;
    let application = runtime.application();
    let started_at_unix_ms = current_unix_time_ms();
    let daemon_endpoint = DaemonEndpoint {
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
        project_root: Some(config.project_root.to_string_lossy().into_owned()),
    };
    let endpoint_files = match EndpointFiles::publish(&config.project_root, daemon_endpoint) {
        Ok(files) => files,
        Err(error) => {
            if let Err(shutdown_error) = runtime.shutdown().await {
                error!(%shutdown_error, "runtime cleanup failed after endpoint setup error");
            }
            return Err(error);
        }
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut tcp_server = tokio::spawn(serve_tcp(
        tcp_listener,
        application.clone(),
        shutdown_rx.clone(),
    ));
    let mut http_server = tokio::spawn(crate::http::serve_http(
        http_listener,
        application,
        shutdown_rx,
    ));

    enum FirstExit {
        Signal(std::io::Result<()>),
        Tcp(Result<std::io::Result<()>, tokio::task::JoinError>),
        Http(Result<std::io::Result<()>, tokio::task::JoinError>),
    }

    let first_exit = tokio::select! {
        signal = tokio::signal::ctrl_c() => FirstExit::Signal(signal),
        result = &mut tcp_server => FirstExit::Tcp(result),
        result = &mut http_server => FirstExit::Http(result),
    };
    let mut tcp_done = false;
    let mut http_done = false;
    let mut failure = None;
    match first_exit {
        FirstExit::Signal(Ok(())) => {
            info!("received ctrl-c, shutting down daemon");
        }
        FirstExit::Signal(Err(error)) => {
            failure = Some(anyhow::Error::new(error).context("failed to listen for ctrl-c"));
        }
        FirstExit::Tcp(result) => {
            tcp_done = true;
            failure = Some(completed_server_failure("TCP", result));
        }
        FirstExit::Http(result) => {
            http_done = true;
            failure = Some(completed_server_failure("HTTP", result));
        }
    }

    let _ = shutdown_tx.send(true);
    if !tcp_done && let Some(error) = join_server("TCP", &mut tcp_server).await {
        record_failure(&mut failure, error);
    }
    if !http_done && let Some(error) = join_server("HTTP", &mut http_server).await {
        record_failure(&mut failure, error);
    }
    drop(endpoint_files);
    if let Err(error) = runtime.shutdown().await {
        record_failure(
            &mut failure,
            anyhow::Error::new(error).context("runtime shutdown failed"),
        );
    }

    info!("daemon stopped");
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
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

pub(crate) async fn serve_tcp(
    listener: TcpListener,
    application: Arc<DaemonApplication>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let mut connections = JoinSet::new();
    let result = loop {
        if *shutdown.borrow() {
            break Ok(());
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break Ok(());
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        info!("new connection from {peer}");
                        connections.spawn(handle_connection(
                            stream,
                            application.clone(),
                            shutdown.clone(),
                        ));
                    }
                    Err(error) => break Err(error),
                }
            }
            joined = connections.join_next(), if !connections.is_empty() => {
                if let Some(Err(error)) = joined
                    && !error.is_cancelled()
                {
                    error!(%error, "client connection task failed");
                }
            }
        }
    };

    let deadline = Instant::now() + Duration::from_secs(2);
    while !connections.is_empty() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match tokio::time::timeout(remaining, connections.join_next()).await {
            Ok(Some(Err(error))) if !error.is_cancelled() => {
                error!(%error, "client connection task failed during shutdown");
            }
            Ok(Some(_) | None) => {}
            Err(_) => break,
        }
    }
    connections.abort_all();
    while let Some(joined) = connections.join_next().await {
        if let Err(error) = joined
            && !error.is_cancelled()
        {
            error!(%error, "client connection task failed during shutdown");
        }
    }
    result
}

fn record_failure(primary: &mut Option<anyhow::Error>, secondary: anyhow::Error) {
    if primary.is_none() {
        *primary = Some(secondary);
    } else {
        error!(%secondary, "additional daemon shutdown failure");
    }
}

fn completed_server_failure(
    name: &str,
    result: Result<std::io::Result<()>, tokio::task::JoinError>,
) -> anyhow::Error {
    match result {
        Ok(Ok(())) => anyhow::anyhow!("{name} server stopped unexpectedly"),
        Ok(Err(error)) => anyhow::Error::new(error).context(format!("{name} server failed")),
        Err(error) => anyhow::Error::new(error).context(format!("{name} server task failed")),
    }
}

async fn join_server(
    name: &str,
    task: &mut JoinHandle<std::io::Result<()>>,
) -> Option<anyhow::Error> {
    match tokio::time::timeout(Duration::from_secs(3), &mut *task).await {
        Ok(Ok(Ok(()))) => None,
        Ok(Ok(Err(error))) => {
            Some(anyhow::Error::new(error).context(format!("{name} server shutdown failed")))
        }
        Ok(Err(error)) => Some(
            anyhow::Error::new(error).context(format!("{name} server task failed during shutdown")),
        ),
        Err(_) => {
            task.abort();
            let _ = task.await;
            Some(anyhow::anyhow!(
                "{name} server did not stop within the shutdown deadline"
            ))
        }
    }
}

struct EndpointFiles {
    project_root: PathBuf,
    endpoint: DaemonEndpoint,
    user_endpoint_written: bool,
}

impl EndpointFiles {
    fn publish(project_root: &Path, endpoint: DaemonEndpoint) -> anyhow::Result<Self> {
        discovery::write_endpoint_file(project_root, &endpoint)?;
        info!(
            "project daemon endpoint written to {}",
            discovery::daemon_endpoint_path(project_root).display()
        );
        let mut files = Self {
            project_root: project_root.to_path_buf(),
            endpoint,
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
        discovery::remove_endpoint_file_if_matches(&self.project_root, &self.endpoint);
        if self.user_endpoint_written {
            discovery::remove_user_endpoint_file(&self.endpoint);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kxai_protocol::frame;
    use kxai_protocol::{
        RequestEnvelope, ResponseEnvelope, RpcMethod, SubscribeFilter, SubscribeParams,
    };
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    use super::*;
    use crate::test_support;

    #[tokio::test]
    async fn tcp_shutdown_joins_connections_and_subscriptions() {
        let (runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(serve_tcp(listener, application.clone(), shutdown_rx));
        let mut client = TcpStream::connect(address).await.unwrap();
        let request = RequestEnvelope::new(
            1,
            RpcMethod::Subscribe.to_string(),
            serde_json::to_value(SubscribeParams::new(SubscribeFilter::all())).unwrap(),
        );
        frame::send_frame(&mut client, &request).await.unwrap();
        let response: ResponseEnvelope =
            serde_json::from_value(frame::recv_frame(&mut client).await.unwrap().unwrap()).unwrap();
        assert!(response.error.is_none());
        wait_for_subscribers(&application, 1).await;

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(application.events().active_subscriber_count(), 0);

        drop(client);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn http_shutdown_closes_live_sse_streams() {
        let (runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(crate::http::serve_http(
            listener,
            application.clone(),
            shutdown_rx,
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(
                b"GET /api/events HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n",
            )
            .await
            .unwrap();
        wait_for_subscribers(&application, 1).await;

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(application.events().active_subscriber_count(), 0);

        drop(client);
        runtime.shutdown().await.unwrap();
    }

    #[test]
    fn endpoint_guard_preserves_a_replacement_endpoint() {
        let root = std::env::temp_dir().join(format!(
            "kxaid-endpoint-guard-{}",
            kxai_shared::id::TaskId::new()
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

    async fn wait_for_subscribers(application: &DaemonApplication, expected: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if application.events().active_subscriber_count() == expected {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}
