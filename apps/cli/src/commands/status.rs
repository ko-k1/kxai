use koteli_protocol::DaemonStatusResult;

use crate::error::CliResult;
use crate::gateway::{DaemonGateway, StatusGateway};
use crate::output::format::{self, OutputFormat};

/// What `koteli-cli metrics`, `status` without its provider rows before
/// 2026-12, prints on stderr before the status it now runs.
pub(crate) const METRICS_NOTICE: &str = "koteli-cli metrics is now koteli-cli status; the old \
     name works until the next release";

/// The provider row of a daemon with no model set up (I-088 S2).
const NO_MODEL: &str = "none set up";

pub async fn handle_status(output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let status = gateway.status().await?;
    print!("{}", format_status(status, output)?);
    Ok(())
}

pub(crate) fn format_status(status: DaemonStatusResult, output: OutputFormat) -> CliResult<String> {
    match output {
        OutputFormat::Text => Ok(render_status(status)),
        OutputFormat::Json => format::render_json(&status),
    }
}

pub(crate) fn render_status(status: DaemonStatusResult) -> String {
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

    if let Some(provider) = status.provider_status {
        // WHY by the status's own provider: a daemon with no model set up
        // reports none (I-088 S1), and its readiness names no provider.
        let name = match &status.llm_provider {
            None if provider.provider.is_empty() => NO_MODEL.to_owned(),
            _ => provider.provider,
        };
        rows.push(vec!["LLM Provider".into(), name]);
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

        let output = render_status(gateway.status().await.unwrap());

        assert!(output.contains("Running Tasks"));
        assert!(output.contains("1h 1m 1s"));
    }

    #[test]
    fn json_status_is_a_typed_machine_readable_document() {
        let output = format_status(status(), OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();

        assert_eq!(value["running_tasks"], 2);
        assert_eq!(value["uptime_secs"], 3661);
    }

    /// I-088 S2: with no model set up the provider row says so, where it
    /// was blank, and the error row carries the setup line.
    #[test]
    fn a_daemon_with_no_model_says_none_is_set_up() {
        let mut no_model: DaemonStatusResult = serde_json::from_value(serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0,
            "provider_status": {
                "provider": "",
                "state": "invalid_config",
                "last_error_kind": "auth",
                "last_error_message": "No model is set up: log in first.",
                "updated_at": "2026-12-07T00:00:00Z"
            }
        }))
        .unwrap();

        let output = render_status(no_model.clone());
        let row = |name: &str| {
            output
                .lines()
                .find(|line| line.contains(name))
                .unwrap_or_default()
                .to_owned()
        };
        assert!(row("LLM Provider").contains(NO_MODEL), "{output}");
        assert!(
            row("LLM Error").contains("No model is set up: log in first."),
            "{output}"
        );

        no_model.llm_provider = Some("lm-studio".into());
        if let Some(provider) = no_model.provider_status.as_mut() {
            provider.provider = "lm-studio".into();
        }
        let output = render_status(no_model);
        assert!(!output.contains(NO_MODEL), "{output}");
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
