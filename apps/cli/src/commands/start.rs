use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use kxai_core::runtime::RuntimeCommand;
use tracing::{error, info};

use crate::commands::init::{initialize_runtime, CliConfig};

#[derive(Args)]
pub struct StartCommand {
    #[arg(long, default_value = "5")]
    pub workers: usize,

    #[arg(long)]
    pub repo_path: Option<PathBuf>,

    #[arg(long, default_value = "mock")]
    pub llm_provider: String,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long)]
    pub llm_model: Option<String>,

    #[arg(long)]
    pub llm_base_url: Option<String>,

    #[arg(long, default_value = "0.7")]
    pub llm_temperature: f64,
}

pub async fn handle_start(cmd: StartCommand) -> anyhow::Result<()> {
    let config = CliConfig {
        llm_provider: cmd.llm_provider,
        llm_api_key: cmd.llm_api_key,
        llm_model: cmd.llm_model,
        llm_base_url: cmd.llm_base_url,
        llm_temperature: cmd.llm_temperature,
        repo_path: cmd.repo_path,
        workers: cmd.workers,
        timeout: None,
    };

    // Reuse the shared initializer to avoid duplicating runtime setup logic
    let ctx = initialize_runtime(config).await?;
    let event_bus = ctx.event_bus.clone();
    let scheduler = ctx.scheduler.clone();
    let cmd_tx = ctx.cmd_tx.clone();
    let runtime_handle = ctx.runtime_handle;

    info!("daemon started, waiting for ctrl-c");
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    let mut count = 0u64;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("received ctrl-c, shutting down daemon");
                break;
            }
            _ = interval.tick() => {
                count += 1;
                let running = scheduler.read().await.running_count();
                let queued = scheduler.read().await.queued_count();
                let events = event_bus.event_count().await;
                info!("[heartbeat #{count}] running={running} queued={queued} total_events={events}");
            }
        }
    }

    if let Err(e) = cmd_tx.send(RuntimeCommand::Shutdown).await {
        error!("failed to send shutdown: {e}");
    }

    match runtime_handle.await {
        Ok(_) => info!("runtime shut down cleanly"),
        Err(e) => error!("runtime task failed: {e}"),
    }
    Ok(())
}
