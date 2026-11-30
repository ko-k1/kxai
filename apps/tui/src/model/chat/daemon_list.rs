//! The daemon's conversations in the session picker (ADR-0015 Decision 8).
//!
//! WHY merged here: the picker's view and its keys filter one list, so the
//! daemon's conversations join it once, the same way for both.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use koteli_protocol::ConversationSummary;
use uuid::Uuid;

use crate::session::SessionInfo;

/// What the picker shows for a conversation only the daemon has.
pub(crate) const DAEMON_AGENT: &str = "daemon";

/// The local sessions, and each daemon conversation this TUI has no session
/// for, as one list.
///
/// A conversation whose id is not a UUID cannot name a local session, so it
/// is left out; the daemon's own list still has it.
pub(crate) fn merge_daemon_conversations(
    local: &[SessionInfo],
    daemon: &[ConversationSummary],
) -> Vec<SessionInfo> {
    let mut merged = local.to_vec();
    for summary in daemon {
        let Ok(id) = Uuid::parse_str(&summary.conversation_id) else {
            continue;
        };
        if local.iter().any(|session| session.id == id) {
            continue;
        }
        let parse = |at: &str| {
            DateTime::parse_from_rfc3339(at)
                .map(|at| at.with_timezone(&Utc))
                .unwrap_or_default()
        };
        merged.push(SessionInfo {
            id,
            title: summary.title.clone().unwrap_or_default(),
            created_at: parse(&summary.created_at),
            updated_at: parse(&summary.updated_at),
            compact_head: 0,
            token_usage: 0,
            message_count: usize::try_from(summary.message_count).unwrap_or(usize::MAX),
            agent: DAEMON_AGENT.into(),
            model: String::new(),
            last_telemetry: None,
            auto_compact_override: None,
            last_compaction: None,
            model_profile: None,
            reasoning_effort: None,
        });
    }
    merged
}

/// The prompt each daemon conversation waits on, by id.
pub(crate) fn awaiting_by_id(daemon: &[ConversationSummary]) -> HashMap<Uuid, String> {
    daemon
        .iter()
        .filter_map(|summary| {
            let id = Uuid::parse_str(&summary.conversation_id).ok()?;
            Some((id, summary.awaiting.clone()?))
        })
        .collect()
}

/// Whether `id` is a conversation only the daemon has.
pub(crate) fn daemon_only(local: &[SessionInfo], daemon: &[ConversationSummary], id: Uuid) -> bool {
    !local.iter().any(|session| session.id == id)
        && daemon
            .iter()
            .any(|summary| Uuid::parse_str(&summary.conversation_id).ok() == Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, awaiting: Option<&str>) -> ConversationSummary {
        ConversationSummary {
            conversation_id: id.into(),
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
        let mut info = merge_daemon_conversations(&[], &[summary(&id.to_string(), None)]).remove(0);
        info.agent = "Build".into();
        info
    }

    #[test]
    fn a_conversation_only_the_daemon_has_joins_the_list_once() {
        let mine = Uuid::now_v7();
        let theirs = Uuid::now_v7();
        let daemon = [
            summary(&mine.to_string(), Some("write_file")),
            summary(&theirs.to_string(), Some("ask_human")),
            summary("koteli-cli-123", None),
        ];

        let merged = merge_daemon_conversations(&[local(mine)], &daemon);

        assert_eq!(
            merged.len(),
            2,
            "the shared one once, the non-UUID left out"
        );
        assert_eq!(merged[0].agent, "Build", "the local session stays as it is");
        let only = &merged[1];
        assert_eq!(only.id, theirs);
        assert_eq!(only.agent, DAEMON_AGENT);
        assert_eq!(only.title, format!("{theirs} title"));
        assert_eq!(only.message_count, 4);
        assert_eq!(only.updated_at.to_rfc3339(), "2026-11-24T02:00:00+00:00");
        assert!(daemon_only(&[local(mine)], &daemon, theirs));
        assert!(!daemon_only(&[local(mine)], &daemon, mine));

        let awaiting = awaiting_by_id(&daemon);
        assert_eq!(awaiting.get(&mine).map(String::as_str), Some("write_file"));
        assert_eq!(awaiting.get(&theirs).map(String::as_str), Some("ask_human"));
        assert_eq!(awaiting.len(), 2);
    }
}
