use std::sync::Arc;

use kxai_core::event::EventBus;
use kxai_core::runtime::Runtime;
use kxai_core::scheduler::Scheduler;
use tokio::sync::RwLock;
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    info!("kxai coordinator starting");

    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(5)));

    let mut runtime = Runtime::new(event_bus.clone(), scheduler.clone());
    let _cmd_tx = runtime.command_sender();

    let _runtime_handle = tokio::spawn(async move {
        runtime.run().await;
    });

    // TODO: load tasks from config/CLI
    info!("runtime started, waiting for tasks");

    // Keep main alive
    tokio::signal::ctrl_c().await?;
    info!("shutdown signal received");

    Ok(())
}
