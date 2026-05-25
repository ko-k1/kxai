use crate::output::format;
use clap::Args;
use kxai_client::client::DaemonClient;
use kxai_shared::event::Event;
use kxai_shared::protocol::SubscribeFilter;

#[derive(Args)]
pub struct TraceCommand {
    pub task_id: Option<String>,
}

#[derive(Args)]
pub struct LogCommand {
    pub task_id: Option<String>,
}

pub async fn handle_trace(args: TraceCommand) -> anyhow::Result<()> {
    let task_id = match args.task_id {
        Some(id) => id,
        None => {
            println!("Usage: kxai trace <task-id>");
            return Ok(());
        }
    };
    let cwd = std::env::current_dir()?;
    let client = match DaemonClient::connect(&cwd).await {
        Ok(c) => c,
        Err(_) => {
            println!("Daemon not found. Start one with `kxaid`, then retry.");
            return Ok(());
        }
    };
    let mut events = client
        .subscribe_events(SubscribeFilter::task_str(&task_id))
        .await?;
    println!("Events for task {task_id}:");
    loop {
        match events.recv().await {
            Ok(Some(frame)) => {
                if let Some(msg) = display_event(&frame.event.event) {
                    println!("  {msg}");
                }
                match &frame.event.event {
                    Event::TaskFailed(_, _) | Event::TaskCompleted(_, _) => break,
                    _ => {}
                }
            }
            Ok(None) => {
                println!("  (stream closed)");
                break;
            }
            Err(e) => {
                println!("  error: {e}");
                break;
            }
        }
    }
    Ok(())
}

pub async fn handle_log(args: LogCommand) -> anyhow::Result<()> {
    let task_id = match args.task_id {
        Some(id) => id,
        None => {
            println!("Usage: kxai log <task-id>");
            return Ok(());
        }
    };
    let cwd = std::env::current_dir()?;
    let client = match DaemonClient::connect(&cwd).await {
        Ok(c) => c,
        Err(_) => {
            println!("Daemon not found. Start one with `kxaid`, then retry.");
            return Ok(());
        }
    };
    let mut events = client
        .subscribe_events(SubscribeFilter::task_str(&task_id))
        .await?;
    println!("Log for task {task_id}:");
    loop {
        match events.recv().await {
            Ok(Some(frame)) => {
                let ts = frame.event.timestamp.format("%H:%M:%S%.3f");
                let msg = display_event(&frame.event.event)
                    .unwrap_or_else(|| format!("{:?}", frame.event.event));
                println!("  [{ts}] {msg}");
            }
            Ok(None) => {
                println!("  (end of log)");
                break;
            }
            Err(e) => {
                println!("  error: {e}");
                break;
            }
        }
    }
    Ok(())
}

pub async fn handle_metrics() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let mut client = match DaemonClient::connect(&cwd).await {
        Ok(c) => c,
        Err(_) => {
            println!("Daemon not found. Start one with `kxaid`.");
            return Ok(());
        }
    };
    let status = client.daemon_status().await?;
    let uptime = {
        let h = status.uptime_secs / 3600;
        let m = (status.uptime_secs % 3600) / 60;
        let s = status.uptime_secs % 60;
        if h > 0 {
            format!("{h}h {m}m {s}s")
        } else if m > 0 {
            format!("{m}m {s}s")
        } else {
            format!("{s}s")
        }
    };
    format::print_table(
        &["Metric", "Value"],
        &[
            vec!["Running Tasks".into(), status.running_tasks.to_string()],
            vec!["Queued Tasks".into(), status.queued_tasks.to_string()],
            vec!["Total Events".into(), status.total_events.to_string()],
            vec!["Uptime".into(), uptime],
        ],
    );
    Ok(())
}

fn display_event(event: &Event) -> Option<String> {
    match event {
        Event::TaskCreated(id) => Some(format!("task {id}: created")),
        Event::TaskStarted(id) => Some(format!("task {id}: started")),
        Event::TaskCompleted(id, _) => Some(format!("task {id}: completed")),
        Event::TaskFailed(id, _) => Some(format!("task {id}: failed")),
        Event::TaskBlocked(id, deps) => Some(format!("task {id}: blocked by {deps:?}")),
        Event::AgentSpawned(id) => Some(format!("agent {id}: spawned")),
        Event::AgentReady(id) => Some(format!("agent {id}: ready")),
        Event::AgentCompleted(id) => Some(format!("agent {id}: completed")),
        Event::AgentFailed(id, err) => Some(format!("agent {id}: failed {err}")),
        Event::AIThinkStarted {
            agent_id, model, ..
        } => Some(format!("agent {agent_id}: thinking ({model})")),
        Event::AIThinkCompleted {
            agent_id,
            latency_ms,
            ..
        } => Some(format!("agent {agent_id}: done in {latency_ms}ms")),
        Event::AIThinkToken { token, .. } => {
            print!("{token}");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            None
        }
        Event::SnapshotCreated(_) => Some("snapshot created".into()),
        Event::CommitAccepted { id, agent } => Some(format!("commit {id} accepted by {agent}")),
        Event::CommitRejected { id, error } => Some(format!("commit {id} rejected: {error}")),
        _ => None,
    }
}
