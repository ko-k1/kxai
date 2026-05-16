use kxai_client::client::DaemonClient;
use crate::output::format;

pub async fn handle_status() -> anyhow::Result<()> {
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
