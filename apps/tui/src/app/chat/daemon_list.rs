//! The daemon's conversations in this TUI's session picker (ADR-0015
//! Decision 8): listed beside local sessions, marked while a prompt waits,
//! and opened into a local session the first time.

use super::*;
use crate::daemon::ConversationEdit;
use crate::model::chat::daemon_list::{daemon_only, running_notice};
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

/// A `/fork` the daemon is making (I-094 S2).
pub(in crate::app) struct PendingFork {
    /// The request to send in the copy once it opens.
    prompt: Option<String>,
    /// A turn ran in the source when it was forked: the copy holds the
    /// conversation before that turn.
    during_turn: bool,
    rx: tokio::sync::oneshot::Receiver<Result<crate::daemon::Forked, String>>,
    _task: OwnedTask,
}

/// A `/btw` the daemon is answering for a tab (I-094 S3).
pub(in crate::app) struct PendingSide {
    /// The answer's text as it is made.
    ///
    /// WHY bounded: the TUI's rules forbid unbounded chat channels; a full
    /// one holds the daemon's stream back until the next poll drains it.
    answer: tokio::sync::mpsc::Receiver<String>,
    rx: tokio::sync::oneshot::Receiver<Result<String, String>>,
    _task: OwnedTask,
}

/// The longest title a fork's request gives it, in characters, as the
/// daemon derives a session's title from its first message.
const FORK_TITLE_CHARS: usize = 80;

/// The copy's title from the request sent in it: its first line, cut as a
/// derived session title is.
pub(crate) fn fork_title(request: &str) -> String {
    let line = request.trim().lines().next().unwrap_or_default().trim();
    let mut title: String = line.chars().take(FORK_TITLE_CHARS).collect();
    if line.chars().count() > FORK_TITLE_CHARS {
        title.push('…');
    }
    title
}

/// An `/mcp` request in flight (I-096 S3, I-097 S2).
pub(in crate::app) struct PendingMcp {
    rx: tokio::sync::oneshot::Receiver<McpAnswer>,
    _task: OwnedTask,
}

/// What the daemon answered to an `/mcp` request.
pub(crate) enum McpAnswer {
    /// `/mcp`: the servers.
    Listing(Result<koteli_protocol::McpListResult, String>),
    /// A session's first turn: the servers, for the line naming those that
    /// wait for approval (ADR-0023 decision 5).
    FirstTurn(Result<koteli_protocol::McpListResult, String>),
    /// `/mcp approve` or `/mcp revoke`, and the server's name.
    Approval(String, Result<koteli_protocol::McpApprovalResult, String>),
}

/// A `/plugins` listing in flight (I-097 S3).
pub(in crate::app) struct PendingPlugins {
    rx: tokio::sync::oneshot::Receiver<Result<koteli_protocol::ExtensionListResult, String>>,
    _task: OwnedTask,
}

/// The notice `/plugins` shows: each extension with its state, skills,
/// servers, and the parts not loaded, in one notice of several lines.
///
/// WHY one brief notice: the notice pane keeps four notices of at most
/// eight rows, newest on top, so a notice a line would lose the listing's
/// head and read upside down, and a server's whole command line would fill
/// it; `koteli-cli extension list` prints the command lines.
pub(crate) fn plugins_notices(
    answer: &Result<koteli_protocol::ExtensionListResult, String>,
) -> Vec<String> {
    let listing = match answer {
        Ok(listing) => listing,
        Err(error) => return vec![format!("Cannot list the extensions: {error}")],
    };
    if listing.extensions.is_empty() && listing.error.is_none() {
        return listing.lines();
    }
    let mut lines =
        vec!["Extensions (koteli-cli extension list shows their command lines):".to_owned()];
    for extension in &listing.extensions {
        let mut head = extension.name.clone();
        if let Some(version) = &extension.version {
            head.push_str(&format!(" {version}"));
        }
        head.push_str(&format!(" ({})", extension.state));
        lines.push(head);
        if let Some(reason) = &extension.reason {
            lines.push(format!("  {reason}"));
        }
        let names = |names: Vec<String>| names.join(", ");
        if !extension.skills.is_empty() {
            lines.push(format!(
                "  skills: {}",
                names(
                    extension
                        .skills
                        .iter()
                        .map(|skill| skill.name.clone())
                        .collect()
                )
            ));
        }
        if !extension.servers.is_empty() {
            lines.push(format!(
                "  servers: {}",
                names(
                    extension
                        .servers
                        .iter()
                        .map(|server| format!("{} ({})", server.name, server.state))
                        .collect()
                )
            ));
        }
        if !extension.not_loaded.is_empty() {
            lines.push(format!("  not loaded: {}", extension.not_loaded.join(", ")));
        }
    }
    if let Some(error) = &listing.error {
        lines.push(format!("not read: {error}"));
    }
    vec![lines.join("\n")]
}

/// How `/mcp` is typed, for a line it cannot read.
pub(crate) const MCP_USAGE: &str = "Usage: /mcp lists the servers; /mcp approve <name> runs a project's server; /mcp revoke <name> stops it.";

/// The notices an `/mcp` answer shows, one per line.
pub(crate) fn mcp_answer_notices(answer: &McpAnswer) -> Vec<String> {
    match answer {
        McpAnswer::Listing(listing) => mcp_notices(listing),
        // WHY nothing on an error: the line is a hint.
        McpAnswer::FirstTurn(listing) => listing
            .as_ref()
            .ok()
            .and_then(first_turn_notice)
            .into_iter()
            .collect(),
        McpAnswer::Approval(_, Ok(result)) => vec![approval_notice(result)],
        McpAnswer::Approval(name, Err(error)) => vec![format!("{name} was not changed: {error}")],
    }
}

/// The line a session's first turn shows when the project has servers
/// waiting for approval.
pub(crate) fn first_turn_notice(listing: &koteli_protocol::McpListResult) -> Option<String> {
    let names: Vec<&str> = listing
        .servers
        .iter()
        .filter(|server| is_project(server) && server.state == "pending")
        .map(|server| server.name.as_str())
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "This project's .mcp.json has servers waiting for your approval: {}. \
             /mcp shows their command lines.",
            names.join(", ")
        )
    })
}

/// What approving or revoking did, in one line.
pub(crate) fn approval_notice(result: &koteli_protocol::McpApprovalResult) -> String {
    let name = &result.name;
    match (result.approved, result.changed) {
        (true, true) => {
            format!("Approved {name}: its tools reach the next turn, and each call is confirmed.")
        }
        (true, false) => format!("{name} was approved already."),
        (false, true) => format!("Revoked {name}: it is stopped, and waits for approval again."),
        (false, false) => format!("{name} had no approval."),
    }
}

fn is_project(server: &koteli_protocol::McpServerSummary) -> bool {
    server.source.as_deref() == Some(koteli_protocol::MCP_SOURCE_PROJECT)
}

/// The notice `/mcp`'s listing shows, one of several lines: the project's
/// servers first, a pending one with its command line, then the user's.
pub(crate) fn mcp_notices(answer: &Result<koteli_protocol::McpListResult, String>) -> Vec<String> {
    let listing = match answer {
        Ok(listing) => listing,
        Err(error) => return vec![format!("Cannot list the MCP servers: {error}")],
    };
    let (project, user): (Vec<_>, Vec<_>) = listing.servers.iter().partition(|s| is_project(s));
    if user.is_empty() && project.is_empty() && listing.project_error.is_none() {
        return vec![
            "No MCP servers. Add one as [mcp_servers.<name>] in ~/.koteli/koteli.toml.".to_owned(),
        ];
    }
    let mut user_lines = Vec::new();
    if !user.is_empty() {
        user_lines.push("MCP servers:".to_owned());
        for server in user {
            push_server(&mut user_lines, server, &server.command);
        }
    }
    if project.is_empty() && listing.project_error.is_none() {
        return vec![user_lines.join("\n")];
    }
    // WHY one notice, the project's servers first: the pane keeps 4
    // notices and 8 rows, newest on top, and a pending server's command
    // line is what the user approves (I-097 S5, `.agents/rules/clients.md`).
    let mut lines = vec!["This project's servers (.mcp.json):".to_owned()];
    for server in &project {
        match server.state.as_str() {
            "skipped" => lines.push(format!(
                "  {} (skipped) — {}",
                server.name,
                server.reason.as_deref().unwrap_or("koteli cannot run it")
            )),
            // WHY the daemon's reason first: an extension's server can hold
            // the name too (I-097 S3); an older daemon gives none.
            "shadowed" => lines.push(match &server.reason {
                Some(reason) => format!("  {} (shadowed) — {reason}", server.name),
                None => format!(
                    "  {} (shadowed) — your [mcp_servers.{}] is used instead",
                    server.name, server.name
                ),
            }),
            _ => push_server(&mut lines, server, &server.command_line()),
        }
    }
    if let Some(error) = &listing.project_error {
        lines.push(format!("  not read: {error}"));
    }
    if project.iter().any(|server| server.state == "pending") {
        lines.push(
            "  Run one with /mcp approve <name>; each of its calls is still confirmed.".to_owned(),
        );
    }
    lines.extend(user_lines);
    vec![lines.join("\n")]
}

fn push_server(lines: &mut Vec<String>, server: &koteli_protocol::McpServerSummary, command: &str) {
    let mut line = format!("  {} ({}): {command}", server.name, server.state);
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
        (Ok(MemoryAnswer::Listed(items)), _) if items.is_empty() => {
            vec![koteli_protocol::NO_TAUGHT_MEMORY.to_owned()]
        }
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

    /// Name the turns that run in the daemon with no tab here showing them,
    /// once it has listed them.
    pub(in crate::app) fn tell_of_running_turns(&mut self) {
        self.chat.tell_running = true;
        self.refresh_daemon_conversations();
    }

    /// What to say of the running turns when [`Self::tell_of_running_turns`]
    /// asked: once, and only on the start screen, where nothing else shows.
    fn take_running_notice(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.chat.tell_running)
            || !self.focused_tab_shows_new_session_page()
        {
            return None;
        }
        let open: Vec<Uuid> = self
            .chat
            .workspace
            .as_ref()?
            .tabs()
            .iter()
            .filter_map(|tab| tab.session_id)
            .collect();
        running_notice(&self.chat.daemon_conversations, &open)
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

    /// Copy the focused tab's session in the daemon (`/fork`, I-094 S2,
    /// ADR-0022): the copy opens in a new focused tab once the daemon
    /// answers, and `prompt`, if any, is sent there; the source's tab, and a
    /// turn running in it, go on.
    pub(crate) fn request_fork(&mut self, prompt: Option<String>) {
        let source = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id);
        let Some(source) = source else {
            self.notify_focused_chat("Nothing to fork yet: send a message first.");
            return;
        };
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot fork: not connected to the daemon.");
            return;
        };
        if self.chat.pending_fork.is_some() {
            self.notify_focused_chat("Wait for the last /fork to finish.");
            return;
        }
        let during_turn = self.chat_model().is_some_and(|chat| chat.agent_busy);
        let title = prompt.as_deref().map(fork_title);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::fork_session(endpoint, source.to_string(), title).await);
        });
        self.chat.pending_fork = Some(PendingFork {
            prompt,
            during_turn,
            rx,
            _task: OwnedTask::new(task),
        });
        self.notify_focused_chat("Forking this session…");
    }

    /// Ask `question` aside of the focused tab's session (`/btw`, I-094 S3):
    /// the answer fills the tab's side panel as it is made; the transcript,
    /// and a turn running in it, are left alone.
    pub(crate) fn request_side_question(&mut self, question: String) {
        let Some((tab, session)) = self.chat.workspace.as_ref().and_then(|workspace| {
            let tab = workspace.focused_tab()?;
            Some((workspace.focused_tab_id(), tab.session_id))
        }) else {
            return;
        };
        let Some(session) = session else {
            self.notify_focused_chat("Nothing to ask about yet: send a message first.");
            return;
        };
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot ask: not connected to the daemon.");
            return;
        };
        if self.chat.pending_side.contains_key(&tab) {
            self.notify_focused_chat("Wait for the side answer to finish.");
            return;
        }
        let Some(chat) = self.chat_model_mut() else {
            return;
        };
        let panel = chat.side_panel.get_or_insert_with(Default::default);
        let history = panel.history();
        panel.ask(question.clone());
        let (answer_tx, answer) = tokio::sync::mpsc::channel(64);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(
                crate::daemon::side_question(
                    endpoint,
                    session.to_string(),
                    question,
                    history,
                    answer_tx,
                )
                .await,
            );
        });
        self.chat.pending_side.insert(
            tab,
            PendingSide {
                answer,
                rx,
                _task: OwnedTask::new(task),
            },
        );
    }

    /// Close the focused tab's `/btw` panel, stopping an answer still being
    /// made there (I-094).
    ///
    /// WHY dropped, not left to finish: dropping its task closes the
    /// request's link, which stops the daemon's model call (ADR-0022
    /// Decision 5), and the tab can ask again at once.
    pub(crate) fn close_side_panel(&mut self) {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };
        let tab = workspace.focused_tab_id();
        if let Some(chat) = workspace.focused_chat_mut() {
            chat.side_panel = None;
        }
        self.chat.pending_side.remove(&tab);
    }

    /// Fill each tab's side panel with what the daemon answered so far.
    fn poll_side(&mut self) -> bool {
        let tabs: Vec<ChatTabId> = self.chat.pending_side.keys().copied().collect();
        let mut changed = false;
        for tab in tabs {
            let Some(pending) = self.chat.pending_side.get_mut(&tab) else {
                continue;
            };
            let mut streamed = String::new();
            while let Ok(text) = pending.answer.try_recv() {
                streamed.push_str(&text);
            }
            let settled = match pending.rx.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => None,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    Some(Err("the side question's task ended".to_owned()))
                }
                Ok(answer) => Some(answer),
            };
            if settled.is_some() {
                self.chat.pending_side.remove(&tab);
            }
            if streamed.is_empty() && settled.is_none() {
                continue;
            }
            changed = true;
            let panel = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab))
                .and_then(|tab| tab.chat.side_panel.as_mut());
            // WHY nothing kept when the panel is gone: Esc closed it, and the
            // answer was the panel's alone.
            if let Some(panel) = panel {
                panel.stream(&streamed);
                if let Some(answer) = settled {
                    panel.settle(answer);
                }
            }
        }
        changed
    }

    /// Open the copy the daemon made for `/fork`, or say why it made none.
    fn poll_fork(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_fork
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        let Some(pending) = self.chat.pending_fork.take() else {
            return false;
        };
        match answer {
            Ok(Ok(forked)) => self.open_fork(forked, pending.prompt, pending.during_turn),
            Ok(Err(error)) => self.notify_focused_chat(format!("Cannot fork: {error}")),
            Err(_) => {}
        }
        true
    }

    /// Keep the copy as a local session, open it in a new focused tab, and
    /// send `prompt` there.
    fn open_fork(
        &mut self,
        forked: crate::daemon::Forked,
        prompt: Option<String>,
        during_turn: bool,
    ) {
        let Ok(id) = Uuid::parse_str(&forked.summary.session_id) else {
            self.notify_focused_chat(format!(
                "Cannot open the copy: {} is not a session id this TUI reads.",
                forked.summary.session_id
            ));
            return;
        };
        let title = forked.summary.title.clone().unwrap_or_default();
        if !self.keep_daemon_conversation(id, &title, forked.stored.messages) {
            return;
        }
        self.switch_chat_session(id);
        let notice = if during_turn {
            "Forked: this tab holds a copy of the session as it was before its running turn; \
             that turn and the session go on in their tab."
        } else {
            "Forked: this tab holds a copy of the session; the session goes on in its tab."
        };
        self.notify_focused_chat(notice);
        if let Some(prompt) = prompt {
            let turn = self.prepare_chat_turn(prompt, &[]);
            self.send_prepared_chat_turn(turn);
        }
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
        self.spawn_mcp(async move { McpAnswer::Listing(crate::daemon::list_mcp(endpoint).await) });
    }

    /// Approve the project's server `name`, or with `approve` false revoke
    /// it (`/mcp approve`, `/mcp revoke`, I-097 S2).
    pub(crate) fn request_mcp_approval(&mut self, name: &str, approve: bool) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot change it: not connected to the daemon.");
            return;
        };
        if self.chat.pending_mcp.is_some() {
            self.notify_focused_chat("Wait for the last /mcp to finish.");
            return;
        }
        let name = name.to_owned();
        self.spawn_mcp(async move {
            let answer = crate::daemon::approve_mcp(endpoint, name.clone(), approve).await;
            McpAnswer::Approval(name, answer)
        });
    }

    /// On a session's first turn, ask which of the project's servers wait
    /// for approval, to name them in one line (ADR-0023 decision 5); not
    /// while another `/mcp` is in flight, the line being a hint.
    pub(in crate::app) fn request_first_turn_mcp(&mut self) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        if self.chat.pending_mcp.is_some() {
            return;
        }
        self.spawn_mcp(
            async move { McpAnswer::FirstTurn(crate::daemon::list_mcp(endpoint).await) },
        );
    }

    fn spawn_mcp(&mut self, ask: impl std::future::Future<Output = McpAnswer> + Send + 'static) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(ask.await);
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
        let notices = mcp_answer_notices(&answer);
        if let Some(chat) = self.chat_model_mut() {
            for notice in notices {
                chat.notify_info(notice);
            }
        }
        true
    }

    /// Ask the daemon for the extensions `/plugins` lists (I-097 S3).
    pub(crate) fn request_plugins(&mut self) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            self.notify_focused_chat("Cannot list them: not connected to the daemon.");
            return;
        };
        if self.chat.pending_plugins.is_some() {
            self.notify_focused_chat("Wait for the last /plugins to finish.");
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_extensions(endpoint).await);
        });
        self.chat.pending_plugins = Some(PendingPlugins {
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Show what the daemon answered to `/plugins`.
    fn poll_plugins(&mut self) -> bool {
        let answer = match self
            .chat
            .pending_plugins
            .as_mut()
            .map(|pending| pending.rx.try_recv())
        {
            None | Some(Err(tokio::sync::oneshot::error::TryRecvError::Empty)) => return false,
            Some(answer) => answer,
        };
        self.chat.pending_plugins = None;
        let Ok(answer) = answer else {
            return true;
        };
        let notices = plugins_notices(&answer);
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
        changed |= self.poll_plugins();
        changed |= self.poll_fork();
        changed |= self.poll_side();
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
                            if let Some(notice) = self.take_running_notice() {
                                self.notify_focused_chat(notice);
                            }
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
        if !self.keep_daemon_conversation(id, &title, stored.messages) {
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

    /// Keep the daemon's conversation `id` as a local session titled
    /// `title` holding `messages`; `false`, said to the user, when it could
    /// not be saved.
    fn keep_daemon_conversation(
        &mut self,
        id: Uuid,
        title: &str,
        messages: Vec<koteli_core::tool::ChatMessage>,
    ) -> bool {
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
            .try_create_session_with_id(id, &agent, &model, title)
            .and_then(|_| {
                let (_, error) = self
                    .session
                    .store
                    .append_chat_messages(id, messages, &agent, &model, 0);
                error.map_or(Ok(()), Err)
            });
        if let Err(error) = created {
            self.notify_focused_chat(format!("Saving the session failed: {error}"));
            return false;
        }
        true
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
                running: false,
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
        let mut daemon = [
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

        daemon[0].last_outcome = Some(koteli_protocol::SessionOutcome::Running);
        daemon[1].last_outcome = Some(koteli_protocol::SessionOutcome::Completed);
        daemon[3].last_outcome = Some(koteli_protocol::SessionOutcome::Running);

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
        let running: Vec<_> = built.sessions.iter().map(|item| item.running).collect();
        // `theirs` waits on a prompt, which only a running turn does.
        assert_eq!(running, [true, false, true, true]);
    }

    /// T-508: the farewell said to reopen koteli to follow the turn left
    /// running, and the reopened TUI said nothing of it.
    #[tokio::test]
    async fn connecting_names_a_turn_left_running_and_how_to_open_it() {
        let root = std::env::temp_dir().join(format!("koteli-left-running-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        let id = Uuid::now_v7();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let server = tokio::spawn(serve(listener, id));

        app.tell_of_running_turns();
        settle(&mut app).await;

        let said = app.chat_model().unwrap().notifications.last().unwrap();
        assert_eq!(
            said.text,
            "\"started in koteli-cli\" waits for your answer. /sessions opens it."
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_running_turns_no_tab_shows_are_told_of() {
        use koteli_protocol::SessionOutcome::{Completed, Running};
        let listed = |title: Option<&str>, outcome, awaiting: Option<&str>| {
            let mut listed = summary(Uuid::now_v7());
            listed.title = title.map(str::to_owned);
            listed.last_outcome = Some(outcome);
            listed.awaiting = awaiting.map(str::to_owned);
            listed
        };
        let one = listed(Some("long job"), Running, None);
        let untitled = listed(None, Running, None);
        let done = listed(Some("done"), Completed, None);
        let waits = listed(Some("asks"), Running, Some("bash"));
        let open = Uuid::parse_str(&one.session_id).unwrap();
        let told = |daemon: &[&koteli_protocol::SessionSummary], open: &[Uuid]| {
            let daemon: Vec<_> = daemon.iter().map(|&summary| summary.clone()).collect();
            running_notice(&daemon, open)
        };

        assert_eq!(told(&[&done], &[]), None);
        assert_eq!(told(&[&one, &done], &[open]), None);
        assert_eq!(
            told(&[&one, &done], &[]).as_deref(),
            Some("\"long job\" is still running. /sessions opens it.")
        );
        assert_eq!(
            told(&[&untitled], &[]).as_deref(),
            Some("A turn is still running. /sessions opens it.")
        );
        assert_eq!(
            told(&[&one, &waits, &untitled], &[]).as_deref(),
            Some("3 turns are still running. /sessions lists them.")
        );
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
                    turns: Vec::new(),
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

    /// A fake daemon that forks any session into `copy`, listing
    /// `session_fork` only when `forks`, and reads `copy` back as two
    /// messages; it records each method asked besides its status.
    async fn serve_fork(listener: TcpListener, forks: bool, copy: Uuid, seen: Seen) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                    let answer = if request.method == RpcMethod::DaemonStatus.as_str() {
                        let features: &[&str] = if forks { &["session_fork"] } else { &[] };
                        serde_json::json!({"running_tasks": 0, "queued_tasks": 0,
                            "total_events": 0, "uptime_secs": 0, "features": features})
                    } else {
                        seen.lock()
                            .unwrap()
                            .push((request.method.clone(), request.params.clone()));
                        let mut forked = summary(copy);
                        forked.awaiting = None;
                        if request.method == RpcMethod::SessionFork.as_str() {
                            forked.title = request.params["title"].as_str().map(str::to_owned);
                            serde_json::to_value(forked).unwrap()
                        } else {
                            assert_eq!(request.method, RpcMethod::ConversationGet.as_str());
                            serde_json::to_value(koteli_protocol::SessionMessagesResult {
                                summary: forked,
                                messages: vec![
                                    koteli_protocol::ChatMessage::user("first"),
                                    koteli_protocol::ChatMessage::assistant("one"),
                                ],
                                offset: 0,
                                failed_turn: None,
                                turns: Vec::new(),
                            })
                            .unwrap()
                        }
                    };
                    transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                        .await
                        .unwrap();
                }
            });
        }
    }

    /// An app focused on a tab of the local session `source`, beside a
    /// blank tab, connected to a fake daemon that forks into `copy`.
    async fn forking_app(
        forks: bool,
    ) -> (
        App,
        Uuid,
        Uuid,
        Seen,
        tokio::task::JoinHandle<()>,
        std::path::PathBuf,
    ) {
        let root = std::env::temp_dir().join(format!("koteli-daemon-fork-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let source = Uuid::now_v7();
        app.session
            .store
            .try_create_session_with_id(source, "Build", "stub", "Parser")
            .unwrap();
        app.switch_chat_session(source);
        let copy = Uuid::now_v7();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let seen = Seen::default();
        let server = tokio::spawn(serve_fork(listener, forks, copy, seen.clone()));
        (app, source, copy, seen, server, root)
    }

    async fn settle_fork(app: &mut App) {
        for _ in 0..500 {
            if app.chat.pending_fork.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            app.poll_daemon_conversations();
        }
        panic!("the daemon's answer never arrived");
    }

    /// The whole screen as the app draws it at `width` by `height`, from the
    /// buffer the draw returns (`.agents/rules/clients.md`).
    fn drawn(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        let buffer = terminal
            .draw(|frame| crate::view::draw(frame, app))
            .unwrap()
            .buffer
            .clone();
        (0..buffer.area.height)
            .map(|y| {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                row.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn focused_session(app: &App) -> Option<Uuid> {
        app.chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id)
    }

    /// I-094 S2: `/fork <request>` copies the focused session in the daemon,
    /// opens the copy in a new focused tab holding its conversation, and
    /// sends the request there; the source keeps its tab.
    #[tokio::test]
    async fn fork_opens_the_copy_in_a_new_focused_tab_and_sends_the_request_there() {
        let (mut app, source, copy, seen, server, root) = forking_app(true).await;
        let tabs = app.chat.workspace.as_ref().unwrap().tabs().len();

        app.request_fork(Some("try it with a map".into()));
        settle_fork(&mut app).await;

        assert_eq!(
            sent(&seen)[0],
            (
                "session.fork".to_owned(),
                serde_json::json!({"session_id": source.to_string(), "title": "try it with a map"})
            )
        );
        assert_eq!(focused_session(&app), Some(copy));
        let workspace = app.chat.workspace.as_ref().unwrap();
        assert_eq!(workspace.tabs().len(), tabs + 1, "a new tab");
        assert!(
            workspace.tab_for_session(source).is_some(),
            "the source keeps its tab"
        );
        let said: Vec<_> = app
            .chat_model()
            .unwrap()
            .messages
            .iter()
            .map(|message| message.content.clone())
            .collect();
        assert_eq!(said, ["first".to_owned(), "one".to_owned()]);
        let copy_tab = app.chat_model().unwrap();
        assert!(
            copy_tab.entries.iter().any(|entry| {
                entry.kind == crate::model::chat::ChatEntryKind::UserMessage
                    && entry.text == "try it with a map"
            }),
            "the request is sent in the copy's tab"
        );
        assert!(copy_tab.has_queued_turn(), "and its turn queued");
        assert!(notified(&app, "Forked: this tab holds a copy"));
        for (width, height) in [(80, 24), (120, 40)] {
            let screen = drawn(&mut app, width, height);
            println!("===== after /fork, {width}x{height} =====\n{screen}");
            for shown in ["first", "one", "try it with a map", "Forked"] {
                assert!(
                    screen.contains(shown),
                    "{shown:?} at {width}x{height}:\n{screen}"
                );
            }
        }
        let kept = SessionStore::new(&root).load_messages(copy);
        assert_eq!(
            kept[0].message.content, "first",
            "kept locally under its id"
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A daemon that does not list `session_fork` is never sent it: the
    /// user is told, and the focus stays on the source.
    #[tokio::test]
    async fn an_older_daemon_is_not_asked_to_fork() {
        let (mut app, source, _copy, seen, server, root) = forking_app(false).await;

        app.request_fork(None);
        settle_fork(&mut app).await;

        assert!(sent(&seen).is_empty(), "{:?}", sent(&seen));
        assert!(notified(
            &app,
            "Cannot fork: this kotelid cannot fork a session"
        ));
        assert_eq!(focused_session(&app), Some(source));
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A tab no message reached has no session to fork.
    #[tokio::test]
    async fn a_tab_with_no_session_has_nothing_to_fork() {
        let mut app = App::new_disconnected();
        app.create_blank_chat_tab();

        app.request_fork(Some("anything".into()));

        assert!(app.chat.pending_fork.is_none());
        assert!(notified(&app, "Nothing to fork yet"));
    }

    /// A fake daemon listing `side_questions` when `answers`, which answers
    /// each side question with two deltas and the whole answer, naming how
    /// many earlier exchanges it carried; it records each method asked.
    async fn serve_side(listener: TcpListener, answers: bool, seen: Seen) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                    if request.method == RpcMethod::DaemonStatus.as_str() {
                        let features: &[&str] = if answers { &["side_questions"] } else { &[] };
                        let status = serde_json::json!({"running_tasks": 0, "queued_tasks": 0,
                            "total_events": 0, "uptime_secs": 0, "features": features});
                        transport::send_frame(
                            &mut stream,
                            &ResponseEnvelope::ok(request.id, status),
                        )
                        .await
                        .unwrap();
                        continue;
                    }
                    seen.lock()
                        .unwrap()
                        .push((request.method.clone(), request.params.clone()));
                    let earlier = request.params["history"].as_array().map_or(0, Vec::len);
                    for part in ["src/a.rs ", "so far"] {
                        let delta = serde_json::json!({"request_id": request.id, "content": part});
                        transport::send_frame(&mut stream, &delta).await.unwrap();
                    }
                    let answer = serde_json::json!({
                        "answer": format!("src/a.rs so far ({earlier} earlier)"),
                        "token_usage": 1
                    });
                    transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                        .await
                        .unwrap();
                }
            });
        }
    }

    async fn side_app(
        answers: bool,
    ) -> (App, Seen, tokio::task::JoinHandle<()>, std::path::PathBuf) {
        let seen = Seen::default();
        let served = seen.clone();
        let (app, server, root) =
            side_app_on(move |listener| serve_side(listener, answers, served)).await;
        (app, seen, server, root)
    }

    /// A tab on a session the fake daemon `serve` answers for.
    async fn side_app_on<F>(
        serve: impl FnOnce(TcpListener) -> F,
    ) -> (App, tokio::task::JoinHandle<()>, std::path::PathBuf)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let root = std::env::temp_dir().join(format!("koteli-daemon-side-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let source = Uuid::now_v7();
        app.session
            .store
            .try_create_session_with_id(source, "Build", "stub", "Parser")
            .unwrap();
        let (_, error) = app.session.store.append_chat_messages(
            source,
            vec![koteli_core::tool::ChatMessage::user("fix the parser")],
            "Build",
            "stub",
            0,
        );
        assert!(error.is_none());
        app.switch_chat_session(source);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let server = tokio::spawn(serve(listener));
        (app, server, root)
    }

    /// A fake daemon listing `side_questions` that sends the first piece of
    /// each side answer and then holds it; `closed` is set once the asker
    /// closes the request's link.
    async fn hold_side(
        listener: TcpListener,
        closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let closed = closed.clone();
            tokio::spawn(async move {
                let mut asked = false;
                while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                    if request.method == RpcMethod::DaemonStatus.as_str() {
                        let status = serde_json::json!({"running_tasks": 0, "queued_tasks": 0,
                            "total_events": 0, "uptime_secs": 0, "features": ["side_questions"]});
                        transport::send_frame(
                            &mut stream,
                            &ResponseEnvelope::ok(request.id, status),
                        )
                        .await
                        .unwrap();
                        continue;
                    }
                    asked = true;
                    let delta =
                        serde_json::json!({"request_id": request.id, "content": "src/a.rs "});
                    transport::send_frame(&mut stream, &delta).await.unwrap();
                }
                if asked {
                    closed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    }

    async fn settle_side(app: &mut App) {
        for _ in 0..500 {
            app.poll_daemon_conversations();
            if app.chat.pending_side.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the side answer never arrived");
    }

    /// I-094 S3: `/btw` fills the tab's side panel with the answer, the
    /// transcript untouched; a follow-up carries the earlier exchange; the
    /// panel is drawn apart from the transcript.
    #[tokio::test]
    async fn btw_answers_in_the_side_panel_and_leaves_the_transcript_alone() {
        let (mut app, seen, server, root) = side_app(true).await;
        let transcript = app.chat_model().unwrap().messages.clone();

        app.request_side_question("which files?".into());
        settle_side(&mut app).await;
        app.request_side_question("and tests?".into());
        settle_side(&mut app).await;

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.messages, transcript, "nothing added to the session");
        let panel = chat.side_panel.as_ref().expect("the panel is open");
        let answers: Vec<_> = panel
            .exchanges
            .iter()
            .map(|exchange| (exchange.question.as_str(), exchange.answer.as_str()))
            .collect();
        assert_eq!(
            answers,
            vec![
                ("which files?", "src/a.rs so far (0 earlier)"),
                ("and tests?", "src/a.rs so far (1 earlier)"),
            ]
        );
        let asked = sent(&seen);
        assert_eq!(asked[0].0, "session.side_question");
        assert_eq!(asked[1].1["history"][0]["question"], "which files?");
        for (width, height) in [(80, 24), (120, 40)] {
            let screen = drawn(&mut app, width, height);
            println!("===== after /btw, {width}x{height} =====\n{screen}");
            for shown in [
                "btw · Esc closes",
                "› which files?",
                "src/a.rs so far (1 earlier)",
                "fix the parser",
            ] {
                assert!(
                    screen.contains(shown),
                    "{shown:?} at {width}x{height}:\n{screen}"
                );
            }
        }
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A daemon that does not list `side_questions` is never asked; the
    /// panel says why.
    #[tokio::test]
    async fn an_older_daemon_is_not_asked_a_side_question() {
        let (mut app, seen, server, root) = side_app(false).await;

        app.request_side_question("which files?".into());
        settle_side(&mut app).await;

        assert!(sent(&seen).is_empty());
        let panel = app.chat_model().unwrap().side_panel.clone().unwrap();
        assert!(
            panel.exchanges[0]
                .answer
                .contains("cannot answer a side question"),
            "{panel:?}"
        );
        assert!(panel.history().is_empty());
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Esc on a side answer still being made closes the panel and stops the
    /// answer: the request's link closes, so the daemon stops its model call
    /// (ADR-0022 Decision 5), and the tab takes the next `/btw` at once.
    #[tokio::test]
    async fn esc_stops_a_side_answer_still_being_made() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::sync::atomic::{AtomicBool, Ordering};

        let closed = std::sync::Arc::new(AtomicBool::new(false));
        let held = closed.clone();
        let (mut app, server, root) = side_app_on(move |listener| hold_side(listener, held)).await;
        app.request_side_question("which files?".into());
        for _ in 0..500 {
            app.poll_daemon_conversations();
            let streaming = app
                .chat_model()
                .and_then(|chat| chat.side_panel.as_ref())
                .is_some_and(|panel| panel.exchanges[0].answer == "src/a.rs ");
            if streaming {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(
            !app.chat.pending_side.is_empty(),
            "the answer is being made"
        );

        crate::update::chat::on_key(&mut app, &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(app.chat_model().unwrap().side_panel.is_none());
        assert!(app.chat.pending_side.is_empty(), "the answer is stopped");
        for _ in 0..400 {
            if closed.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(closed.load(Ordering::SeqCst), "the request's link closed");
        app.request_side_question("and now?".into());
        assert!(!notified(&app, "Wait for the side answer"));
        assert_eq!(app.chat.pending_side.len(), 1, "the next one is asked");
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_tab_with_no_session_has_nothing_to_ask_about() {
        let mut app = App::new_disconnected();
        app.create_blank_chat_tab();

        app.request_side_question("anything?".into());

        assert!(app.chat.pending_side.is_empty());
        assert!(app.chat_model().unwrap().side_panel.is_none());
        assert!(notified(&app, "Nothing to ask about yet"));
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

    /// A fake daemon that lists `release-info`, a project's server waiting
    /// for approval, approves anything, and records what it is sent.
    async fn serve_mcp(listener: TcpListener, features: &'static [&'static str], seen: Seen) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                    let result = if request.method == RpcMethod::DaemonStatus.as_str() {
                        serde_json::json!({"running_tasks": 0, "queued_tasks": 0,
                            "total_events": 0, "uptime_secs": 0, "features": features})
                    } else {
                        seen.lock()
                            .unwrap()
                            .push((request.method.clone(), request.params.clone()));
                        if request.method == RpcMethod::ListMcp.as_str() {
                            serde_json::json!({"servers": [{"name": "release-info",
                                "command": "python3", "state": "pending", "source": "project",
                                "args": ["tools/release_info.py"]}]})
                        } else if request.method == RpcMethod::ListExtensions.as_str() {
                            serde_json::json!({"extensions": [{"name": "release-tools",
                                "state": "enabled", "version": "0.1.0",
                                "skills": [{"name": "release-notes",
                                    "description": "How a release entry is written."}],
                                "servers": [{"name": "release-info", "command": "python3",
                                    "state": "offered",
                                    "args": ["/h/.koteli/extensions/release-tools/s.py"]}],
                                "not_loaded": ["commands"]}]})
                        } else {
                            serde_json::json!({"name": request.params["name"],
                                "approved": request.method == RpcMethod::ApproveMcp.as_str(),
                                "changed": true})
                        }
                    };
                    let response = ResponseEnvelope::ok(request.id, result);
                    transport::send_frame(&mut stream, &response).await.unwrap();
                }
            });
        }
    }

    async fn mcp_app(
        features: &'static [&'static str],
    ) -> (App, Seen, tokio::task::JoinHandle<()>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("koteli-daemon-mcp-{}", Uuid::now_v7()));
        let mut app = App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.create_blank_chat_tab();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let seen = Seen::default();
        let server = tokio::spawn(serve_mcp(listener, features, seen.clone()));
        (app, seen, server, root)
    }

    async fn settle_mcp(app: &mut App) {
        for _ in 0..500 {
            app.poll_daemon_conversations();
            if app.chat.pending_mcp.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the /mcp answer never arrived");
    }

    fn mcp_notices_shown(app: &App) -> Vec<String> {
        app.chat_model()
            .unwrap()
            .notifications
            .iter()
            .map(|notice| notice.text.clone())
            .collect()
    }

    /// I-097 S5: `/mcp` shows each pending server's command line, the one
    /// the user approves, however many there are: the notice pane keeps 4
    /// notices, newest on top, so a notice a line lost the first ones.
    #[test]
    fn mcp_shows_every_pending_servers_command_line_on_top() {
        use koteli_protocol::{McpListResult, McpServerSummary, McpToolSummary};
        let server = |name: &str, state: &str, source: Option<&str>| McpServerSummary {
            name: name.into(),
            command: "python3".into(),
            state: state.into(),
            source: source.map(str::to_owned),
            args: vec![format!("{name}.py")],
            env: Default::default(),
            cwd: None,
            tools: Vec::new(),
            reason: None,
        };
        let tool = |name: &str| McpToolSummary {
            name: name.into(),
            turn_name: format!("mcp__docs__{name}"),
            description: String::new(),
            allowed: false,
        };
        let mut servers = vec![McpServerSummary {
            tools: vec![tool("search"), tool("fetch")],
            ..server("docs", "running", None)
        }];
        servers.extend(
            ["alpha", "beta", "gamma", "delta"]
                .map(|name| server(name, "pending", Some(koteli_protocol::MCP_SOURCE_PROJECT))),
        );
        let mut app = App::new_disconnected();
        app.create_blank_chat_tab();

        let notices = mcp_answer_notices(&McpAnswer::Listing(Ok(McpListResult {
            servers,
            project_error: None,
        })));
        let chat = app.chat_model_mut().unwrap();
        for notice in notices {
            chat.notify_info(notice);
        }

        for (width, height) in [(80, 24), (120, 40)] {
            let screen = drawn(&mut app, width, height);
            println!("===== /mcp at {width}x{height} =====\n{screen}");
            let mut last = 0;
            for shown in [
                "This project's servers (.mcp.json):",
                "alpha (pending): python3 alpha.py",
                "beta (pending): python3 beta.py",
                "gamma (pending): python3 gamma.py",
                "delta (pending): python3 delta.py",
            ] {
                let at = screen
                    .find(shown)
                    .unwrap_or_else(|| panic!("{shown:?} missing at {width}x{height}:\n{screen}"));
                assert!(
                    at >= last,
                    "{shown:?} out of order at {width}x{height}:\n{screen}"
                );
                last = at;
            }
        }
    }

    /// I-097 S2: `/mcp approve` and `/mcp revoke` ask the daemon by the
    /// server's name and say what changed; a daemon too old to approve is
    /// never asked.
    #[tokio::test]
    async fn mcp_approve_and_revoke_ask_the_daemon_by_name() {
        let (mut app, seen, server, root) = mcp_app(&["project_mcp_servers"]).await;

        app.request_mcp_approval("release-info", true);
        settle_mcp(&mut app).await;
        app.request_mcp_approval("release-info", false);
        settle_mcp(&mut app).await;

        let notices = mcp_notices_shown(&app);
        assert!(
            notices.contains(
                &"Approved release-info: its tools reach the next turn, and each call is confirmed."
                    .to_owned()
            ),
            "{notices:?}"
        );
        assert!(
            notices.contains(
                &"Revoked release-info: it is stopped, and waits for approval again.".to_owned()
            ),
            "{notices:?}"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (
                    "mcp.approve".to_owned(),
                    serde_json::json!({"name": "release-info"})
                ),
                (
                    "mcp.revoke".to_owned(),
                    serde_json::json!({"name": "release-info"})
                ),
            ]
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);

        let (mut app, seen, server, root) = mcp_app(&[]).await;
        app.request_mcp_approval("release-info", true);
        settle_mcp(&mut app).await;
        assert!(
            mcp_notices_shown(&app).contains(
                &"release-info was not changed: this kotelid cannot approve a project's MCP \
                  servers; upgrade it"
                    .to_owned()
            ),
            "{:?}",
            mcp_notices_shown(&app)
        );
        assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    async fn settle_plugins(app: &mut App) {
        for _ in 0..500 {
            app.poll_daemon_conversations();
            if app.chat.pending_plugins.is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the /plugins answer never arrived");
    }

    /// I-097 S3: `/plugins` shows each extension the daemon lists, with
    /// its skills and each server's command line.
    #[tokio::test]
    async fn plugins_lists_each_extension_with_its_skills_and_servers() {
        let (mut app, seen, server, root) = mcp_app(&["extensions"]).await;

        app.request_plugins();
        settle_plugins(&mut app).await;

        assert_eq!(
            mcp_notices_shown(&app).last().map(String::as_str),
            Some(
                "Extensions (koteli-cli extension list shows their command lines):\n\
              release-tools 0.1.0 (enabled)\n\
              \x20 skills: release-notes\n\
              \x20 servers: release-info (offered)\n\
              \x20 not loaded: commands"
            )
        );
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .map(|(method, _)| method.as_str())
                .collect::<Vec<_>>(),
            ["extension.list"]
        );

        // The screen: the notice pane at 80x24 and wide shows the whole
        // listing, its head on top.
        for (width, height) in [(80u16, 24u16), (120, 40)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            let frame = terminal
                .draw(|frame| crate::view::draw(frame, &mut app))
                .unwrap();
            let rows: Vec<String> = (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| frame.buffer[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect();
            println!(
                "===== /plugins at {width}x{height} =====\n{}",
                rows.join("\n")
            );
            let screen = rows.join("\n");
            for shown in [
                "Extensions (koteli-cli extension list shows",
                "release-tools 0.1.0 (enabled)",
                "skills: release-notes",
                "servers: release-info (offered)",
                "not loaded: commands",
            ] {
                assert!(
                    screen.contains(shown),
                    "{shown:?} missing at {width}x{height}:\n{screen}"
                );
            }
        }
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A daemon that does not list `extensions` is never asked; the user
    /// is told it is too old.
    #[tokio::test]
    async fn plugins_on_an_older_daemon_says_to_upgrade_and_sends_nothing() {
        let (mut app, seen, server, root) = mcp_app(&["project_mcp_servers"]).await;

        app.request_plugins();
        settle_plugins(&mut app).await;

        assert_eq!(
            mcp_notices_shown(&app).last().map(String::as_str),
            Some("Cannot list the extensions: this kotelid cannot list extensions; upgrade it")
        );
        assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// ADR-0023 decision 5: a session's first turn names the project's
    /// servers waiting for approval in one line; a later turn does not ask.
    #[tokio::test]
    async fn a_first_turn_names_the_servers_waiting_for_approval() {
        let (mut app, seen, server, root) = mcp_app(&["project_mcp_servers"]).await;
        let line = "This project's .mcp.json has servers waiting for your approval: \
                    release-info. /mcp shows their command lines.";

        let turn = app.prepare_chat_turn("hello".into(), &[]);
        app.send_prepared_chat_turn(turn);
        assert!(app.chat.pending_mcp.is_some(), "the first turn asks");
        settle_mcp(&mut app).await;
        assert!(
            mcp_notices_shown(&app).contains(&line.to_owned()),
            "{:?}",
            mcp_notices_shown(&app)
        );

        let asked = seen.lock().unwrap().len();
        app.chat_model_mut()
            .unwrap()
            .messages
            .push(koteli_core::tool::ChatMessage::assistant("an answer"));
        let turn = app.prepare_chat_turn("again".into(), &[]);
        app.send_prepared_chat_turn(turn);
        assert!(app.chat.pending_mcp.is_none(), "a later turn does not ask");
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .filter(|(method, _)| method == "mcp.list")
                .count(),
            1
        );
        assert!(asked >= 1);
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }
}
