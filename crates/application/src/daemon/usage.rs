//! Cost per task over a project's usage log, at the daemon's prices
//! (`.agents/plans/2026-10-30-cost-per-task.md`, C3).

use std::path::{Path, PathBuf};

use koteli_core::cost_report::CostReport;
use koteli_core::execution::{UsageLog, UsageLogError};
use koteli_infrastructure::usage_log::JsonlUsageLog;

use super::config::{DaemonConfigError, load_user_daemon_file, price_table};

/// The report over one project's log.
#[derive(Debug, Clone)]
pub struct UsageSummary {
    pub report: CostReport,
    /// Lines the log holds that could not be read: a torn last line, or a
    /// newer schema.
    pub unreadable: usize,
    /// Where the log is kept.
    pub log: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum UsageSummaryError {
    #[error(transparent)]
    Config(#[from] DaemonConfigError),
    #[error(transparent)]
    Log(#[from] UsageLogError),
}

/// The report over the usage `kotelid` logged for `project_root` under
/// `koteli_home`, at the prices the daemon reads (`~/.koteli/koteli.toml`).
pub async fn usage_summary(
    koteli_home: &Path,
    project_root: &Path,
) -> Result<UsageSummary, UsageSummaryError> {
    let prices = price_table(load_user_daemon_file()?.prices.unwrap_or_default())?;
    let log = JsonlUsageLog::for_project(koteli_home, project_root);
    let logged = log.read().await?;
    Ok(UsageSummary {
        report: CostReport::of(&logged.records, &prices),
        unreadable: logged.unreadable,
        log: log.path().to_path_buf(),
    })
}
