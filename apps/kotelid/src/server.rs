//! Daemon process lifecycle and owned transport supervision.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use koteli_application::daemon::{
    DaemonApplication, OTLP_ENDPOINT_ENV, bootstrap_daemon_runtime, load_daemon_config,
};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, info};

use crate::auth::{AuthToken, AuthTokenFile, Authenticator};
use crate::client_tokens::ClientTokens;
use crate::config::Cli;
use crate::endpoint::{EndpointFiles, build_daemon_endpoint};
use crate::handler::handle_connection;
use crate::waiting::{Connections, DEFAULT_WAITING_CONNECTIONS, WaitingConnections};

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let project_root = std::env::current_dir().context("failed to determine current directory")?;
    let mut config = load_daemon_config(cli.into_overrides(), project_root)?
        .with_otlp_endpoint_env(std::env::var(OTLP_ENDPOINT_ENV).ok())?;
    // WHY here, not in the resolver: only the real daemon saves agent
    // snapshots under the user's home; daemons in tests keep them in memory.
    config.execution_home = koteli_shared::config_dir::home();

    info!("kotelid v{} starting", env!("CARGO_PKG_VERSION"));
    let tcp_listener = TcpListener::bind(("127.0.0.1", config.port)).await?;
    let http_listener = TcpListener::bind(("127.0.0.1", config.http_port)).await?;
    let tcp_address = tcp_listener.local_addr()?;
    let http_address = http_listener.local_addr()?;
    info!("daemon TCP listening on {tcp_address}");
    info!("HTTP dashboard listening on http://{}", http_address);

    let runtime = bootstrap_daemon_runtime(&config).await?;
    let application = runtime.application();
    // WHY before the endpoint files: a client that can discover the daemon
    // must also find its token.
    let token_file = match publish_token(tcp_address.port()) {
        Ok(file) => file,
        Err(error) => {
            if let Err(shutdown_error) = runtime.shutdown().await {
                error!(%shutdown_error, "runtime cleanup failed after token setup error");
            }
            return Err(error);
        }
    };
    let token = token_file.token().clone();
    let daemon_endpoint =
        build_daemon_endpoint(tcp_address, http_address.port(), &config.project_root);
    let endpoint_files =
        match EndpointFiles::publish(config.project_state_dir().as_deref(), daemon_endpoint) {
            Ok(files) => files,
            Err(error) => {
                if let Err(shutdown_error) = runtime.shutdown().await {
                    error!(%shutdown_error, "runtime cleanup failed after endpoint setup error");
                }
                return Err(error);
            }
        };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    // One set per listener: each listener fills its own, `GET /metrics`
    // reports both.
    let connections = Connections::new(DEFAULT_WAITING_CONNECTIONS);
    // WHY no failure here: a missing or unreadable `clients.json` only
    // refuses client tokens; the per-start token keeps working.
    let authenticator = Authenticator::new(
        token.clone(),
        Arc::new(ClientTokens::new(koteli_shared::config_dir::client_tokens())),
    );
    let mut tcp_server = tokio::spawn(serve_tcp(
        tcp_listener,
        application.clone(),
        authenticator,
        shutdown_rx.clone(),
        connections.tcp.clone(),
    ));
    let mut http_server = tokio::spawn(crate::http::serve_http_with(
        http_listener,
        application,
        token,
        shutdown_rx,
        connections,
    ));

    enum FirstExit {
        Signal(std::io::Result<()>),
        Tcp(Result<std::io::Result<()>, tokio::task::JoinError>),
        Http(Result<std::io::Result<()>, tokio::task::JoinError>),
    }

    let first_exit = tokio::select! {
        signal = stop_requested() => FirstExit::Signal(signal),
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
    drop(token_file);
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

/// Wait for a request to stop: Ctrl+C, and on Unix also `SIGTERM`.
///
/// WHY SIGTERM: a background daemon (`--daemonize`) has no terminal to press
/// Ctrl+C in; `kill` is how it is stopped, and it must still remove its
/// endpoint and token files on the way out.
async fn stop_requested() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            signal = tokio::signal::ctrl_c() => signal,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

/// Generate this start's client token and write it where clients look.
fn publish_token(port: u16) -> anyhow::Result<AuthTokenFile> {
    let path = koteli_shared::config_dir::auth_token(port)
        .context("no home directory to hold the daemon's client token")?;
    let file = AuthTokenFile::publish(path.clone(), AuthToken::generate()?)?;
    info!("daemon client token written to {}", path.display());
    Ok(file)
}

pub(crate) async fn serve_tcp(
    listener: TcpListener,
    application: Arc<DaemonApplication>,
    authenticator: Authenticator,
    mut shutdown: watch::Receiver<bool>,
    waiting: Arc<WaitingConnections>,
) -> std::io::Result<()> {
    let mut connections = JoinSet::new();
    let result = loop {
        // WHY: `requested()` is a cancel-safe level (covers prior request +
        // dropped sender), so one branch replaces the borrow/changed pair.
        tokio::select! {
            () = crate::shutdown::requested(&mut shutdown) => {
                break Ok(());
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        info!("new connection from {peer}");
                        connections.spawn(handle_connection(
                            stream,
                            application.clone(),
                            authenticator.clone(),
                            shutdown.clone(),
                            waiting.admit(),
                        ));
                    }
                    Err(error) => {
                        // WHY never fatal: one failed accept used to end the
                        // whole daemon, every session with it. Exhausted file
                        // descriptors (likely while agents run tool processes)
                        // clear as processes exit; a peer that resets before
                        // the accept is that peer's problem alone.
                        let Some(delay) = accept_retry_delay(&error) else {
                            continue;
                        };
                        error!(%error, "TCP accept failed; retrying");
                        tokio::select! {
                            () = crate::shutdown::requested(&mut shutdown) => break Ok(()),
                            () = tokio::time::sleep(delay) => {}
                        }
                    }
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

/// Backoff before accepting again after `error`; `None` retries at once.
///
/// WHY: errors about one connection (reset or aborted before the accept)
/// say nothing about the listener. Others, like EMFILE/ENFILE, persist for a
/// moment, so an immediate retry would spin; the pause lets them clear.
pub(crate) fn accept_retry_delay(error: &std::io::Error) -> Option<Duration> {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::ConnectionAborted
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionRefused
        | ErrorKind::Interrupted
        | ErrorKind::WouldBlock => None,
        _ => Some(Duration::from_secs(1)),
    }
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use koteli_protocol::frame;
    use koteli_protocol::{
        RequestEnvelope, ResponseEnvelope, RpcMethod, SubscribeFilter, SubscribeParams,
    };
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    use super::*;
    use crate::test_support;
    use crate::waiting::ListenerKind;

    #[test]
    fn accept_errors_retry_instead_of_stopping_the_daemon() {
        use std::io::{Error, ErrorKind};
        for (error, expected) in [
            (Error::from(ErrorKind::ConnectionAborted), None),
            (Error::from(ErrorKind::ConnectionReset), None),
            (Error::from(ErrorKind::ConnectionRefused), None),
            (Error::from(ErrorKind::Interrupted), None),
            (Error::from(ErrorKind::WouldBlock), None),
            // EMFILE on Unix, WSAEMFILE on Windows: descriptors run out.
            #[cfg(unix)]
            (Error::from_raw_os_error(24), Some(Duration::from_secs(1))),
            #[cfg(windows)]
            (
                Error::from_raw_os_error(10024),
                Some(Duration::from_secs(1)),
            ),
            (Error::other("listener broke"), Some(Duration::from_secs(1))),
        ] {
            assert_eq!(accept_retry_delay(&error), expected, "{error}");
        }
    }

    #[tokio::test]
    async fn tcp_shutdown_joins_connections_and_subscriptions() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(serve_tcp(
            listener,
            application.clone(),
            test_support::authenticator(),
            shutdown_rx,
            WaitingConnections::new(ListenerKind::Tcp, DEFAULT_WAITING_CONNECTIONS),
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut client).await;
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
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(crate::http::serve_http(
            listener,
            application.clone(),
            test_support::token(),
            shutdown_rx,
        ));
        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(
                b"GET /api/events HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\
                  Authorization: Bearer test-token\r\n\r\n",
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
