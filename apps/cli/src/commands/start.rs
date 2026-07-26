use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use tracing::info;

use crate::commands::init::{CliConfig, initialize_runtime};
use crate::error::{CliError, CliResult};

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

pub async fn handle_start(cmd: StartCommand) -> CliResult<()> {
    let config = CliConfig {
        llm_provider: cmd.llm_provider,
        llm_api_key: cmd.llm_api_key,
        llm_model: cmd.llm_model,
        llm_base_url: cmd.llm_base_url,
        llm_temperature: cmd.llm_temperature,
        repo_path: cmd.repo_path,
        workers: cmd.workers,
    };

    let runtime = initialize_runtime(config).await?;
    let application = runtime.application();

    info!("daemon started, waiting for ctrl-c");
    let run_result: CliResult<()> = async {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        let mut count = 0u64;
        loop {
            tokio::select! {
                signal = tokio::signal::ctrl_c() => {
                    signal.map_err(CliError::internal)?;
                    info!("received ctrl-c, shutting down daemon");
                    break;
                }
                _ = interval.tick() => {
                    count += 1;
                    let status = application.status().await.map_err(CliError::internal)?;
                    info!(
                        "[heartbeat #{count}] running={} queued={} total_events={}",
                        status.running_tasks,
                        status.queued_tasks,
                        status.total_events
                    );
                }
            }
        }
        Ok(())
    }
    .await;

    let shutdown_result = runtime.shutdown().await.map_err(CliError::internal);
    match (run_result, shutdown_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => {
            info!("runtime shut down cleanly");
            Ok(())
        }
    }
}
