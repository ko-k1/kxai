//! `task cost`: cost per task over the usage `kotelid` logged for this
//! project, at the daemon's configured prices.

use std::path::{Path, PathBuf};

use koteli_application::daemon::{UsageSummary, UsageSummaryError, usage_summary};
use koteli_client::discovery;
use koteli_protocol::{TaskCost, tokens_label};
use serde::Serialize;

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, StatusGateway};
use crate::output::format::{self, OutputFormat};

pub(super) async fn task_cost(output: OutputFormat) -> CliResult<String> {
    let home = koteli_shared::config_dir::home().ok_or_else(|| {
        CliError::Unavailable("no home directory, so no ~/.koteli usage log to read".into())
    })?;
    let project = project_root().await?;
    let summary = usage_summary(&home, &project)
        .await
        .map_err(|error| match error {
            UsageSummaryError::Config(_) => CliError::InvalidInput(error.to_string()),
            UsageSummaryError::Log(_) => CliError::internal(error),
        })?;
    render_cost(&summary, &project, output)
}

/// The project the daemon logs for: a running daemon's own root, since it
/// names the log by that exact path, else the project this directory is in.
async fn project_root() -> CliResult<PathBuf> {
    let current_dir = std::env::current_dir().map_err(CliError::internal)?;
    if let Ok(mut gateway) = DaemonGateway::connect(&current_dir).await
        && let Ok(status) = gateway.status().await
        && let Some(root) = status.project_root
    {
        return Ok(PathBuf::from(root));
    }
    Ok(discovery::find_project_root(&current_dir).unwrap_or(current_dir))
}

#[derive(Serialize)]
struct CostOutput<'a> {
    project: &'a Path,
    log: &'a Path,
    unreadable_lines: usize,
    #[serde(flatten)]
    report: &'a koteli_core::cost_report::CostReport,
}

pub(super) fn render_cost(
    summary: &UsageSummary,
    project: &Path,
    output: OutputFormat,
) -> CliResult<String> {
    let report = &summary.report;
    if output == OutputFormat::Json {
        return format::render_json(&CostOutput {
            project,
            log: &summary.log,
            unreadable_lines: summary.unreadable,
            report,
        });
    }
    let dollars = |micro_usd: u64| {
        TaskCost {
            micro_usd,
            unpriced_tokens: 0,
        }
        .label()
    };
    let percent = |share: Option<f64>| {
        share.map_or_else(|| "-".into(), |share| format!("{:.1}%", share * 100.0))
    };
    let mut rows = vec![
        vec!["Project".into(), project.display().to_string()],
        vec!["Log".into(), summary.log.display().to_string()],
        vec![
            "Tasks".into(),
            format!(
                "{} ({} solved; {} sub-tasks rolled up)",
                report.tasks, report.solved, report.sub_tasks
            ),
        ],
    ];
    match report.cost {
        Some(cost) => {
            let as_of = report
                .prices_as_of
                .as_deref()
                .map(|as_of| format!(" (prices as of {as_of})"))
                .unwrap_or_default();
            rows.push(vec![
                "Total cost".into(),
                format!("{}{as_of}", dollars(cost.total_micro_usd)),
            ]);
            rows.push(vec![
                "Cost per task".into(),
                format!(
                    "mean {}, median {}",
                    dollars(cost.mean_micro_usd),
                    dollars(cost.median_micro_usd)
                ),
            ]);
            rows.push(vec![
                "Cost per solved task".into(),
                cost.per_solved_micro_usd
                    .map_or_else(|| "-".into(), dollars),
            ]);
        }
        None if report.tasks > 0 => rows.push(vec![
            "Cost".into(),
            "- (no [prices] in ~/.koteli/koteli.toml)".into(),
        ]),
        None => {}
    }
    if report.unpriced_tokens > 0 {
        rows.push(vec![
            "Unpriced tokens".into(),
            tokens_label(report.unpriced_tokens),
        ]);
    }
    rows.push(vec![
        "Tokens".into(),
        format!(
            "{} ({} per solved task)",
            tokens_label(report.tokens),
            report
                .tokens_per_solved
                .map_or_else(|| "-".into(), tokens_label)
        ),
    ]);
    let models: Vec<String> = report
        .models
        .iter()
        .map(|(model, calls)| format!("{model} {calls}"))
        .collect();
    rows.push(vec![
        "Model calls".into(),
        if models.is_empty() {
            report.model_calls.to_string()
        } else {
            format!("{} ({})", report.model_calls, models.join(", "))
        },
    ]);
    rows.push(vec![
        "Cache hit rate".into(),
        percent(report.cache_hit_rate),
    ]);
    rows.push(vec![
        "Fixed payload share".into(),
        percent(report.fixed_payload_share),
    ]);
    if summary.unreadable > 0 {
        rows.push(vec![
            "Unreadable lines".into(),
            format!("{} (skipped)", summary.unreadable),
        ]);
    }
    Ok(format::render_table(&["Metric", "Value"], &rows))
}

#[cfg(test)]
mod tests {
    use koteli_core::cost_report::{CostMetrics, CostReport};

    use super::*;

    fn summary(cost: Option<CostMetrics>) -> UsageSummary {
        UsageSummary {
            report: CostReport {
                tasks: 3,
                solved: 2,
                sub_tasks: 1,
                model_calls: 9,
                tokens: 42_000,
                tokens_per_solved: Some(21_000),
                cache_hit_rate: Some(0.625),
                fixed_payload_share: Some(0.25),
                cost,
                unpriced_tokens: 1_200,
                prices_as_of: Some("2026-11-03".into()),
                models: [("deepseek-chat".to_owned(), 9)].into(),
            },
            unreadable: 1,
            log: PathBuf::from("/home/u/.koteli/runtime/abc/usage.jsonl"),
        }
    }

    #[test]
    fn the_report_names_cost_tokens_cache_and_skipped_lines() {
        let text = render_cost(
            &summary(Some(CostMetrics {
                total_micro_usd: 183_000,
                mean_micro_usd: 61_000,
                median_micro_usd: 50_000,
                per_solved_micro_usd: Some(91_500),
            })),
            Path::new("/work/p"),
            OutputFormat::Text,
        )
        .unwrap();
        let row = |metric: &str| {
            text.lines()
                .find(|line| line.trim_start().starts_with(metric))
                .unwrap_or_else(|| panic!("no {metric} row: {text}"))
                .to_owned()
        };
        assert!(row("Tasks").contains("3 (2 solved; 1 sub-tasks rolled up)"));
        assert!(row("Total cost").contains("$0.1830 (prices as of 2026-11-03)"));
        assert!(row("Cost per task").contains("mean $0.0610, median $0.0500"));
        assert!(row("Cost per solved task").contains("$0.0915"));
        assert!(row("Unpriced tokens").contains("1.2k"));
        assert!(row("Tokens").contains("42.0k (21.0k per solved task)"));
        assert!(row("Model calls").contains("9 (deepseek-chat 9)"));
        assert!(row("Cache hit rate").contains("62.5%"));
        assert!(row("Fixed payload share").contains("25.0%"));
        assert!(row("Unreadable lines").contains("1 (skipped)"));
    }

    #[test]
    fn without_prices_the_report_says_so_and_json_keeps_every_metric() {
        let text = render_cost(&summary(None), Path::new("/work/p"), OutputFormat::Text).unwrap();
        assert!(
            text.contains("no [prices] in ~/.koteli/koteli.toml"),
            "{text}"
        );
        assert!(!text.contains("Total cost"));

        let json = render_cost(&summary(None), Path::new("/work/p"), OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["tasks"], 3);
        assert_eq!(value["cost"], serde_json::Value::Null);
        assert_eq!(value["unreadable_lines"], 1);
        assert_eq!(value["log"], "/home/u/.koteli/runtime/abc/usage.jsonl");
    }
}
