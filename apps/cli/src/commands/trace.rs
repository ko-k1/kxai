use clap::Args;

#[derive(Args)]
pub struct TraceCommand {
    pub task_id: Option<String>,
}

#[derive(Args)]
pub struct LogCommand {
    pub task_id: Option<String>,
}

pub async fn handle_trace(args: TraceCommand) -> anyhow::Result<()> {
    match args.task_id {
        Some(id) => println!("Trace for task {id} requires a running daemon with persisted event history."),
        None => println!("Please specify a task ID: `kxai trace <task-id>`"),
    }
    Ok(())
}

pub async fn handle_log(args: LogCommand) -> anyhow::Result<()> {
    match args.task_id {
        Some(id) => println!("Log for task {id} requires a running daemon with persisted event history."),
        None => println!("Please specify a task ID: `kxai log <task-id>`"),
    }
    Ok(())
}

pub async fn handle_metrics() -> anyhow::Result<()> {
    println!("Metrics require a running daemon with accumulated runtime data.");
    println!("Not available in single-process mode.");
    Ok(())
}
