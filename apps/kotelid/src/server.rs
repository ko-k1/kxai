//! Daemon process lifecycle and owned transport supervision.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use koteli_application::daemon::{
    DaemonApplication, OTLP_ENDPOINT_ENV, bootstrap_daemon_runtime, load_daemon_config,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, error, info, warn};

use crate::auth::{AuthToken, AuthTokenFile, Authenticator};
use crate::client_tokens::ClientTokens;
use crate::config::Cli;
use crate::endpoint::{EndpointFiles, build_daemon_endpoint};
use crate::handler::{handle_connection, handle_remote_connection};
use crate::waiting::{Connections, DEFAULT_WAITING_CONNECTIONS, WaitingConnections};

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let project_root = std::env::current_dir().context("failed to determine current directory")?;
    let mut config = load_daemon_config(cli.overrides, project_root)?
        .with_otlp_endpoint_env(std::env::var(OTLP_ENDPOINT_ENV).ok())?;
    // WHY here, not in the resolver: only the real daemon saves agent
    // snapshots under the user's home; daemons in tests keep them in memory.
    config.execution_home = koteli_shared::config_dir::home();

    info!("kotelid v{} starting", env!("CARGO_PKG_VERSION"));
    let tcp_listener = bind_loopback(config.port, config.port_chosen, "--port").await?;
    let http_listener =
        bind_loopback(config.http_port, config.http_port_chosen, "--http-port").await?;
    let tcp_address = tcp_listener.local_addr()?;
    let http_address = http_listener.local_addr()?;
    info!("daemon TCP listening on {tcp_address}");
    info!("HTTP dashboard listening on http://{}", http_address);
    // WHY before the runtime: a listener the user configured and that cannot
    // start must stop the daemon, not leave it quietly local.
    let remote = match config.remote {
        Some(settings) => Some(bind_remote(settings).await?),
        None => None,
    };

    let runtime = bootstrap_daemon_runtime(&config).await?;
    let application = runtime.application();
    // WHY the token before the endpoint files: a client that can discover
    // the daemon must also find its token.
    let published = publish_token(tcp_address.port()).and_then(|token_file| {
        let endpoint =
            build_daemon_endpoint(tcp_address, http_address.port(), &config.project_root);
        EndpointFiles::publish(config.project_state_dir().as_deref(), endpoint)
            .map(|endpoint_files| (token_file, endpoint_files))
    });
    let (token_file, endpoint_files) = match published {
        Ok(published) => published,
        Err(error) => {
            if let Err(shutdown_error) = runtime.shutdown().await {
                error!(%shutdown_error, "runtime cleanup failed after a setup error");
            }
            return Err(error);
        }
    };
    let token = token_file.token().clone();

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    // One set per listener: each listener fills its own, `GET /metrics`
    // reports both.
    let connections = Connections::new(DEFAULT_WAITING_CONNECTIONS);
    // WHY no failure here: a missing or unreadable `clients.json` only
    // refuses client tokens; the per-start token keeps working.
    let clients = Arc::new(ClientTokens::new(koteli_shared::config_dir::client_tokens()));
    let mut authenticator = Authenticator::new(token.clone(), clients.clone());
    let mut servers = Vec::new();
    if let Some(remote) = remote {
        authenticator = authenticator.with_remote_listener(koteli_protocol::RemoteListenerInfo {
            listen: remote.address.to_string(),
            tls_fingerprint: remote.identity.fingerprint.clone(),
        });
        let remote_server = tokio::spawn(serve_tcp(
            remote.listener,
            application.clone(),
            Authenticator::remote(clients, remote.max_clients),
            Some(tokio_rustls::TlsAcceptor::from(remote.identity.config)),
            shutdown_rx.clone(),
            connections.remote.clone(),
        ));
        servers.push(("remote TLS", remote_server));
    }
    let tcp_server = tokio::spawn(serve_tcp(
        tcp_listener,
        application.clone(),
        authenticator,
        None,
        shutdown_rx.clone(),
        connections.tcp.clone(),
    ));
    servers.push(("TCP", tcp_server));
    let http_server = tokio::spawn(crate::http::serve_http_with(
        http_listener,
        application,
        token,
        shutdown_rx,
        connections,
    ));
    servers.push(("HTTP", http_server));

    // WHY the first to end stops the rest: a listener that stops serving
    // leaves the daemon half reachable, so it stops and says why.
    let mut failure = tokio::select! {
        signal = stop_requested() => match signal {
            Ok(()) => {
                info!("received a stop request, shutting down daemon");
                None
            }
            Err(error) => Some(anyhow::Error::new(error).context("failed to listen for ctrl-c")),
        },
        (result, index, _) = futures::future::select_all(
            servers.iter_mut().map(|(_, server)| server),
        ) => {
            let (name, _) = servers.remove(index);
            Some(completed_server_failure(name, result))
        }
    };

    // WHY before the connections close: each running turn keeps its work
    // and stores itself, and the clients following it see it end (I-092,
    // D34).
    let stopped = runtime.application().stop_running_turns().await;
    if stopped > 0 {
        info!(
            turns = stopped,
            "stopped the running turns, keeping their work"
        );
    }
    // WHY `send_replace`: it cannot fail; a server that already ended has
    // dropped its receiver, which is no reason to stop the others less.
    shutdown_tx.send_replace(true);
    for (name, mut server) in servers {
        if let Some(error) = join_server(name, &mut server).await {
            record_failure(&mut failure, error);
        }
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

/// Listen on loopback `port`; one the user did not choose (`option` names it)
/// gives way to a free one when it is taken.
///
/// WHY: a daemon serves one project, so a second project's finds the default
/// ports taken by the first one's. Clients find each by the endpoint record
/// of its project, not by its port (I-105 S1).
async fn bind_loopback(port: u16, chosen: bool, option: &str) -> anyhow::Result<TcpListener> {
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && chosen => {
            anyhow::bail!(
                "port {port} is in use, by another kotelid or another program: choose another \
                 with `{option} <port>`, or none, and a free one is taken"
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            info!("port {port} is in use, so a free one is taken (`{option}` chooses one)");
            TcpListener::bind(("127.0.0.1", 0)).await
        }
        bound => bound,
    };
    listener.with_context(|| format!("cannot listen on 127.0.0.1:{port} (`{option}`)"))
}

/// The bound remote listener and what it serves with.
struct RemoteListener {
    listener: TcpListener,
    address: std::net::SocketAddr,
    identity: crate::remote_tls::RemoteTlsIdentity,
    max_clients: usize,
}

/// Bind `[remote] listen` with the TLS identity, creating it on first use.
async fn bind_remote(
    settings: koteli_application::daemon::RemoteListenerSettings,
) -> anyhow::Result<RemoteListener> {
    let path = crate::remote_tls::identity_path()
        .context("no home directory to hold the remote listener's TLS key")?;
    let identity = crate::remote_tls::load_or_create(&path)?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("failed to bind [remote] listen = {}", settings.listen))?;
    let address = listener.local_addr()?;
    info!(
        fingerprint = %identity.fingerprint,
        max_clients = settings.max_clients,
        "remote TLS listening on {address}"
    );
    Ok(RemoteListener {
        listener,
        address,
        identity,
        max_clients: settings.max_clients,
    })
}

/// Accept connections on `listener` until shutdown; with `tls`, each one
/// starts with a TLS handshake (the remote listener).
pub(crate) async fn serve_tcp(
    listener: TcpListener,
    application: Arc<DaemonApplication>,
    authenticator: Authenticator,
    tls: Option<tokio_rustls::TlsAcceptor>,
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
            accepted = accept_client(&listener) => {
                match accepted {
                    Ok((stream, peer)) => {
                        debug!("new connection from {peer}");
                        match &tls {
                            None => connections.spawn(handle_connection(
                                stream,
                                application.clone(),
                                authenticator.clone(),
                                shutdown.clone(),
                                waiting.admit(),
                            )),
                            Some(acceptor) => connections.spawn(handle_remote_connection(
                                stream,
                                acceptor.clone(),
                                application.clone(),
                                authenticator.clone(),
                                shutdown.clone(),
                                waiting.admit(),
                            )),
                        };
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

/// Accept one client connection with Nagle's algorithm off.
///
/// WHY: the daemon writes a reply, a chat delta, or an event as soon as it
/// has one; with Nagle on, a frame written while an earlier one waits for
/// its ACK is held for the peer's delayed ACK (about 40 ms on Linux).
pub(crate) async fn accept_client(
    listener: &TcpListener,
) -> std::io::Result<(TcpStream, std::net::SocketAddr)> {
    let (stream, peer) = listener.accept().await?;
    if let Err(error) = stream.set_nodelay(true) {
        warn!(%error, %peer, "could not turn off Nagle's algorithm for a connection");
    }
    Ok((stream, peer))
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

    /// I-105 S1: a second project's daemon finds the default ports taken by
    /// the first one's.
    #[tokio::test]
    async fn a_port_nobody_chose_gives_way_to_a_free_one() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();

        let listener = bind_loopback(port, false, "--port").await.unwrap();

        let address = listener.local_addr().unwrap();
        assert!(address.ip().is_loopback());
        assert_ne!(address.port(), port);
    }

    #[tokio::test]
    async fn a_chosen_port_that_is_taken_is_named_with_its_option() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();

        let error = bind_loopback(port, true, "--http-port").await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains(&format!("port {port} is in use")),
            "{message}"
        );
        assert!(message.contains("`--http-port <port>`"), "{message}");
    }

    /// A remote TLS listener on an OS-assigned port, with its fingerprint.
    async fn remote_listener(
        application: Arc<DaemonApplication>,
        clients: Arc<ClientTokens>,
        max_clients: usize,
        home: &std::path::Path,
    ) -> (
        std::net::SocketAddr,
        String,
        watch::Sender<bool>,
        tokio::task::JoinHandle<std::io::Result<()>>,
    ) {
        let identity = crate::remote_tls::load_or_create(&home.join("remote-key.pem")).unwrap();
        let fingerprint = identity.fingerprint.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(serve_tcp(
            listener,
            application,
            Authenticator::remote(clients, max_clients),
            Some(tokio_rustls::TlsAcceptor::from(identity.config)),
            shutdown_rx,
            WaitingConnections::new(ListenerKind::Remote, DEFAULT_WAITING_CONNECTIONS),
        ));
        (address, fingerprint, shutdown_tx, server)
    }

    fn remote_endpoint(
        address: std::net::SocketAddr,
        token: &str,
        fingerprint: &str,
    ) -> koteli_protocol::DaemonEndpoint {
        let mut endpoint = koteli_protocol::DaemonEndpoint::new("127.0.0.1", address.port());
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new(token));
        endpoint.tls_fingerprint = Some(fingerprint.to_owned());
        endpoint
    }

    #[tokio::test]
    async fn the_remote_listener_serves_a_pinned_client_token_over_tls_only() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let home = tempfile::tempdir().unwrap();
        let clients = Arc::new(ClientTokens::new(Some(home.path().join("clients.json"))));
        let issued = clients
            .issue("laptop", None, crate::client_tokens::now_unix_ms())
            .unwrap();
        let (address, fingerprint, shutdown_tx, server) =
            remote_listener(application.clone(), clients.clone(), 1, home.path()).await;

        // The pinned certificate and a client token: served.
        let mut client = koteli_client::DaemonClient::connect_endpoint(remote_endpoint(
            address,
            &issued.token,
            &fingerprint,
        ))
        .await
        .expect("a pinned client connects");
        client.daemon_status().await.unwrap();

        // The same token's second connection shares its slot.
        let mut same_token = koteli_client::DaemonClient::connect_endpoint(remote_endpoint(
            address,
            &issued.token,
            &fingerprint,
        ))
        .await
        .expect("a token's second connection fits under max_clients = 1");
        same_token.daemon_status().await.unwrap();
        // Another token past `max_clients = 1`: refused, naming the cap.
        let desk = clients
            .issue("desk", None, crate::client_tokens::now_unix_ms())
            .unwrap();
        let past_cap = koteli_client::DaemonClient::connect_endpoint(remote_endpoint(
            address,
            &desk.token,
            &fingerprint,
        ))
        .await
        .err()
        .expect("the cap refuses a second client token");
        assert!(past_cap.to_string().contains("max_clients"), "{past_cap}");
        drop(client);
        drop(same_token);

        // Another certificate: refused before any token is sent.
        let other = format!("sha256:{}", "0".repeat(64));
        let mismatch = koteli_client::DaemonClient::connect_endpoint(remote_endpoint(
            address,
            &issued.token,
            &other,
        ))
        .await
        .err()
        .expect("a different certificate is refused");
        assert!(mismatch.to_string().contains("fingerprint"), "{mismatch}");

        // The per-start token: refused on this listener even when right.
        match koteli_client::DaemonClient::connect_endpoint(remote_endpoint(
            address,
            test_support::TEST_TOKEN,
            &fingerprint,
        ))
        .await
        {
            Err(error) => assert!(
                error.to_string().contains("client tokens only"),
                "unexpected refusal: {error}"
            ),
            Ok(_) => panic!("the per-start token was accepted remotely"),
        }

        // Plain TCP to the TLS port gets no daemon answer.
        let mut plain = koteli_protocol::DaemonEndpoint::new("127.0.0.1", address.port());
        plain.auth_token = Some(koteli_protocol::ClientToken::new(issued.token.clone()));
        assert!(
            tokio::time::timeout(
                Duration::from_secs(5),
                koteli_client::DaemonClient::connect_endpoint(plain)
            )
            .await
            .map_or(true, |connected| connected.is_err())
        );

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        runtime.shutdown().await.unwrap();
    }
    use crate::test_support;
    use crate::waiting::ListenerKind;

    #[tokio::test]
    async fn accepted_clients_have_nagles_algorithm_off() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = tokio::spawn(TcpStream::connect(address));

        let (stream, _) = accept_client(&listener).await.unwrap();

        assert!(stream.nodelay().unwrap());
        drop(client.await.unwrap().unwrap());
    }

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

    /// What this thread logs while the guards `capture_logs` returns live.
    #[derive(Clone, Default)]
    struct Logged(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Logged {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Logged {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    fn capture_logs(
        level: tracing::Level,
    ) -> (Logged, tracing::subscriber::DefaultGuard, tracing::Dispatch) {
        let logged = Logged::default();
        let writer = logged.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        // WHY a second dispatcher: with one registered, a line's interest is
        // decided by the first thread to reach it, which may log nowhere and
        // cache "never" for the process (T-192).
        let peer = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        (logged, guard, peer)
    }

    /// One client command opens several connections and a dashboard polls:
    /// at the default level a connection's open and close would bury what
    /// the daemon did.
    #[tokio::test]
    async fn a_connections_open_and_close_are_logged_at_debug_only() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        for (level, shown) in [(tracing::Level::INFO, false), (tracing::Level::DEBUG, true)] {
            let (logged, _guard, _peer) = capture_logs(level);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let server = tokio::spawn(serve_tcp(
                listener,
                application.clone(),
                test_support::authenticator(),
                None,
                shutdown_rx,
                WaitingConnections::new(ListenerKind::Tcp, DEFAULT_WAITING_CONNECTIONS),
            ));
            let mut client = TcpStream::connect(address).await.unwrap();
            test_support::authenticate(&mut client).await;
            drop(client);
            // The close is seen at once on loopback; at INFO nothing shows.
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                while !logged.text().contains("client disconnected") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            shutdown_tx.send(true).unwrap();
            server.await.unwrap().unwrap();

            let text = logged.text();
            assert_eq!(
                text.contains("new connection from"),
                shown,
                "{level}: {text}"
            );
            assert_eq!(
                text.contains("client disconnected"),
                shown,
                "{level}: {text}"
            );
        }
        runtime.shutdown().await.unwrap();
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
            None,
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
