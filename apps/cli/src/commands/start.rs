use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use tracing::{error, info};

use crate::commands::init::{CliConfig, initialize_runtime};

#[derive(Args)]
pub struct StartCommand {
    #[arg(long)]
    pub workers: Option<usize>,

    #[arg(long)]
    pub repo_path: Option<PathBuf>,

    #[arg(long)]
    pub llm_provider: Option<String>,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long)]
    pub llm_model: Option<String>,

    #[arg(long)]
    pub llm_base_url: Option<String>,

    #[arg(long)]
    pub llm_temperature: Option<f64>,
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
        sandbox: None,
    };

    // Reuse the shared initializer to avoid duplicating runtime setup logic
    let ctx = initialize_runtime(config).await?;
    let event_bus = ctx.event_bus.clone();
    let runtime = ctx.runtime;
    let runtime_task = ctx.runtime_task;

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
                let snapshot = runtime.snapshot().await?;
                let running = snapshot.running_count();
                let queued = snapshot.queued_count();
                let events = event_bus.event_count().await;
                info!("[heartbeat #{count}] running={running} queued={queued} total_events={events}");
            }
        }
    }

    if let Err(e) = runtime.shutdown().await {
        error!("failed to send shutdown: {e}");
    }

    match runtime_task.await {
        Ok(_) => info!("runtime shut down cleanly"),
        Err(e) => error!("runtime task failed: {e}"),
    }
    Ok(())
}
