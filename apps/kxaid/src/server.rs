use std::sync::Arc;
use std::time::Instant;

use kxai_client::discovery;
use kxai_shared::protocol::DaemonInfo;
use tokio::net::TcpListener;
use tracing::{error, info, warn};

use crate::config::{Cli, ResolvedDaemonConfig};
use crate::handler::handle_connection;
use crate::runtime_bootstrap::try_bootstrap_runtime;
use crate::state::DaemonState;
use crate::subscriber::SubscriberRegistry;

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let config = ResolvedDaemonConfig::load(cli)?;

    info!("kxaid v{} starting", env!("CARGO_PKG_VERSION"));

    let runtime = try_bootstrap_runtime(&config).await?;

    let daemon_info = DaemonInfo {
        pid: std::process::id(),
        port: config.port,
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let addr = format!("127.0.0.1:{}", config.port);
    let listener = TcpListener::bind(&addr).await?;
    info!("daemon listening on {addr}");

    discovery::write_port_file(&config.project_root, &daemon_info)?;
    info!(
        "port file written to {}/.kxai/daemon.json",
        config.project_root.display()
    );
    match discovery::write_user_port_file(&daemon_info) {
        Ok(Some(path)) => info!("user daemon endpoint written to {}", path.display()),
        Ok(None) => warn!("user daemon endpoint unavailable: no user data directory"),
        Err(error) => warn!("failed to write user daemon endpoint: {error}"),
    }

    let subs = Arc::new(SubscriberRegistry::new());
    subs.spawn_fan_out(&runtime.event_bus);

    let daemon_state = Arc::new(DaemonState {
        cmd_tx: runtime.cmd_tx.clone(),
        running_agents: runtime.running_agents,
        tasks: runtime.tasks,
        scheduler: runtime.scheduler.clone(),
        event_bus: runtime.event_bus.clone(),
        subs: subs.clone(),
        start_time: Instant::now(),
        project_root: config.project_root.clone(),
        llm_provider: config.llm_provider.clone(),
        llm_model: config.llm_model.clone(),
        context_window: config.context_window,
        auto_compact: config.auto_compact,
        auto_compact_threshold: config.auto_compact_threshold,
        provider_health: runtime.provider_health,
        behavior_factory: runtime.behavior_factory,
    });

    let http_handle = {
        let http_state = daemon_state.clone();
        let http_port = config.http_port;
        info!("HTTP dashboard at http://127.0.0.1:{http_port}");
        Some(tokio::spawn(async move {
            if let Err(e) = crate::http::start_http_server(http_state, http_port).await {
                error!("HTTP server failed: {e}");
            }
        }))
    };

    let accept_handle = {
        let daemon_state = daemon_state.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        info!("new connection from {peer}");
                        let state = daemon_state.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, state).await;
                        });
                    }
                    Err(e) => {
                        error!("accept error: {e}");
                    }
                }
            }
        })
    };

    tokio::signal::ctrl_c().await?;
    info!("received ctrl-c, shutting down daemon");

    if let Err(e) = runtime
        .cmd_tx
        .send(kxai_core::runtime::RuntimeCommand::Shutdown)
        .await
    {
        error!("failed to send shutdown: {e}");
    }

    accept_handle.abort();
    if let Some(h) = http_handle {
        h.abort();
    }

    match runtime.runtime_handle.await {
        Ok(_) => info!("runtime shut down cleanly"),
        Err(e) => error!("runtime task failed: {e}"),
    }

    discovery::remove_port_file_if_matches(&config.project_root, &daemon_info);
    discovery::remove_user_port_file(&daemon_info);
    info!("daemon stopped");
    Ok(())
}
