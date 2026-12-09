//! The daemon's conversations in this TUI's session picker (ADR-0015
//! Decision 8): listed beside local sessions, marked while a prompt waits,
//! and opened into a local session the first time.

use super::*;
use crate::daemon::ConversationEdit;
use crate::model::chat::daemon_list::daemon_only;
use crate::model::chat::stored::StoredConversation;

/// A rename or delete the daemon is applying before the TUI does.
pub(in crate::app) struct PendingDaemonEdit {
    id: Uuid,
    edit: ConversationEdit,
    rx: tokio::sync::oneshot::Receiver<Result<bool, String>>,
    _task: OwnedTask,
}

/// A `/permissions` read or revoke the daemon is answering.
pub(in crate::app) struct PendingPermissions {
    revoke: bool,
    rx: tokio::sync::oneshot::Receiver<Result<Option<bool>, String>>,
    _task: OwnedTask,
}

pub(in crate::app) struct PendingMemory {
    ask: crate::daemon::MemoryAsk,
    rx: tokio::sync::oneshot::Receiver<Result<crate::daemon::MemoryAnswer, String>>,
    _task: OwnedTask,
}

/// An `/mcp` listing in flight (I-096 S3).
pub(in crate::app) struct PendingMcp {
    rx: tokio::sync::oneshot::Receiver<Result<koteli_protocol::McpListResult, String>>,
    _task: OwnedTask,
}

/// The notices `/mcp`'s answer shows, one per line.
pub(crate) fn mcp_notices(answer: &Result<koteli_protocol::McpListResult, String>) -> Vec<String> {
    let listing = match answer {
        Ok(listing) => listing,
        Err(error) => return vec![format!("Cannot list the MCP servers: {error}")],
    };
    if listing.servers.is_empty() {
        return vec![
            "No MCP servers. Add one as [mcp_servers.<name>] in ~/.koteli/koteli.toml.".to_owned(),
        ];
    }
    let mut lines = vec!["MCP servers:".to_owned()];
    for server in &listing.servers {
        let mut line = format!("  {} ({}): {}", server.name, server.state, server.command);
        if let Some(reason) = &server.reason {
            line.push_str(&format!(" — {reason}"));
        }
        lines.push(line);
        for tool in &server.tools {
            let mut line = format!("    {}", tool.turn_name);
            if !tool.description.trim().is_empty() {
                line.push_str(&format!(" — {}", tool.description.trim()));
            }
            if tool.allowed {
                line.push_str(" (runs unconfirmed)");
            }
            lines.push(line);
        }
    }
    lines
}

/// A `/skills` listing in flight (I-095 S3).
pub(in crate::app) struct PendingSkills {
    rx: tokio::sync::oneshot::Receiver<Result<koteli_protocol::SkillsListResult, String>>,
    /// The line and the skill it runs, when the listing decides whether a
    /// `/<name>` line is a skill; none for `/skills`.
    run: Option<(String, String)>,
    _task: OwnedTask,
}

/// The notices `/skills`' answer shows, one per line; a skill whose name a
/// command has is marked as kept by the command.
pub(crate) fn skills_notices(
    answer: &Result<koteli_protocol::SkillsListResult, String>,
) -> Vec<String> {
    let listing = match answer {
        Ok(listing) => listing,
        Err(error) => return vec![format!("Cannot list the skills: {error}")],
    };
    if listing.skills.is_empty() && listing.skipped.is_empty() && listing.hidden.is_empty() {
        return vec![
            "No skills. Add a folder holding a SKILL.md to ~/.koteli/skills/, ~/.agents/skills/, \
             or the project's .agents/skills/."
                .to_owned(),
        ];
    }
    let mut lines = vec!["Skills (run one with /<name> <request>):".to_owned()];
    for skill in &listing.skills {
        let mut about = skill.scope.clone();
        if !skill.model_invocable {
            about.push_str(&format!(", only by /{}", skill.name));
        }
        let kept = if crate::model::chat::skill_line(&format!("/{}", skill.name)).is_none() {
            format!(" (the command /{} keeps the name)", skill.name)
        } else {
            String::new()
        };
        lines.push(format!(
            "  {} ({about}): {}{kept}",
            skill.name, skill.description
        ));
        lines.push(format!("    {}", skill.folder));
    }
    for skipped in &listing.skipped {
        lines.push(format!("Skipped {}: {}", skipped.path, skipped.reason));
    }
    for hidden in &listing.hidden {
        lines.push(format!(
            "Hidden: {} ({}) at {}, by {}",
            hidden.name, hidden.scope, hidden.folder, hidden.by
        ));
    }
    lines
}

/// The notices `/memory`'s answer shows, one per line, so each renders as a
/// row of its own.
pub(crate) fn memory_notices(
    ask: crate::daemon::MemoryAsk,
    answer: &Result<crate::daemon::MemoryAnswer, String>,
) -> Vec<String> {
    use crate::daemon::{MemoryAnswer, MemoryAsk};
    match (answer, ask) {
        (Ok(MemoryAnswer::Listed(items)), _) if items.is_empty() => vec![
            "Nothing taught yet: ask koteli to remember something, or edit ~/.koteli/MEMORY.md."
                .to_owned(),
        ],
        (Ok(MemoryAnswer::Listed(items)), _) => {
            std::iter::once("Taught memory (/memory remove <n> removes one):".to_owned())
                .chain(
                    items
                        .iter()
                        .map(|item| format!("{}. [{}] {}", item.number, item.scope, item.text)),
                )
                .collect()
        }
        (Ok(MemoryAnswer::Removed(removed)), _) => {
            vec![format!("Removed [{}] {}", removed.scope, removed.text)]
        }
        (Ok(MemoryAnswer::NoSuchItem(number)), _) => {
            vec![format!("There is no item {number}: /memory lists them.")]
        }
        (Err(error), MemoryAsk::List) => vec![format!("Cannot read the memory: {error}")],
        (Err(error), MemoryAsk::Remove(_)) => vec![format!("Not removed: {error}")],
    }
}

pub(in crate::app) struct PendingDaemonList {
    rx: tokio::sync::oneshot::Receiver<
        Result<Option<Vec<koteli_protocol::SessionSummary>>, String>,
    >,
    _task: OwnedTask,
}

pub(in crate::app) struct PendingDaemonOpen {
    id: Uuid,
    target: ChatOpenTarget,
    rx: tokio::sync::oneshot::Receiver<Result<Option<StoredConversation>, String>>,
    _task: OwnedTask,
}

impl App {
    /// What the session picker lists, as it draws it.
    pub(crate) fn session_catalog(&self) -> crate::app::SessionCatalogView {
        crate::app::SessionCatalogView::build(
            &self.session.store.sessions,
            &self.chat.daemon_conversations,
            self.session.store.current_id,
        )
    }

    /// Ask the daemon for its conversations; the picker shows them when the
    /// answer arrives.
    pub(super) fn refresh_daemon_conversations(&mut self) {
        if self.chat.pending_daemon_list.is_some() {
            return;
        }
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_daemon_conversations(endpoint).await);
        });
        self.chat.pending_daemon_list = Some(PendingDaemonList {
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Open a conversation only the daemon has: read it, keep it as a local
    /// session under its id, then open that session as any other.
    pub(super) fn open_daemon_conversation(&mut self, id: Uuid, target: ChatOpenTarget) -> bool {
        if !daemon_only(
            &self.session.store.sessions,
            &self.chat.daemon_conversations,
            id,
        ) {
            return false;
        }
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot open it: not connected to the daemon.");
            return true;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ =
                tx.send(crate::daemon::read_stored_conversation(endpoint, id.to_string()).await);
        });
        self.chat.pending_daemon_open = Some(PendingDaemonOpen {
            id,
            target,
            rx,
            _task: OwnedTask::new(task),
        });
        self.notify_focused_chat("Opening the session from the daemon…");
        true
    }

    /// Send `edit` of `id` to the daemon; `false` when the caller applies it
    /// locally now, as no daemon keeps a copy this TUI could reach.
    ///
    /// WHY refuse a listed conversation while disconnected: changing only the
    /// local copy is the fault this replaces — the daemon's would come back
    /// (deleted) or keep its old title (renamed).
    pub(super) fn send_daemon_edit(&mut self, id: Uuid, edit: ConversationEdit) -> bool {
        let listed = self
            .chat
            .daemon_conversations
            .iter()
            .any(|summary| Uuid::parse_str(&summary.session_id).ok() == Some(id));
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            if listed {
                self.notify_focused_chat("Cannot change it: not connected to the daemon.");
            }
            return listed;
        };
        if self.chat.pending_daemon_edit.is_some() {
            self.notify_focused_chat("Wait for the last change to finish.");
            return true;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = edit.clone();
        let task = tokio::spawn(async move {
            let _ = tx.send(
                crate::daemon::edit_daemon_conversation(endpoint, id.to_string(), sent).await,
            );
        });
        self.chat.pending_daemon_edit = Some(PendingDaemonEdit {
            id,
            edit,
            rx,
            _task: OwnedTask::new(task),
        });
        true
    }

    /// Apply a rename or delete the daemon answered.
    fn poll_daemon_edit(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_daemon_edit
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        let Some(pending) = self.chat.pending_daemon_edit.take() else {
            return false;
        };
        match (answer, pending.edit) {
            (Ok(Ok(_)), ConversationEdit::Delete) => self.finish_session_delete(pending.id),
            (Ok(Ok(_)), ConversationEdit::Rename(title)) => {
                self.finish_session_rename(pending.id, &title);
            }
            (Ok(Err(error)), ConversationEdit::Delete) => {
                self.notify_focused_chat(format!("Cannot delete it: {error}"));
            }
            (Ok(Err(error)), ConversationEdit::Rename(_)) => {
                self.notify_focused_chat(format!("Cannot rename it: {error}"));
            }
            // WHY nothing: the task ended without answering (the TUI is
            // shutting down); the conversation stays as it was.
            (Err(_), _) => {}
        }
        true
    }

    /// Ask the daemon whether session `id` runs destructive tools unasked,
    /// revoking that first when `revoke` (`/permissions [reset]`).
    pub(crate) fn request_session_permissions(&mut self, id: Uuid, revoke: bool) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot read it: not connected to the daemon.");
            return;
        };
        if self.chat.pending_permissions.is_some() {
            self.notify_focused_chat("Wait for the last /permissions to finish.");
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ =
                tx.send(crate::daemon::session_permissions(endpoint, id.to_string(), revoke).await);
        });
        self.chat.pending_permissions = Some(PendingPermissions {
            revoke,
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Ask the daemon what `/memory` named (I-093 S3).
    pub(crate) fn request_memory(&mut self, ask: crate::daemon::MemoryAsk) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot read it: not connected to the daemon.");
            return;
        };
        if self.chat.pending_memory.is_some() {
            self.notify_focused_chat("Wait for the last /memory to finish.");
            return;
        }
        let shown = self.chat.memory_shown.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::taught_memory(endpoint, ask, shown).await);
        });
        self.chat.pending_memory = Some(PendingMemory {
            ask,
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Tell the user what the daemon answered to `/memory`.
    fn poll_memory(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_memory
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        let Some(pending) = self.chat.pending_memory.take() else {
            return false;
        };
        let Ok(answer) = answer else {
            return true;
        };
        // WHY forget after a removal: it renumbers the items after it.
        self.chat.memory_shown = match &answer {
            Ok(crate::daemon::MemoryAnswer::Listed(items)) => items.clone(),
            _ => Vec::new(),
        };
        let notices = memory_notices(pending.ask, &answer);
        if let Some(chat) = self.chat_model_mut() {
            for notice in notices {
                chat.notify_info(notice);
            }
        }
        true
    }

    /// Tell the user what the daemon answered to `/permissions`.
    fn poll_permissions(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_permissions
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        let Some(pending) = self.chat.pending_permissions.take() else {
            return false;
        };
        let Ok(answer) = answer else {
            return true;
        };
        let message = match (answer, pending.revoke) {
            (Ok(Some(true)), _) => "This session runs destructive tools without asking \
                 (allowed for this session). /permissions reset asks again."
                .to_owned(),
            (Ok(_), true) => {
                "Revoked: this session asks again before each destructive tool.".to_owned()
            }
            (Ok(_), false) => "This session asks before each destructive tool.".to_owned(),
            (Err(error), _) => format!("Cannot read this session's permissions: {error}"),
        };
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_info(message);
        }
        true
    }

    /// Ask the daemon for the MCP servers `/mcp` lists (I-096 S3).
    pub(crate) fn request_mcp(&mut self) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot list them: not connected to the daemon.");
            return;
        };
        if self.chat.pending_mcp.is_some() {
            self.notify_focused_chat("Wait for the last /mcp to finish.");
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_mcp(endpoint).await);
        });
        self.chat.pending_mcp = Some(PendingMcp {
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Show what the daemon answered to `/mcp`.
    fn poll_mcp(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_mcp
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        self.chat.pending_mcp = None;
        let Ok(answer) = answer else {
            return true;
        };
        let notices = mcp_notices(&answer);
        if let Some(chat) = self.chat_model_mut() {
            for notice in notices {
                chat.notify_info(notice);
            }
        }
        true
    }

    /// Ask the daemon for the skills: for `/skills` to list them, or with
    /// `run` to run the line's skill if it is one (I-095 S3).
    pub(crate) fn request_skills(&mut self, run: Option<(String, String)>) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot list them: not connected to the daemon.");
            return;
        };
        if self.chat.pending_skills.is_some() {
            self.notify_focused_chat("Wait for the last /skills to finish.");
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_skills(endpoint).await);
        });
        self.chat.pending_skills = Some(PendingSkills {
            rx,
            run,
            _task: OwnedTask::new(task),
        });
    }

    /// Run `line` by its skill if the daemon has it; otherwise the line is
    /// an unknown command, as before skills.
    ///
    /// WHY ask first: a typo is answered as one, not sent as a turn the
    /// daemon refuses.
    pub(crate) fn skill_run_answered(
        &mut self,
        (line, skill): (String, String),
        answer: &Result<koteli_protocol::SkillsListResult, String>,
    ) {
        let notice = match answer {
            Ok(listing) if listing.skills.iter().any(|found| found.name == skill) => {
                if self.chat_model().is_some_and(|chat| chat.agent_busy) {
                    Some("Wait for the turn to finish to run a skill.".to_owned())
                } else {
                    let turn = self.prepare_chat_turn(line, &[]).with_skill(skill);
                    self.send_prepared_chat_turn(turn);
                    None
                }
            }
            Ok(_) => Some(format!("Unknown command: {line}. Try /help.")),
            Err(error) => Some(format!("Cannot run a skill: {error}")),
        };
        if let (Some(notice), Some(chat)) = (notice, self.chat_model_mut()) {
            chat.notify_warn(notice);
        }
    }

    /// Show what the daemon answered to `/skills`.
    fn poll_skills(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_skills
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        let Some(pending) = self.chat.pending_skills.take() else {
            return false;
        };
        let Ok(answer) = answer else {
            return true;
        };
        if let Some(run) = pending.run {
            self.skill_run_answered(run, &answer);
            return true;
        }
        let notices = skills_notices(&answer);
        if let Some(chat) = self.chat_model_mut() {
            for notice in notices {
                chat.notify_info(notice);
            }
        }
        true
    }

    pub(crate) fn poll_daemon_conversations(&mut self) -> bool {
        let mut changed = self.poll_daemon_edit();
        changed |= self.poll_permissions();
        changed |= self.poll_memory();
        changed |= self.poll_skills();
        changed |= self.poll_mcp();
        if let Some(pending) = self.chat.pending_daemon_list.as_mut() {
            match pending.rx.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.chat.pending_daemon_list = None;
                }
                Ok(result) => {
                    self.chat.pending_daemon_list = None;
                    match result {
                        Ok(Some(listed)) => {
                            self.chat.daemon_conversations = listed;
                            changed = true;
                        }
                        // An older daemon keeps none: the picker shows local
                        // sessions, as before.
                        Ok(None) => self.chat.daemon_conversations.clear(),
                        Err(error) => {
                            tracing::warn!(%error, "could not list the daemon's sessions");
                        }
                    }
                }
            }
        }
        let opened = match self
            .chat
            .pending_daemon_open
            .as_mut()
            .map(|p| p.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return changed,
            Some(result) => result,
        };
        let Some(pending) = self.chat.pending_daemon_open.take() else {
            return changed;
        };
        match opened {
            Ok(Ok(Some(stored))) => {
                self.adopt_daemon_conversation(pending.id, pending.target, stored)
            }
            Ok(Ok(None)) => self.notify_focused_chat("The daemon no longer keeps that session."),
            Ok(Err(error)) => self.notify_focused_chat(format!("Cannot open it: {error}")),
            Err(_) => {}
        }
        true
    }

    /// Keep `stored` as the local session `id`, then open it.
    ///
    /// WHY a local session: the TUI's tabs, footers, and retry staging are
    /// built on one; the next turn finds the daemon's copy the same and
    /// sends only what is new (I-045 S4a).
    fn adopt_daemon_conversation(
        &mut self,
        id: Uuid,
        target: ChatOpenTarget,
        stored: StoredConversation,
    ) {
        let mode = stored.unattended;
        let title = self
            .chat
            .daemon_conversations
            .iter()
            .find(|summary| Uuid::parse_str(&summary.session_id).ok() == Some(id))
            .and_then(|summary| summary.title.clone())
            .unwrap_or_default();
        let agent = self
            .chat_model()
            .map(|chat| chat.current_agent.name().to_string())
            .unwrap_or_else(|| "Build".into());
        let model = self
            .chat_model()
            .map(|chat| chat.model_name.clone())
            .unwrap_or_default();
        let created = self
            .session
            .store
            .try_create_session_with_id(id, &agent, &model, &title)
            .and_then(|_| {
                let (_, error) =
                    self.session
                        .store
                        .append_chat_messages(id, stored.messages, &agent, &model, 0);
                error.map_or(Ok(()), Err)
            });
        if let Err(error) = created {
            self.notify_focused_chat(format!("Saving the session failed: {error}"));
            return;
        }
        match target {
            ChatOpenTarget::FocusedPane => self.switch_chat_session(id),
            ChatOpenTarget::SplitPane => self.switch_chat_session_in_split(id),
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.unattended = mode;
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame as transport;
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    /// What the catalog test reads: the catalog as the picker builds it.
    fn catalog(
        local: &[crate::session::SessionInfo],
        daemon: &[koteli_protocol::SessionSummary],
        current: Option<Uuid>,
    ) -> crate::app::SessionCatalogView {
        crate::app::SessionCatalogView::build(local, daemon, current)
    }

    /// The picker finds a session by any field it shows, and lists the
    /// matches newest first.
    #[test]
    fn the_picker_filters_by_visible_fields() {
        use chrono::TimeZone;

        let alpha_id = Uuid::parse_str("01890abc-def0-7000-8000-000000000001").unwrap();
        let beta_id = Uuid::parse_str("02890abc-def0-7000-8000-000000000002").unwrap();
        let item =
            |id, title: &str, agent: &str, model: &str, updated_at| crate::app::SessionListItem {
                id,
                title: title.into(),
                updated_at,
                token_usage: 0,
                message_count: 0,
                agent: agent.into(),
                model: model.into(),
                awaiting: None,
            };
        let catalog = crate::app::SessionCatalogView {
            sessions: vec![
                item(
                    beta_id,
                    "Review Beta",
                    "Ask",
                    "gpt-beta",
                    chrono::Utc.with_ymd_and_hms(2026, 7, 3, 8, 0, 0).unwrap(),
                ),
                item(
                    alpha_id,
                    "Deploy Alpha",
                    "Build",
                    "gpt-alpha",
                    chrono::Utc.with_ymd_and_hms(2026, 7, 4, 12, 30, 0).unwrap(),
                ),
            ],
            current_id: None,
        };
        let alpha_shown_time = catalog.find(alpha_id).unwrap().updated_label();

        for query in [
            "deploy",
            " DEPLOY ",
            "01890abc-def0-7000-8000-000000000001",
            "01890abc",
            "build",
            "gpt-alpha",
            alpha_shown_time.as_str(),
        ] {
            assert_eq!(catalog.filtered_ids(query), vec![alpha_id], "{query:?}");
        }
        assert_eq!(catalog.filtered_ids(""), vec![alpha_id, beta_id]);
        assert_eq!(catalog.filtered_ids("untitled"), Vec::<Uuid>::new());
    }

    /// The picker lists local sessions first, then each conversation only
    /// the daemon has, each with the prompt it waits on.
    #[test]
    fn the_session_catalog_lists_local_then_daemon_only_conversations() {
        let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().to_utc();
        let session = |title: &str, tokens: u64| crate::session::SessionInfo {
            id: Uuid::now_v7(),
            title: title.into(),
            created_at: at("2026-11-20T01:00:00Z"),
            updated_at: at("2026-11-20T02:00:00Z"),
            compact_head: 0,
            token_usage: tokens,
            message_count: 2,
            agent: "Build".into(),
            model: "m".into(),
            last_telemetry: Some(Default::default()),
            auto_compact_override: None,
            last_compaction: None,
            model_profile: None,
            model_id: None,
            reasoning_effort: None,
        };
        let (mine, quiet) = (session("mine", 5), session("quiet", 0));
        let (theirs, untitled) = (Uuid::now_v7(), Uuid::now_v7());
        let daemon_summary = |id: String, title: Option<&str>, at: &str, awaiting: Option<&str>| {
            koteli_protocol::SessionSummary {
                session_id: id,
                title: title.map(str::to_owned),
                created_at: at.into(),
                updated_at: at.into(),
                message_count: 4,
                last_outcome: None,
                retry_available: false,
                unattended: None,
                size_bytes: 0,
                awaiting: awaiting.map(str::to_owned),
                destructive_allowed: false,
            }
        };
        let daemon = [
            daemon_summary(
                mine.id.to_string(),
                Some("the daemon's"),
                "2026-11-24T02:00:00Z",
                Some("write_file"),
            ),
            daemon_summary(
                theirs.to_string(),
                Some("theirs"),
                "2026-11-24T03:00:00+00:00",
                Some("ask_human"),
            ),
            daemon_summary(
                "koteli-cli-123".into(),
                Some("not a uuid"),
                "2026-11-24T04:00:00Z",
                None,
            ),
            daemon_summary(untitled.to_string(), None, "not a time", None),
        ];

        let built = catalog(&[mine.clone(), quiet.clone()], &daemon, Some(quiet.id));

        let rows: Vec<_> = built
            .sessions
            .iter()
            .map(|item| {
                (
                    item.id,
                    item.title.as_str(),
                    item.updated_at.to_rfc3339(),
                    item.token_usage,
                    item.message_count,
                    item.agent.as_str(),
                    item.model.as_str(),
                    item.awaiting.as_deref(),
                )
            })
            .collect();
        let local_at = "2026-11-20T02:00:00+00:00".to_string();
        assert_eq!(
            rows,
            [
                (
                    mine.id,
                    "mine",
                    local_at.clone(),
                    5,
                    2,
                    "Build",
                    "m",
                    Some("write_file")
                ),
                (quiet.id, "quiet", local_at, 0, 2, "Build", "m", None),
                (
                    theirs,
                    "theirs",
                    "2026-11-24T03:00:00+00:00".into(),
                    0,
                    4,
                    "daemon",
                    "",
                    Some("ask_human")
                ),
                (
                    untitled,
                    "",
                    "1970-01-01T00:00:00+00:00".into(),
                    0,
                    4,
                    "daemon",
                    "",
                    None
                ),
            ]
        );
        assert_eq!(built.current_id, Some(quiet.id));
    }

    fn summary(id: Uuid) -> koteli_protocol::SessionSummary {
        koteli_protocol::SessionSummary {
            session_id: id.to_string(),
            title: Some("started in koteli-cli".into()),
            created_at: String::new(),
            updated_at: String::new(),
            message_count: 2,
            last_outcome: Some(koteli_protocol::SessionOutcome::Completed),
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: Some("ask_human".into()),
            destructive_allowed: false,
        }
    }

    /// A fake daemon answering every request on one connection: the list,
    /// and the conversation it keeps.
    async fn serve(listener: TcpListener, id: Uuid) {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, id));
        }
    }

    async fn answer(mut stream: TcpStream, id: Uuid) {
        loop {
            let Ok(Some(frame)) = transport::recv_frame(&mut stream).await else {
                return;
            };
            let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
            let answer = if request.method == RpcMethod::DaemonStatus.as_str() {
                serde_json::json!({"running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0})
            } else if request.method == RpcMethod::ConversationList.as_str() {
                serde_json::json!({"conversations": [summary(id)]})
            } else {
                assert_eq!(request.method, RpcMethod::ConversationGet.as_str());
                serde_json::to_value(koteli_protocol::SessionMessagesResult {
                    summary: summary(id),
                    messages: vec![
                        koteli_protocol::ChatMessage::user("first"),
                        koteli_protocol::ChatMessage::assistant("one"),
                    ],
                    offset: 0,
                    failed_turn: None,
                })
                .unwrap()
            };
            transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                .await
                .unwrap();
        }
    }

    async fn settle(app: &mut App) {
        for _ in 0..500 {
            if app.chat.pending_daemon_list.is_none() && app.chat.pending_daemon_open.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            app.poll_daemon_conversations();
        }
        panic!("the daemon's answer never arrived");
    }

    /// The picker lists a conversation another client started, and opening
    /// it keeps it as a local session under its id (ADR-0015, I-046 S1).
    #[tokio::test]
    async fn a_conversation_another_client_started_is_listed_and_opened() {
        let root = std::env::temp_dir().join(format!("koteli-daemon-list-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let id = Uuid::now_v7();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let server = tokio::spawn(serve(listener, id));

        app.show_chat_session_picker(false);
        assert!(
            app.chat.pending_daemon_list.is_some(),
            "opening the picker asks the daemon"
        );
        settle(&mut app).await;

        let catalog = app.session_catalog();
        assert!(catalog.find(id).is_some());
        let listed = catalog.sessions.iter().find(|session| session.id == id);
        assert_eq!(
            listed.and_then(|session| session.awaiting.as_deref()),
            Some("ask_human")
        );

        app.switch_chat_session(id);
        assert!(
            app.chat.pending_daemon_open.is_some(),
            "read from the daemon first"
        );
        settle(&mut app).await;

        let kept = SessionStore::new(&root).load_messages(id);
        assert_eq!(kept.len(), 2, "kept locally under its id");
        assert_eq!(kept[0].message.content, "first");
        let focused = app.chat.workspace.as_ref().unwrap().focused_tab().unwrap();
        assert_eq!(focused.session_id, Some(id));
        assert_eq!(focused.chat.messages.len(), 2);
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    type Seen = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

    /// A fake daemon that records each rename and delete it is sent and
    /// applies it, or refuses every one with `refusal`.
    async fn serve_edits(
        listener: TcpListener,
        refusal: Option<koteli_protocol::ProtocolErrorCode>,
        seen: Seen,
    ) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                    let response = if request.method == RpcMethod::DaemonStatus.as_str() {
                        ResponseEnvelope::ok(
                            request.id,
                            serde_json::json!({"running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0}),
                        )
                    } else {
                        seen.lock()
                            .unwrap()
                            .push((request.method.clone(), request.params.clone()));
                        match refusal {
                            Some(code) => ResponseEnvelope::coded_err(
                                request.id,
                                code,
                                "a turn is running in it",
                            ),
                            None if request.method == RpcMethod::ConversationDelete.as_str() => {
                                ResponseEnvelope::ok(
                                    request.id,
                                    serde_json::json!({"deleted": true}),
                                )
                            }
                            None => {
                                let id = request.params["conversation_id"].as_str().unwrap();
                                let mut renamed = summary(Uuid::parse_str(id).unwrap());
                                renamed.title = request.params["title"].as_str().map(str::to_owned);
                                ResponseEnvelope::ok(
                                    request.id,
                                    serde_json::to_value(renamed).unwrap(),
                                )
                            }
                        }
                    };
                    transport::send_frame(&mut stream, &response).await.unwrap();
                }
            });
        }
    }

    /// An app whose picker lists `id` as a conversation only the daemon has,
    /// connected to a fake daemon that applies edits or refuses them.
    async fn editing_app(
        refusal: Option<koteli_protocol::ProtocolErrorCode>,
    ) -> (
        App,
        Uuid,
        Seen,
        tokio::task::JoinHandle<()>,
        std::path::PathBuf,
    ) {
        let root = std::env::temp_dir().join(format!("koteli-daemon-edit-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let id = Uuid::now_v7();
        app.chat.daemon_conversations = vec![summary(id)];
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let seen = Seen::default();
        let server = tokio::spawn(serve_edits(listener, refusal, seen.clone()));
        (app, id, seen, server, root)
    }

    async fn settle_edit(app: &mut App) {
        for _ in 0..500 {
            if app.chat.pending_daemon_edit.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            app.poll_daemon_conversations();
        }
        panic!("the daemon's answer never arrived");
    }

    fn listed(app: &App, id: Uuid) -> Option<String> {
        app.session_catalog()
            .find(id)
            .map(|session| session.title.clone())
    }

    fn notified(app: &App, text: &str) -> bool {
        app.chat_model()
            .is_some_and(|chat| chat.notifications.iter().any(|n| n.text.contains(text)))
    }

    fn sent(seen: &Seen) -> Vec<(String, serde_json::Value)> {
        seen.lock().unwrap().clone()
    }

    /// Deleting a conversation only the daemon has deletes it there, so it
    /// leaves the picker instead of failing as "no longer exists".
    #[tokio::test]
    async fn a_conversation_only_the_daemon_has_is_deleted_there() {
        let (mut app, id, seen, server, root) = editing_app(None).await;

        app.delete_chat_session(id);
        assert!(app.chat.pending_daemon_edit.is_some(), "sent to the daemon");
        settle_edit(&mut app).await;

        assert_eq!(
            sent(&seen),
            vec![(
                RpcMethod::ConversationDelete.as_str().to_owned(),
                serde_json::json!({"conversation_id": id.to_string()})
            )]
        );
        assert_eq!(listed(&app, id), None, "gone from the picker");
        assert!(!notified(&app, "no longer exists"));
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A delete the daemon refuses (a turn runs in it) keeps the
    /// conversation, here and there, and says why.
    #[tokio::test]
    async fn a_delete_the_daemon_refuses_keeps_the_conversation() {
        let (mut app, id, seen, server, root) =
            editing_app(Some(koteli_protocol::ProtocolErrorCode::Conflict)).await;

        app.delete_chat_session(id);
        settle_edit(&mut app).await;

        assert_eq!(sent(&seen).len(), 1);
        assert!(listed(&app, id).is_some(), "still listed");
        assert!(notified(&app, "Cannot delete it"), "the reason is shown");
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Deleting a session this TUI also keeps deletes the daemon's copy
    /// first, so the next listing does not bring it back.
    #[tokio::test]
    async fn deleting_a_local_session_deletes_the_daemons_copy_too() {
        let (mut app, id, seen, server, root) = editing_app(None).await;
        app.session
            .store
            .try_create_session_with_id(id, "Build", "mock", "kept here too")
            .unwrap();

        app.delete_chat_session(id);
        settle_edit(&mut app).await;

        assert_eq!(sent(&seen).len(), 1, "the daemon was asked");
        assert!(SessionStore::new(&root).sessions.iter().all(|s| s.id != id));
        assert_eq!(listed(&app, id), None);
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Without a daemon, a conversation it listed is not deleted only here,
    /// where the daemon's copy would come back.
    #[tokio::test]
    async fn a_listed_conversation_is_not_deleted_while_disconnected() {
        let (mut app, id, seen, server, root) = editing_app(None).await;
        app.session
            .store
            .try_create_session_with_id(id, "Build", "mock", "kept here too")
            .unwrap();
        app.connection.chat_daemon_endpoint.replace(None);

        app.delete_chat_session(id);

        assert!(app.chat.pending_daemon_edit.is_none());
        assert!(sent(&seen).is_empty());
        assert!(SessionStore::new(&root).sessions.iter().any(|s| s.id == id));
        assert!(notified(&app, "not connected"));
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Renaming a conversation only the daemon has renames it there and
    /// shows the new title.
    #[tokio::test]
    async fn a_conversation_only_the_daemon_has_is_renamed_there() {
        let (mut app, id, seen, server, root) = editing_app(None).await;

        app.rename_chat_session(id, "  From   the TUI ");
        settle_edit(&mut app).await;

        assert_eq!(
            sent(&seen),
            vec![(
                RpcMethod::ConversationRename.as_str().to_owned(),
                serde_json::json!({"conversation_id": id.to_string(), "title": "From the TUI"})
            )]
        );
        assert_eq!(listed(&app, id).as_deref(), Some("From the TUI"));
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A rename the daemon refuses keeps the old title and says why.
    #[tokio::test]
    async fn a_rename_the_daemon_refuses_keeps_the_old_title() {
        let (mut app, id, _seen, server, root) =
            editing_app(Some(koteli_protocol::ProtocolErrorCode::Conflict)).await;

        app.rename_chat_session(id, "Never");
        settle_edit(&mut app).await;

        assert_eq!(listed(&app, id).as_deref(), Some("started in koteli-cli"));
        assert!(notified(&app, "Cannot rename it"));
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// An older daemon without the methods: the local session is renamed,
    /// as before.
    #[tokio::test]
    async fn an_older_daemon_leaves_the_rename_to_the_local_session() {
        let (mut app, id, seen, server, root) =
            editing_app(Some(koteli_protocol::ProtocolErrorCode::MethodNotFound)).await;
        app.chat.daemon_conversations.clear();
        app.session
            .store
            .try_create_session_with_id(id, "Build", "mock", "old")
            .unwrap();

        app.rename_chat_session(id, "Local only");
        settle_edit(&mut app).await;

        assert_eq!(sent(&seen).len(), 1, "the daemon was asked first");
        let kept = SessionStore::new(&root);
        assert_eq!(
            kept.sessions
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.title.as_str()),
            Some("Local only")
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }
}
