use koteli_protocol::DaemonStatusResult;

use crate::error::CliResult;
use crate::gateway::{DaemonGateway, StatusGateway};
use crate::output::format::{self, OutputFormat};

pub async fn handle_status(output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let status = gateway.status().await?;
    print!("{}", format_status(status, true, output)?);
    Ok(())
}

/// WHY: metrics is a provider-excluded status view, so it lives with the
/// status renderer instead of the task-event streaming module.
pub async fn handle_metrics(output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let status = gateway.status().await?;
    print!("{}", format_status(status, false, output)?);
    Ok(())
}

pub(crate) fn format_status(
    status: DaemonStatusResult,
    include_provider: bool,
    output: OutputFormat,
) -> CliResult<String> {
    match output {
        OutputFormat::Text => Ok(render_status(status, include_provider)),
        OutputFormat::Json => format::render_json(&status),
    }
}

pub(crate) fn render_status(status: DaemonStatusResult, include_provider: bool) -> String {
    let mut rows = vec![
        vec!["Running Tasks".into(), status.running_tasks.to_string()],
        vec!["Queued Tasks".into(), status.queued_tasks.to_string()],
        vec!["Total Events".into(), status.total_events.to_string()],
        vec!["Uptime".into(), render_uptime(status.uptime_secs)],
    ];
    if let Some(node) = &status.node_id {
        rows.push(vec![
            "Node".into(),
            format!("{node} (rank {})", status.node_rank.unwrap_or(0)),
        ]);
    }

    if include_provider && let Some(provider) = status.provider_status {
        rows.push(vec!["LLM Provider".into(), provider.provider]);
        rows.push(vec!["LLM Readiness".into(), provider.state.to_string()]);
        if let Some(model) = provider.model {
            rows.push(vec!["LLM Model".into(), model]);
        }
        if let Some(message) = provider.last_error_message {
            rows.push(vec!["LLM Error".into(), message]);
        }
    }

    format::render_table(&["Metric", "Value"], &rows)
}

fn render_uptime(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct FakeStatusGateway {
        status: Option<DaemonStatusResult>,
    }

    struct UnavailableStatusGateway;

    #[async_trait]
    impl StatusGateway for FakeStatusGateway {
        async fn status(&mut self) -> CliResult<DaemonStatusResult> {
            self.status
                .take()
                .ok_or_else(|| crate::error::CliError::internal(anyhow::anyhow!("used twice")))
        }
    }

    #[async_trait]
    impl StatusGateway for UnavailableStatusGateway {
        async fn status(&mut self) -> CliResult<DaemonStatusResult> {
            Err(crate::error::CliError::Unavailable("daemon offline".into()))
        }
    }

    fn status() -> DaemonStatusResult {
        serde_json::from_value(serde_json::json!({
            "running_tasks": 2,
            "queued_tasks": 3,
            "total_events": 9,
            "uptime_secs": 3661
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn fake_gateway_status_has_deterministic_rendering() {
        let mut gateway = FakeStatusGateway {
            status: Some(status()),
        };

        let output = render_status(gateway.status().await.unwrap(), true);

        assert!(output.contains("Running Tasks"));
        assert!(output.contains("1h 1m 1s"));
    }

    #[test]
    fn json_status_is_a_typed_machine_readable_document() {
        let output = format_status(status(), true, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();

        assert_eq!(value["running_tasks"], 2);
        assert_eq!(value["uptime_secs"], 3661);
    }

    #[test]
    fn uptime_boundaries_are_explicit() {
        assert_eq!(render_uptime(7), "7s");
        assert_eq!(render_uptime(67), "1m 7s");
        assert_eq!(render_uptime(3_667), "1h 1m 7s");
    }

    #[tokio::test]
    async fn status_gateway_preserves_unavailable_and_internal_failures() {
        let mut unavailable = UnavailableStatusGateway;
        assert!(matches!(
            unavailable.status().await,
            Err(crate::error::CliError::Unavailable(_))
        ));

        let mut internal = FakeStatusGateway { status: None };
        assert!(matches!(
            internal.status().await,
            Err(crate::error::CliError::Internal(_))
        ));
    }
}
