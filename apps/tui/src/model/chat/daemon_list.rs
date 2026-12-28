//! The daemon's conversations in the session picker (ADR-0015 Decision 8).
//!
//! The picker's catalog (`SessionCatalogView::build`) lists them after the
//! local sessions; its view and its keys filter that one list.

use chrono::{DateTime, Utc};
use koteli_protocol::{SessionOutcome, SessionSummary};
use uuid::Uuid;

use crate::session::SessionInfo;

/// What the picker shows for a conversation only the daemon has.
pub(crate) const DAEMON_AGENT: &str = "daemon";

/// A summary's RFC 3339 time; one that does not parse reads as the epoch.
pub(crate) fn summary_time(at: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(at)
        .map(|at| at.with_timezone(&Utc))
        .unwrap_or_default()
}

/// Whether `id` is a conversation only the daemon has.
pub(crate) fn daemon_only(local: &[SessionInfo], daemon: &[SessionSummary], id: Uuid) -> bool {
    !local.iter().any(|session| session.id == id)
        && daemon
            .iter()
            .any(|summary| Uuid::parse_str(&summary.session_id).ok() == Some(id))
}

/// What a TUI that just connected says of the daemon's running turns, those
/// of the sessions in `open` aside; `None` when there are none.
///
/// WHY said, not opened: the turn may be another client's, and a TUI started
/// for new work must not land in it (T-508).
pub(crate) fn running_notice(daemon: &[SessionSummary], open: &[Uuid]) -> Option<String> {
    let running: Vec<&SessionSummary> = daemon
        .iter()
        .filter(|summary| turn_runs(summary))
        // One without a UUID cannot be opened here, so the picker leaves it out.
        .filter(|summary| Uuid::parse_str(&summary.session_id).is_ok_and(|id| !open.contains(&id)))
        .collect();
    let [one] = running.as_slice() else {
        return (!running.is_empty()).then(|| {
            format!(
                "{} turns are still running. /sessions lists them.",
                running.len()
            )
        });
    };
    let turn = match one.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => format!("\"{title}\""),
        _ => "A turn".to_owned(),
    };
    let state = match one.awaiting {
        Some(_) => "waits for your answer",
        None => "is still running",
    };
    Some(format!("{turn} {state}. /sessions opens it."))
}

/// Whether a turn of the session runs in the daemon, a waiting one included.
pub(crate) fn turn_runs(summary: &SessionSummary) -> bool {
    summary.awaiting.is_some() || summary.last_outcome == Some(SessionOutcome::Running)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, awaiting: Option<&str>) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            title: Some(format!("{id} title")),
            created_at: "2026-11-24T01:00:00+00:00".into(),
            updated_at: "2026-11-24T02:00:00+00:00".into(),
            message_count: 4,
            last_outcome: None,
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: awaiting.map(str::to_owned),
            destructive_allowed: false,
        }
    }

    fn local(id: Uuid) -> SessionInfo {
        SessionInfo {
            id,
            title: String::new(),
            created_at: summary_time("2026-11-24T01:00:00+00:00"),
            updated_at: summary_time("2026-11-24T02:00:00+00:00"),
            compact_head: 0,
            token_usage: 0,
            message_count: 4,
            agent: "Build".into(),
            model: String::new(),
            last_telemetry: None,
            auto_compact_override: None,
            last_compaction: None,
            model_profile: None,
            model_id: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn only_a_conversation_without_a_local_session_is_the_daemons_alone() {
        let mine = Uuid::now_v7();
        let theirs = Uuid::now_v7();
        let daemon = [
            summary(&mine.to_string(), Some("write_file")),
            summary(&theirs.to_string(), Some("ask_human")),
            summary("koteli-cli-123", None),
        ];

        assert!(daemon_only(&[local(mine)], &daemon, theirs));
        assert!(!daemon_only(&[local(mine)], &daemon, mine));
        assert!(!daemon_only(&[local(mine)], &daemon, Uuid::now_v7()));
        assert_eq!(
            summary_time("not a time").to_rfc3339(),
            "1970-01-01T00:00:00+00:00"
        );
    }
}
