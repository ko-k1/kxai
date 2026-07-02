use crate::output::format;
use kxai_client::client::DaemonClient;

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

    let mut rows = vec![
        vec!["Running Tasks".into(), status.running_tasks.to_string()],
        vec!["Queued Tasks".into(), status.queued_tasks.to_string()],
        vec!["Total Events".into(), status.total_events.to_string()],
        vec!["Uptime".into(), uptime],
    ];

    if let Some(provider) = status.provider_status {
        rows.push(vec!["LLM Provider".into(), provider.provider]);
        rows.push(vec!["LLM Readiness".into(), provider.state.to_string()]);
        if let Some(model) = provider.model {
            rows.push(vec!["LLM Model".into(), model]);
        }
        if let Some(base_url) = provider.base_url {
            rows.push(vec!["LLM Base URL".into(), base_url]);
        }
        if let Some(message) = provider.last_error_message {
            rows.push(vec!["LLM Error".into(), message]);
        }
    }

    format::print_table(&["Metric", "Value"], &rows);
    Ok(())
}
