use std::time::{Duration, Instant};

use crate::app::App;
use crate::model::Mode;
use crate::model::chat::{resolve_slash_alias, slash_migration_hint};
use crate::session::AutoCompactOverride;
use crate::theme;

const THEME_PREVIEW_DELAY: Duration = Duration::from_millis(500);

pub(super) fn handle_slash_command(app: &mut App, input: &str) -> bool {
    if let Some(hint) = slash_migration_hint(input) {
        if let Some(chat) = app.chat_model_mut() {
            chat.notify_info(hint);
            chat.clear_input();
        }
        return false;
    }
    // WHY: aliases from other harnesses run the koteli command they name,
    // arguments and all, so every check below sees only koteli's names.
    let resolved = resolve_slash_alias(input);
    let input = resolved.as_str();

    if input == "/models" {
        super::model_picker::open_model_picker(app);
        return false;
    }

    if input == "/login" || input == "/logout" {
        super::login::open_login_pane(app, input == "/logout");
        return false;
    }

    if let Some(provider) = input.strip_prefix("/logout ") {
        super::login::logout_named(app, provider);
        return false;
    }

    // `/model provider/model` arrives here as `/models provider/model`.
    if let Some(model) = input.strip_prefix("/models ") {
        super::model_picker::choose_named_model(app, model);
        return false;
    }

    if input == "/status" {
        let summary = status_summary(app);
        if let Some(chat) = app.chat_model_mut() {
            chat.notify_info(summary);
            chat.clear_input();
        }
        return false;
    }

    if input == "/unattended" || input.starts_with("/unattended ") {
        if let Some(chat) = app.chat_model_mut() {
            chat.unattended_command(input.strip_prefix("/unattended").unwrap_or_default());
            chat.clear_input();
        }
        return false;
    }

    if input == "/theme" || input.starts_with("/theme ") {
        handle_theme_command(app, input);
        return false;
    }

    if matches!(input, "/exit" | "/quit") {
        // WHY: /exit quits the app from chat; use /tasks to visit the list.
        // Returning true quits via the normal flush path in update/chat on_key.
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        return true;
    }

    let current_dir = app.session.current_dir.clone();

    if input == "/plugins" {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        app.request_plugins();
        return false;
    }

    if input == "/mcp" || input.starts_with("/mcp ") {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        let words: Vec<&str> = input["/mcp".len()..].split_whitespace().collect();
        match words.as_slice() {
            [] => app.request_mcp(),
            ["approve", name] => app.request_mcp_approval(name, true),
            ["revoke", name] => app.request_mcp_approval(name, false),
            _ => {
                if let Some(chat) = app.chat_model_mut() {
                    chat.notify_info(crate::app::MCP_USAGE);
                }
            }
        }
        return false;
    }

    if input == "/skills" {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        app.request_skills(None);
        return false;
    }

    if input == "/memory" || input.starts_with("/memory ") {
        let words: Vec<&str> = input["/memory".len()..].split_whitespace().collect();
        let ask = match words.as_slice() {
            [] => Some(crate::daemon::MemoryAsk::List),
            ["remove", number] => number.parse().ok().map(crate::daemon::MemoryAsk::Remove),
            _ => None,
        };
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        match ask {
            Some(ask) => app.request_memory(ask),
            None => {
                if let Some(chat) = app.chat_model_mut() {
                    chat.notify_warn("Usage: /memory, or /memory remove <n>");
                }
            }
        }
        return false;
    }

    if input == "/permissions" || input.starts_with("/permissions ") {
        let revoke = match input["/permissions".len()..].trim() {
            "" => false,
            "reset" => true,
            _ => {
                if let Some(chat) = app.chat_model_mut() {
                    chat.notify_warn("Usage: /permissions [reset]");
                    chat.clear_input();
                }
                return false;
            }
        };
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        let session_id = app
            .chat_workspace()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id);
        match session_id {
            Some(session_id) => app.request_session_permissions(session_id, revoke),
            // WHY no question to the daemon: a session no turn has reached
            // was never allowed anything.
            None => {
                if let Some(chat) = app.chat_model_mut() {
                    chat.notify_info("This session asks before each destructive tool.");
                }
            }
        }
        return false;
    }

    if input == "/rename" || input.starts_with("/rename ") {
        let title = input
            .strip_prefix("/rename")
            .expect("rename command prefix checked");
        if crate::session::normalize_session_title(title).is_empty() {
            if let Some(chat) = app.chat_model_mut() {
                chat.notify_warn("Usage: /rename <title>");
                chat.clear_input();
            }
            return false;
        }
        let session_id = app
            .chat_workspace()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id);
        let Some(session_id) = session_id else {
            if let Some(chat) = app.chat_model_mut() {
                chat.notify_warn("Send a message to save the session before renaming it.");
                chat.clear_input();
            }
            return false;
        };
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        // WHY the picker's path: the daemon keeps its own copy, which a
        // local rename alone would leave with the old title.
        app.rename_chat_session(session_id, title);
        return false;
    }

    if input == "/new" {
        app.start_new_chat_session();
        return false;
    }

    // WHY the word alone, and taken while a turn runs: a side question
    // never waits for the turn (I-094 S3).
    if input == "/btw" || input.starts_with("/btw ") {
        let question = input["/btw".len()..].trim().to_owned();
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        if question.is_empty() {
            if let Some(chat) = app.chat_model_mut() {
                chat.notify_warn(
                    "Usage: /btw <question>: ask aside; the answer is not added to this conversation.",
                );
            }
        } else {
            app.request_side_question(question);
        }
        return false;
    }

    // WHY the word alone: `/forked-repo is wrong` is a message.
    if input == "/fork" || input.starts_with("/fork ") {
        let request = input["/fork".len()..].trim();
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        app.request_fork((!request.is_empty()).then(|| request.to_owned()));
        return false;
    }

    if input == "/copy" {
        let Some(tab) = app
            .chat_workspace()
            .map(|workspace| workspace.focused_tab_id())
        else {
            return false;
        };
        let Some(chat) = app.chat_model_mut() else {
            return false;
        };
        chat.clear_input();
        let answer = chat
            .entries
            .iter()
            .rev()
            .find(|entry| {
                entry.kind == crate::model::chat::ChatEntryKind::AssistantToken
                    && !entry.text.trim().is_empty()
            })
            .map(|entry| entry.text.clone());
        match answer {
            Some(answer) => app.copy_to_clipboard(tab, answer),
            None => chat.notify_warn("No answer to copy yet."),
        }
        return false;
    }

    if input == "/export" || input.starts_with("/export ") {
        handle_export_command(app, input, &current_dir);
        return false;
    }

    if input == "/preferences" || input == "/statusbar" {
        app.overlay.preferences_open = true;
        app.overlay.preferences_selection = 0;
        if let Some(chat) = app.chat_model_mut() {
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.show_session_picker = false;
            chat.clear_input();
        }
        return false;
    }

    if input == "/tab close" {
        app.close_focused_chat_tab();
        return false;
    }

    if input == "/tabs" {
        let summary = live_tab_summary(app);
        if let Some(chat) = app.chat_model_mut() {
            chat.notify_info(summary);
            chat.clear_input();
        }
        return false;
    }

    if input == "/unsplit" {
        app.collapse_chat_to_focused_pane();
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        return false;
    }

    if input == "/compact" || input.starts_with("/compact auto") {
        if input == "/compact" {
            app.compact_chat_session();
        } else {
            let value = input.split_whitespace().nth(2).unwrap_or_default();
            let current_threshold = app
                .chat_model()
                .map(|chat| chat.effective_auto_compact_threshold())
                .unwrap_or(80);
            let setting = match value {
                "on" => Some(AutoCompactOverride {
                    enabled: true,
                    threshold: current_threshold,
                }),
                "off" => Some(AutoCompactOverride {
                    enabled: false,
                    threshold: current_threshold,
                }),
                value => value
                    .parse::<u8>()
                    .ok()
                    .filter(|threshold| (51..=95).contains(threshold))
                    .map(|threshold| AutoCompactOverride {
                        enabled: true,
                        threshold,
                    }),
            };
            if let Some(setting) = setting {
                app.set_chat_auto_compact(setting);
            } else if let Some(chat) = app.chat_model_mut() {
                chat.notify_warn("Usage: /compact auto on|off|<51..95>");
            }
        }
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        return false;
    }

    if input == "/undo" {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        app.undo_chat_turn();
        return false;
    }

    if input == "/context" {
        let compaction = app
            .session
            .store
            .current_info()
            .and_then(|session| session.last_compaction.clone());
        if let Some(chat) = app.chat_model_mut() {
            let current = chat.estimated_context_tokens();
            let window = chat
                .context_window
                .map(|window| window.to_string())
                .unwrap_or_else(|| "unknown".into());
            let mut lines = vec![format!("Current context: ~{current}/{window} tokens")];
            if let Some(telemetry) = &chat.last_telemetry {
                let usage = &telemetry.usage;
                lines.push(format!(
                    "Last {} request ({}): input {} · output {} · total {}",
                    match usage.status {
                        koteli_shared::context::LlmUsageStatus::Exact => "exact",
                        koteli_shared::context::LlmUsageStatus::Estimated => "estimated",
                    },
                    telemetry.manifest.purpose,
                    usage
                        .input_tokens
                        .map_or("?".into(), |value| value.to_string()),
                    usage
                        .output_tokens
                        .map_or("?".into(), |value| value.to_string()),
                    usage
                        .total_tokens
                        .map_or("?".into(), |value| value.to_string()),
                ));
                lines.extend(telemetry.manifest.components.iter().map(|component| {
                    format!(
                        "- {} · {} · {:?} · {} bytes · ~{} tokens · {}",
                        component.source_label,
                        component.role,
                        component.trust,
                        component.bytes,
                        component.estimated_tokens,
                        component.digest.chars().take(12).collect::<String>()
                    )
                }));
            } else {
                lines.push("Last provider request: unavailable".into());
            }
            if let Some(record) = compaction {
                let ratio = if record.before_tokens == 0 {
                    0.0
                } else {
                    record.after_tokens as f64 / record.before_tokens as f64 * 100.0
                };
                lines.push(format!(
                    "Last compaction: {} · {} messages · {:.1}% retained",
                    record.method, record.removed_messages, ratio
                ));
            }
            chat.notify_info(lines.join("\n"));
            chat.clear_input();
        }
        return false;
    }

    if input == "/stop" {
        if !app.stop_focused_turn()
            && let Some(chat) = app.chat_model_mut()
        {
            chat.notify_warn("No turn is running to stop.");
        }
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        return false;
    }

    if matches!(
        input,
        "/sessions" | "/sessions list" | "/conversations" | "/conversations list"
    ) {
        app.show_chat_session_picker(false);
        return false;
    }

    if input == "/split" {
        app.show_chat_session_picker(true);
        return false;
    }

    // `/<name> <request>`: a skill, when no command has the name and the
    // daemon lists it (ADR-0020); offline it is an unknown command.
    if let Some(skill) = crate::model::chat::skill_line(input)
        && app.connection.chat_daemon_endpoint.current().is_some()
    {
        if let Some(chat) = app.chat_model_mut() {
            chat.clear_input();
        }
        app.request_skills(Some((input.to_owned(), skill)));
        return false;
    }

    let chat = app.chat_model_mut().unwrap();
    match input {
        "/help" => {
            chat.show_help = true;
            chat.help_scroll = 0;
            chat.show_session_picker = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.pending_session_delete = None;
            chat.clear_input();
            false
        }
        "/tasks" => {
            // WHY: chat is the start page; this leaves chat for the task list.
            chat.clear_input();
            app.mode = Mode::TaskList;
            false
        }
        "/graph" => {
            // WHY: a chat is a session; its graph is the orchestration
            // behind it (ADR-0012).
            chat.clear_input();
            crate::update::graph::open_session_graph(app);
            false
        }
        "/retry" => {
            chat.retry_last_input();
            false
        }
        "/details" => {
            chat.toggle_all_details();
            chat.clear_input();
            false
        }
        "/cost" => {
            let usage = chat.token_usage;
            chat.notify_info(format!("Cumulative token spend: {usage}"));
            chat.clear_input();
            false
        }
        "/agent" => {
            chat.show_agent_picker = true;
            chat.show_session_picker = false;
            chat.show_help = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.pending_session_delete = None;
            chat.agent_picker_selection = 0;
            chat.clear_input();
            false
        }
        "/init" => {
            let result = crate::app::initialize_project_config(std::path::Path::new(&current_dir));
            match result {
                Ok(koteli_dir) => chat.notify_info(format!(
                    "Created .koteli/ project config at {}",
                    koteli_dir.display()
                )),
                Err(e) => chat.notify_error(format!("Failed to create koteli config: {e}")),
            }
            chat.clear_input();
            false
        }
        _ => {
            chat.notify_warn(format!("Unknown command: {input}. Try /help."));
            chat.clear_input();
            false
        }
    }
}

/// `/export` queues the transcript for the pager; `/export <path>` writes it
/// to a new file, relative to the session's directory.
fn handle_export_command(app: &mut App, input: &str, current_dir: &str) {
    let Some(tab) = app
        .chat_workspace()
        .map(|workspace| workspace.focused_tab_id())
    else {
        return;
    };
    let Some(chat) = app.chat_model_mut() else {
        return;
    };
    chat.clear_input();
    let Some(text) = crate::export::transcript_markdown(&chat.entries) else {
        chat.notify_warn("Nothing to export yet.");
        return;
    };
    let target = input.strip_prefix("/export").unwrap_or_default().trim();
    if target.is_empty() {
        app.render.pager = Some(crate::app::PagerRequest { tab, text });
        return;
    }
    let path = std::path::Path::new(current_dir).join(target);
    match crate::export::write_new(&path, &text) {
        Ok(()) => chat.notify_info(format!(
            "Exported the transcript to {} ({} bytes).",
            path.display(),
            text.len()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => chat.notify_warn(
            format!("{} already exists; choose a new file name.", path.display()),
        ),
        Err(error) => chat.notify_error(format!("Export to {} failed: {error}", path.display())),
    }
}

fn handle_theme_command(app: &mut App, input: &str) {
    let parts = input.split_whitespace().collect::<Vec<_>>();
    if parts.as_slice() == ["/theme"] {
        let mut names = theme::builtin_theme_names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        names.extend(theme::user_theme_names());
        let items = names
            .into_iter()
            .map(|name| {
                let colors = theme::preview_theme(&name).unwrap_or_else(theme::theme);
                (name, colors)
            })
            .collect::<Vec<_>>();
        let active = theme::active_theme_name();
        let selection = items
            .iter()
            .position(|(name, _)| name == &active)
            .unwrap_or(0);
        let original = (active, theme::theme());
        if let Some(chat) = app.chat_model_mut() {
            chat.show_theme_picker = true;
            chat.theme_picker_selection = selection;
            chat.theme_picker_items = items;
            chat.theme_picker_original = Some(original);
            chat.theme_picker_preview_at = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_session_picker = false;
            chat.pending_session_delete = None;
            chat.clear_input();
        }
        return;
    }

    let result = match parts.as_slice() {
        ["/theme", "create", name] => theme::create_user_theme(name).map(|path| {
            format!(
                "Created {}. Edit it, then run /theme {name}.",
                path.display()
            )
        }),
        ["/theme", name] => theme::set_theme(name).map(|name| format!("Theme changed to {name}.")),
        _ => Err("Usage: /theme [name] or /theme create <name>".to_string()),
    };

    if let Some(chat) = app.chat_model_mut() {
        match result {
            Ok(message) => chat.notify_info(message),
            Err(error) => chat.notify_error(error),
        }
        chat.clear_input();
    }
}

pub(super) fn handle_theme_picker_key(
    app: &mut App,
    key: &crossterm::event::KeyEvent,
) -> Option<bool> {
    use crossterm::event::KeyCode;

    if !app.chat_model().is_some_and(|chat| chat.show_theme_picker) {
        return None;
    }

    let len = app
        .chat_model()
        .map(|chat| chat.theme_picker_items.len())
        .unwrap_or(0);
    match key.code {
        KeyCode::Esc => {
            let original = app.chat_model_mut().and_then(|chat| {
                chat.show_theme_picker = false;
                chat.theme_picker_items.clear();
                chat.theme_picker_preview_at = None;
                chat.theme_picker_original.take()
            });
            if let Some((name, colors)) = original {
                theme::set_theme_preview(&name, colors);
            }
        }
        KeyCode::Up | KeyCode::Char('k') if len > 0 => {
            if let Some(chat) = app.chat_model_mut() {
                chat.theme_picker_selection = (chat.theme_picker_selection + len - 1) % len;
                chat.theme_picker_preview_at = Some(Instant::now() + THEME_PREVIEW_DELAY);
            }
        }
        KeyCode::Down | KeyCode::Char('j') if len > 0 => {
            if let Some(chat) = app.chat_model_mut() {
                chat.theme_picker_selection = (chat.theme_picker_selection + 1) % len;
                chat.theme_picker_preview_at = Some(Instant::now() + THEME_PREVIEW_DELAY);
            }
        }
        KeyCode::Char(' ') => {
            if let Err(error) = theme::set_shell_theme_colors(!theme::shell_theme_colors())
                && let Some(chat) = app.chat_model_mut()
            {
                chat.notify_error(error);
            }
        }
        KeyCode::Enter => {
            let selected = app.chat_model().and_then(|chat| {
                chat.theme_picker_items
                    .get(chat.theme_picker_selection)
                    .map(|(name, _)| name.clone())
            });
            let original = app
                .chat_model()
                .and_then(|chat| chat.theme_picker_original.clone());
            let result = selected
                .ok_or_else(|| "No theme selected".to_string())
                .and_then(|name| theme::set_theme(&name));
            if result.is_err()
                && let Some((name, colors)) = original
            {
                theme::set_theme_preview(&name, colors);
            }
            if let Some(chat) = app.chat_model_mut() {
                chat.show_theme_picker = false;
                chat.theme_picker_items.clear();
                chat.theme_picker_original = None;
                chat.theme_picker_preview_at = None;
                match result {
                    Ok(name) => chat.notify_info(format!("Theme changed to {name}.")),
                    Err(error) => chat.notify_error(error),
                }
            }
        }
        _ => {}
    }
    Some(false)
}

pub(super) fn tick_theme_picker(app: &mut App) -> bool {
    tick_theme_picker_at(app, Instant::now())
}

fn tick_theme_picker_at(app: &mut App, now: Instant) -> bool {
    let preview = {
        let Some(chat) = app.chat_model_mut() else {
            return false;
        };
        if !chat.show_theme_picker {
            chat.theme_picker_preview_at = None;
            chat.theme_picker_original.take()
        } else if chat
            .theme_picker_preview_at
            .is_some_and(|preview_at| now >= preview_at)
        {
            chat.theme_picker_preview_at = None;
            chat.theme_picker_items
                .get(chat.theme_picker_selection)
                .cloned()
        } else {
            None
        }
    };
    if let Some((name, colors)) = preview {
        theme::set_theme_preview(&name, colors);
        true
    } else {
        false
    }
}

fn display_model(model_name: &str) -> &str {
    if model_name.is_empty() {
        "unknown until the first answer"
    } else {
        model_name
    }
}

/// `/status`: what this chat runs with, as other harnesses' `/status` shows.
fn status_summary(app: &App) -> String {
    let session = app
        .chat_workspace()
        .and_then(|workspace| workspace.tab(workspace.focused_tab_id()))
        .and_then(|tab| tab.session_id)
        .and_then(|id| app.session.store.sessions.iter().find(|info| info.id == id))
        .map_or_else(
            || "not saved yet".to_string(),
            |info| {
                let title = info.title.trim();
                let title = if title.is_empty() { "Untitled" } else { title };
                format!("{title} ({})", info.id)
            },
        );
    let daemon = if app.connection.connected {
        "connected"
    } else {
        "not connected"
    };
    let Some(chat) = app.chat_model() else {
        return format!("Session: {session}\nDaemon: {daemon}");
    };
    format!(
        "Agent: {}\nModel: {}\nProject: {}\nSession: {session}\nDaemon: {daemon}\nUnattended: {}\nTokens: {}",
        chat.current_agent.name(),
        display_model(&chat.model_display()),
        app.session.current_dir,
        chat.unattended_label(),
        chat.token_usage
    )
}

fn live_tab_summary(app: &App) -> String {
    let Some(workspace) = app.chat_workspace() else {
        return "Tabs: none".to_string();
    };
    let mut labels = Vec::new();
    for (display_idx, &tab_id) in workspace.session_tab_ids().iter().enumerate() {
        let Some(tab) = workspace.tab(tab_id) else {
            continue;
        };
        let title = tab
            .session_id
            .and_then(|id| app.session.store.sessions.iter().find(|info| info.id == id))
            .map(|info| {
                let title = info.title.trim();
                if title.is_empty() { "Untitled" } else { title }
            })
            .unwrap_or("Untitled");
        let focus = if tab.id == workspace.focused_tab_id() {
            "*"
        } else {
            " "
        };
        let busy = if tab.chat.agent_busy { " busy" } else { "" };
        let pending = if tab.chat.pending_confirmation.is_some() {
            " confirm"
        } else {
            ""
        };
        labels.push(format!("{focus}{}:{title}{busy}{pending}", display_idx + 1));
    }
    if labels.is_empty() {
        return "Tabs: no saved session tabs | /new starts a blank session here".to_string();
    }
    format!(
        "Tabs: {} | Alt+Left/Right switch | Alt+1..4 jump | Ctrl+N new | Ctrl+W close",
        labels.join("  ")
    )
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{test_app, test_root};
    use super::*;
    use koteli_core::tool::ChatMessage;

    use crate::model::chat::{ChatEntry, ChatEntryKind, ToolActionState};

    #[test]
    fn details_command_toggles_thoughts_and_tool_output_together() {
        let root = test_root("details");
        let mut app = test_app(&root);
        let chat = app.chat_model_mut().unwrap();
        chat.entries = vec![
            ChatEntry {
                kind: ChatEntryKind::Thought {
                    duration: None,
                    expanded: false,
                },
                text: "checking".into(),
                action: None,
            },
            ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: "[search_files] {}".into(),
                action: Some(ToolActionState::Finished {
                    duration: None,
                    succeeded: true,
                    output: "result".into(),
                    expanded: false,
                }),
            },
        ];

        assert!(!handle_slash_command(&mut app, "/details"));

        let chat = app.chat_model().unwrap();
        assert!(matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert!(matches!(
            chat.entries[1].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn context_and_cost_commands_report_metadata_and_cumulative_spend() {
        let root = test_root("context-cost");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.token_usage = 42;
            chat.context_window = None;
            chat.last_telemetry = Some(koteli_shared::context::LlmCallTelemetry {
                manifest: koteli_shared::context::ContextManifest {
                    purpose: "chat".into(),
                    estimated_input_tokens: 5,
                    components: vec![koteli_shared::context::ContextComponent {
                        source_label: "message:0:user_request".into(),
                        role: "user".into(),
                        trust: koteli_shared::context::ContextTrust::UserInstruction,
                        bytes: 12,
                        estimated_tokens: 3,
                        digest: "abcdef0123456789".into(),
                    }],
                    ..Default::default()
                },
                usage: koteli_shared::context::LlmUsage {
                    status: koteli_shared::context::LlmUsageStatus::Exact,
                    input_tokens: Some(5),
                    output_tokens: Some(2),
                    total_tokens: Some(7),
                    ..Default::default()
                },
            });
        }

        assert!(!handle_slash_command(&mut app, "/context"));
        let context = &app.chat_model().unwrap().notifications.last().unwrap().text;
        assert!(context.contains("Current context: ~"));
        assert!(context.contains("/unknown tokens"));
        assert!(context.contains("Last exact request (chat)"));
        assert!(context.contains("message:0:user_request"));
        assert!(context.contains("abcdef012345"));

        assert!(!handle_slash_command(&mut app, "/cost"));
        assert_eq!(
            app.chat_model().unwrap().notifications.last().unwrap().text,
            "Cumulative token spend: 42"
        );
    }

    #[test]
    fn slash_new_syncs_focused_tab_and_starts_unsaved_blank_session() {
        let root = test_root("syncs-current");
        let mut app = test_app(&root);
        let existing_id = app.session.store.create_session("Ask", "old-model");
        let session_count = app.session.store.sessions.len();

        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages.push(ChatMessage::user("old question"));
            chat.messages.push(ChatMessage::assistant("old answer"));
            chat.token_usage = 77;
            chat.input = "draft input".into();
            chat.cursor = chat.input.len();
            chat.show_help = true;
            chat.show_agent_picker = true;
            chat.show_session_picker = true;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session.store.current_id, None);
        assert_eq!(app.chat_workspace().unwrap().tab_count(), 2);
        let tab_summary = live_tab_summary(&app);
        assert!(!tab_summary.contains("no saved session tabs"));
        assert!(!tab_summary.contains("New session"));
        assert_eq!(app.session.store.sessions.len(), session_count + 1);
        assert!(app.session.store.load_messages(existing_id).is_empty());

        let synced_id = app
            .session
            .store
            .sessions
            .iter()
            .map(|info| info.id)
            .find(|id| *id != existing_id)
            .unwrap();
        let synced_messages = app.session.store.load_messages(synced_id);
        assert_eq!(synced_messages.len(), 2);
        assert_eq!(synced_messages[0].message.content, "old question");
        assert_eq!(synced_messages[1].message.content, "old answer");
        let synced_info = app
            .session
            .store
            .sessions
            .iter()
            .find(|info| info.id == synced_id)
            .unwrap();
        assert_eq!(synced_info.message_count, 2);
        assert_eq!(synced_info.token_usage, 77);

        let chat = app.chat_model().unwrap();
        assert!(chat.messages.is_empty());
        assert_eq!(chat.token_usage, 0);
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);
        assert!(!chat.show_help);
        assert!(!chat.show_agent_picker);
        assert!(!chat.show_session_picker);
        assert!(chat.pending_session_messages().is_empty());
        assert!(!chat.session_token_needs_sync());
        assert!(chat.entries.is_empty());
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("Started a new session"))
        );

        app.chat_model_mut()
            .unwrap()
            .messages
            .push(koteli_core::tool::ChatMessage::user("first saved message"));
        app.sync_chat_session();

        let new_id = app
            .session
            .store
            .current_id
            .expect("first message in new focused tab creates session");
        assert_ne!(new_id, existing_id);
        assert_ne!(new_id, synced_id);
        assert_eq!(app.session.store.sessions.len(), session_count + 2);
        let new_info = app.session.store.current_info().unwrap();
        assert_eq!(new_info.id, new_id);
        assert_eq!(new_info.agent, "Refactor");
        assert_eq!(new_info.model, "unit-model");
        assert_eq!(new_info.message_count, 1);
        assert_eq!(new_info.token_usage, 0);
        let new_messages = app.session.store.load_messages(new_id);
        assert_eq!(new_messages.len(), 1);
        assert_eq!(new_messages[0].message.content, "first saved message");
        assert!(
            app.chat_model()
                .unwrap()
                .pending_session_messages()
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_new_from_split_opens_blank_full_view_and_preserves_split() {
        use ratatui::layout::Rect;

        let root = test_root("new-from-split");
        let mut app = test_app(&root);
        let first_session = app.session.store.create_session("Ask", "first-model");
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(first_session);
            tab.shell_session_id = Some(first_session);
            tab.chat.send("first pane".into());
        }
        let second_session = app.session.store.create_session("Ask", "second-model");
        let mut second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        second_chat.send("second pane".into());
        let second_tab = app
            .chat_workspace_mut()
            .unwrap()
            .add_tab(Some(second_session), second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second_tab, Rect::new(0, 0, 120, 30))
        );
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 2);

        assert!(!handle_slash_command(&mut app, "/new"));

        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(workspace.focused_tab().unwrap().session_id, None);
        assert_eq!(workspace.split_tab_groups()[0].len(), 2);
        assert!(
            workspace
                .tabs()
                .iter()
                .any(|tab| tab.session_id == Some(first_session))
        );
        assert!(
            workspace
                .tabs()
                .iter()
                .any(|tab| tab.session_id == Some(second_session))
        );
        assert_eq!(app.session.store.current_id, None);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_new_preserves_busy_agent_in_background_tab() {
        let root = test_root("busy");
        let mut app = test_app(&root);
        let existing_id = app.session.store.create_session("Ask", "old-model");
        let session_count = app.session.store.sessions.len();

        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(existing_id);
            tab.shell_session_id = Some(existing_id);
        }

        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = true;
            chat.messages.push(ChatMessage::user("in flight"));
            chat.token_usage = 55;
        }

        assert!(!handle_slash_command(&mut app, "/new"));

        assert_eq!(app.session.store.current_id, None);
        assert_eq!(app.chat_workspace().unwrap().tab_count(), 2);
        assert_eq!(app.session.store.sessions.len(), session_count);
        assert_eq!(app.session.store.load_messages(existing_id).len(), 1);
        assert_eq!(app.connection.status_message, "Started a new session.");

        let workspace = app.chat_workspace().unwrap();
        let busy_chat = &workspace
            .tabs()
            .iter()
            .find(|tab| tab.session_id == Some(existing_id))
            .unwrap()
            .chat;
        assert!(busy_chat.agent_busy);
        assert_eq!(busy_chat.messages[0].content, "in flight");
        assert_eq!(busy_chat.token_usage, 55);
        assert!(!workspace.focused_tab().unwrap().chat.agent_busy);
        assert!(workspace.focused_tab().unwrap().chat.messages.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_split_from_new_session_page_opens_picker_without_split_mode() {
        let root = test_root("split-new-session-page");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/split"));

        let chat = app.chat_model().unwrap();
        assert!(chat.show_session_picker);
        assert!(!chat.session_picker_split);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_unsplit_dissolves_only_the_active_group() {
        use ratatui::layout::Rect;

        let root = test_root("unsplit-active-group");
        let mut app = test_app(&root);
        let first = app.chat_workspace().unwrap().focused_tab_id();
        let second_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("second tab");
        let second = app.chat_workspace_mut().unwrap().add_tab(None, second_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(second, Rect::new(0, 0, 120, 30))
        );

        let third_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("third tab");
        let third = app
            .chat_workspace_mut()
            .unwrap()
            .add_and_focus_tab(None, third_chat);
        let fourth_chat = app
            .chat_model()
            .unwrap()
            .blank_with_current_defaults("fourth tab");
        let fourth = app.chat_workspace_mut().unwrap().add_tab(None, fourth_chat);
        assert!(
            app.chat_workspace_mut()
                .unwrap()
                .split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30))
        );

        app.chat_model_mut().unwrap().input = "/unsplit".into();
        assert!(!handle_slash_command(&mut app, "/unsplit"));
        let workspace = app.chat_workspace().unwrap();
        assert_eq!(workspace.split_tab_groups(), vec![vec![first, second]]);
        assert_eq!(workspace.focused_tab_id(), fourth);
        assert_eq!(workspace.visible_pane_count(), 1);

        assert!(!handle_slash_command(&mut app, "/unsplit"));
        assert_eq!(
            app.chat_workspace().unwrap().split_tab_groups(),
            vec![vec![first, second]]
        );
        assert!(app.chat_workspace_mut().unwrap().focus_tab(third));
        assert_eq!(app.chat_workspace().unwrap().visible_pane_count(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_slash_command_creates_warning_notification() {
        let root = test_root("unknown-command");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.input = "/wat".into();
            chat.cursor = chat.input.len();
        }

        assert!(!handle_slash_command(&mut app, "/wat"));

        let chat = app.chat_model().unwrap();
        assert!(!chat.show_help);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /wat. Try /help.")
        );
        assert!(chat.entries.is_empty());
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    /// `/sessions` opens the picker, and so do the names it had before
    /// (`/conversations`, with or without `list`).
    #[test]
    fn sessions_and_its_old_name_open_the_picker() {
        for input in [
            "/sessions",
            "/sessions list",
            "/conversations",
            "/conversations list",
        ] {
            let root = test_root("sessions-picker");
            let mut app = test_app(&root);

            assert!(!handle_slash_command(&mut app, input));

            assert!(app.chat_model().unwrap().show_session_picker, "{input}");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn rename_command_handles_saved_busy_blank_and_unsaved_sessions() {
        let root = test_root("rename-command");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/rename"));
        assert_eq!(
            app.chat_model().unwrap().notifications.last().unwrap().text,
            "Usage: /rename <title>"
        );

        assert!(!handle_slash_command(&mut app, "/rename New title"));
        assert_eq!(
            app.chat_model().unwrap().notifications.last().unwrap().text,
            "Send a message to save the session before renaming it."
        );

        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Before")
            .unwrap();
        {
            let tab = app.chat_workspace_mut().unwrap().focused_tab_mut().unwrap();
            tab.session_id = Some(session_id);
            tab.chat.agent_busy = true;
        }

        assert!(!handle_slash_command(
            &mut app,
            "/rename   Busy\n session\t title "
        ));
        assert_eq!(
            app.session.store.current_info().unwrap().title,
            "Busy session title"
        );
        assert!(app.chat_model().unwrap().agent_busy);
        let reloaded = crate::session::SessionStore::new(&root);
        assert_eq!(reloaded.sessions[0].title, "Busy session title");

        let _ = std::fs::remove_dir_all(root);
    }

    /// `/rename` renames the daemon's copy too, as the picker does, so other
    /// clients see the new title.
    #[tokio::test]
    async fn rename_command_renames_the_daemons_copy() {
        use koteli_protocol::frame as transport;
        use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod};

        let root = test_root("rename-daemon");
        let mut app = test_app(&root);
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Before")
            .unwrap();
        app.chat_workspace_mut()
            .unwrap()
            .focused_tab_mut()
            .unwrap()
            .session_id = Some(session_id);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));
        let (renamed_tx, mut renamed_rx) = tokio::sync::mpsc::channel(1);
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                let answer = if request.method == RpcMethod::DaemonStatus.as_str() {
                    serde_json::json!({"running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0})
                } else {
                    assert_eq!(request.method, RpcMethod::ConversationRename.as_str());
                    renamed_tx.send(request.params.clone()).await.unwrap();
                    serde_json::json!({
                        "conversation_id": request.params["conversation_id"],
                        "title": request.params["title"],
                        "created_at": "", "updated_at": "", "message_count": 0,
                        "retry_available": false, "size_bytes": 0
                    })
                };
                transport::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                    .await
                    .unwrap();
            }
        });

        assert!(!handle_slash_command(&mut app, "/rename From the slash"));
        let sent = tokio::time::timeout(std::time::Duration::from_secs(5), renamed_rx.recv())
            .await
            .expect("the daemon is asked to rename")
            .unwrap();
        for _ in 0..500 {
            app.poll_daemon_conversations();
            if app.session.store.current_info().unwrap().title == "From the slash" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        assert_eq!(
            sent,
            serde_json::json!({"conversation_id": session_id.to_string(), "title": "From the slash"})
        );
        assert_eq!(
            app.session.store.current_info().unwrap().title,
            "From the slash"
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A fake daemon keeping one session that allows destructive tools;
    /// records each request but the status probe. `can_revoke: false` is a
    /// daemon that predates `conversation.permissions`.
    async fn permissions_daemon(
        can_revoke: bool,
    ) -> (
        koteli_protocol::DaemonEndpoint,
        tokio::sync::mpsc::Receiver<(String, serde_json::Value)>,
        tokio::task::JoinHandle<()>,
    ) {
        use koteli_protocol::frame as transport;
        use koteli_protocol::{ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            koteli_protocol::DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let (seen_tx, seen_rx) = tokio::sync::mpsc::channel(8);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen_tx = seen_tx.clone();
                tokio::spawn(async move {
                    while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                        let request: RequestEnvelope = serde_json::from_value(frame).unwrap();
                        let summary = |allowed: bool| {
                            serde_json::json!({
                                "conversation_id": request.params["conversation_id"],
                                "created_at": "", "updated_at": "", "message_count": 0,
                                "destructive_allowed": allowed
                            })
                        };
                        let response = if request.method == RpcMethod::DaemonStatus.as_str() {
                            ResponseEnvelope::ok(
                                request.id,
                                serde_json::json!({"running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0}),
                            )
                        } else {
                            seen_tx
                                .send((request.method.clone(), request.params.clone()))
                                .await
                                .unwrap();
                            if request.method == RpcMethod::ConversationGet.as_str() {
                                ResponseEnvelope::ok(
                                    request.id,
                                    serde_json::json!({"summary": summary(true), "messages": [], "offset": 0}),
                                )
                            } else if can_revoke {
                                ResponseEnvelope::ok(request.id, summary(false))
                            } else {
                                ResponseEnvelope::coded_err(
                                    request.id,
                                    ProtocolErrorCode::MethodNotFound,
                                    "unknown method",
                                )
                            }
                        };
                        transport::send_frame(&mut stream, &response).await.unwrap();
                    }
                });
            }
        });
        (endpoint, seen_rx, server)
    }

    /// Poll until a notification containing `text` shows.
    async fn wait_for_notice(app: &mut App, text: &str) {
        for _ in 0..500 {
            app.poll_daemon_conversations();
            if app
                .chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text.contains(text))
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let shown: Vec<_> = app
            .chat_model()
            .unwrap()
            .notifications
            .iter()
            .map(|notice| notice.text.clone())
            .collect();
        panic!("no notice with {text:?}; shown: {shown:?}");
    }

    fn saved_session(app: &mut App) -> uuid::Uuid {
        let session_id = app
            .session
            .store
            .try_create_session_with_title("Ask", "unit-model", "Saved")
            .unwrap();
        app.chat_workspace_mut()
            .unwrap()
            .focused_tab_mut()
            .unwrap()
            .session_id = Some(session_id);
        session_id
    }

    /// `/permissions` says a session runs destructive tools unasked, and
    /// `/permissions reset` revokes that in the daemon.
    #[tokio::test]
    async fn permissions_shows_and_resets_the_sessions_allow() {
        let root = test_root("permissions");
        let mut app = test_app(&root);
        let session_id = saved_session(&mut app);
        let (endpoint, mut seen, server) = permissions_daemon(true).await;
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));

        assert!(!handle_slash_command(&mut app, "/permissions"));
        wait_for_notice(&mut app, "runs destructive tools without asking").await;
        assert!(!handle_slash_command(&mut app, "/permissions reset"));
        wait_for_notice(&mut app, "Revoked").await;

        let (read, _) = seen.recv().await.unwrap();
        let (revoke, params) = seen.recv().await.unwrap();
        assert_eq!(read, "conversation.get");
        assert_eq!(revoke, "conversation.permissions");
        assert_eq!(
            params,
            serde_json::json!({"conversation_id": session_id.to_string(), "destructive_allowed": false})
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A daemon that cannot revoke says so instead of pretending it did.
    #[tokio::test]
    async fn permissions_reset_against_an_older_daemon_says_it_cannot() {
        let root = test_root("permissions-old");
        let mut app = test_app(&root);
        saved_session(&mut app);
        let (endpoint, _seen, server) = permissions_daemon(false).await;
        app.connection.chat_daemon_endpoint.replace(Some(endpoint));

        assert!(!handle_slash_command(&mut app, "/permissions reset"));
        wait_for_notice(&mut app, "cannot revoke it").await;

        assert!(
            !app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text.contains("Revoked"))
        );
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A wrong argument shows the usage; an unsaved session was never
    /// allowed anything, so it says so without asking a daemon.
    #[test]
    fn permissions_usage_and_an_unsaved_session() {
        let root = test_root("permissions-usage");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/permissions everything"));
        assert_eq!(
            app.chat_model().unwrap().notifications.last().unwrap().text,
            "Usage: /permissions [reset]"
        );
        assert!(!handle_slash_command(&mut app, "/permissions"));
        assert_eq!(
            app.chat_model().unwrap().notifications.last().unwrap().text,
            "This session asks before each destructive tool."
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_theme_opens_navigable_picker_pane() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = test_root("theme-list");
        let mut app = test_app(&root);
        let original = (theme::active_theme_name(), theme::theme());
        app.chat_model_mut().unwrap().input = "/theme".into();

        assert!(!handle_slash_command(&mut app, "/theme"));

        let chat = app.chat_model().unwrap();
        assert!(chat.show_theme_picker);
        for name in [
            "terminal",
            "gruvbox",
            "aura",
            "catppuccin",
            "dracula",
            "monokai",
            "nord",
            "kanagawa",
            "ayu",
        ] {
            assert!(chat.theme_picker_items.iter().any(|(item, _)| item == name));
        }
        assert!(chat.input.is_empty());

        let initial = chat.theme_picker_selection;
        assert_eq!(
            handle_theme_picker_key(&mut app, &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            Some(false)
        );
        let (selected, preview_at) = {
            let chat = app.chat_model().unwrap();
            assert_ne!(chat.theme_picker_selection, initial);
            (
                chat.theme_picker_items[chat.theme_picker_selection]
                    .0
                    .clone(),
                chat.theme_picker_preview_at.unwrap(),
            )
        };
        tick_theme_picker_at(
            &mut app,
            preview_at.checked_sub(Duration::from_millis(1)).unwrap(),
        );
        assert_eq!(theme::active_theme_name(), original.0);
        tick_theme_picker_at(&mut app, preview_at);
        assert_eq!(theme::active_theme_name(), selected);

        assert_eq!(
            handle_theme_picker_key(&mut app, &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Some(false)
        );
        assert!(!app.chat_model().unwrap().show_theme_picker);
        assert_eq!(theme::active_theme_name(), original.0);
        assert_eq!(theme::theme(), original.1);

        let _ = std::fs::remove_dir_all(root);
    }

    fn run_slash(app: &mut App, command: &str) -> bool {
        let chat = app.chat_model_mut().unwrap();
        chat.input = command.into();
        chat.cursor = chat.input.len();
        handle_slash_command(app, command)
    }

    /// `/fork` and `/fork <request>` ask for a fork (I-094 S2); a word that
    /// only starts with it is not the command.
    #[test]
    fn slash_fork_asks_for_a_fork_and_a_longer_word_does_not() {
        let root = tempfile::tempdir().unwrap();
        let mut app = test_app(root.path());
        let asks_for_a_fork = |app: &mut App, command: &str| {
            app.chat_model_mut().unwrap().notifications.clear();
            run_slash(app, command);
            app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text.contains("Nothing to fork yet"))
        };

        assert!(
            asks_for_a_fork(&mut app, "/fork"),
            "a blank tab has nothing to fork"
        );
        assert!(asks_for_a_fork(&mut app, "/fork try it with a map"));
        assert!(app.chat_model().unwrap().input.is_empty());
        assert!(!asks_for_a_fork(&mut app, "/forked-repo is wrong"));
    }

    /// `/stop` stops a running turn at once, as `Esc` twice does, and says
    /// so when nothing runs (I-048 S2, as the GUI's `/stop`).
    #[test]
    fn slash_stop_stops_a_running_turn_or_says_none_runs() {
        let root = tempfile::tempdir().unwrap();
        let mut app = test_app(root.path());

        assert!(!run_slash(&mut app, "/stop"));
        let chat = app.chat_model().unwrap();
        assert_eq!(
            chat.notifications.last().map(|notice| notice.text.as_str()),
            Some("No turn is running to stop.")
        );
        assert!(chat.input.is_empty(), "the command is cleared");

        app.chat_model_mut().unwrap().agent_busy = true;
        assert!(!run_slash(&mut app, "/stop"));
        assert!(!app.chat_model().unwrap().agent_busy, "the turn stopped");
    }

    #[test]
    fn slash_tasks_and_graph_open_menus_and_exit_quits() {
        let root = test_root("tasks-graph-commands");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/tasks"));
        assert!(matches!(app.mode, Mode::TaskList));
        // WHY: leaving chat must not strand draft input in the pane.
        assert_eq!(app.chat_model().unwrap().input, "");
        app.mode = Mode::Chat;

        assert!(!run_slash(&mut app, "/graph"));
        // WHY: a chat that has not started a conversation has no session
        // yet, so it opens the overview.
        assert!(matches!(
            app.mode,
            Mode::Graph(crate::model::graph::GraphScope::All)
        ));
        assert_eq!(app.chat_model().unwrap().input, "");
        app.mode = Mode::Chat;

        // WHY: /exit and /quit quit the app instead of leaving chat.
        for command in ["/exit", "/quit"] {
            assert!(run_slash(&mut app, command));
            assert!(matches!(app.mode, Mode::Chat));
            assert_eq!(app.chat_model().unwrap().input, "");
        }

        assert!(!run_slash(&mut app, "/graph foo"));
        assert!(matches!(app.mode, Mode::Chat));
        assert!(
            app.chat_model()
                .unwrap()
                .notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /graph foo. Try /help.")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn removed_clear_slash_command_is_unknown_and_preserves_chat() {
        let root = test_root("removed-clear-command");
        let mut app = test_app(&root);

        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages.push(ChatMessage::user("keep this message"));
            chat.token_usage = 42;
            chat.input = "/clear".into();
            chat.cursor = chat.input.len();
        }

        assert!(!handle_slash_command(&mut app, "/clear"));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "keep this message");
        assert_eq!(chat.token_usage, 42);
        assert_eq!(chat.input, "");
        assert_eq!(chat.cursor, 0);
        assert!(!chat.show_help);
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text == "Unknown command: /clear. Try /help.")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn migration_aliases_run_their_koteli_command() {
        let root = test_root("migration-aliases");
        let mut app = test_app(&root);

        assert!(run_slash(&mut app, "/q"));

        assert!(!run_slash(&mut app, "/resume"));
        assert!(app.chat_model().unwrap().show_session_picker);
        app.chat_model_mut().unwrap().show_session_picker = false;
        assert!(!run_slash(&mut app, "/continue"));
        assert!(app.chat_model().unwrap().show_session_picker);
        app.chat_model_mut().unwrap().show_session_picker = false;

        assert!(!run_slash(&mut app, "/usage"));
        assert!(!run_slash(&mut app, "/project"));
        let shown = notices(&app);
        assert!(
            shown
                .iter()
                .any(|text| text.starts_with("Cumulative token spend:")),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|text| text.starts_with("Agent: ") && text.contains("\nProject: ")),
            "{shown:?}"
        );
        assert!(
            !shown.iter().any(|text| text.starts_with("Unknown command")),
            "{shown:?}"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn memory_asks_the_daemon_and_other_words_get_the_usage() {
        let root = test_root("memory-command");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/memory"));
        assert_eq!(app.chat_model().unwrap().input, "");
        let shown = notices(&app);
        assert!(
            shown
                .last()
                .is_some_and(|text| text.contains("not connected to the daemon")),
            "with no daemon it says so: {shown:?}"
        );
        assert!(
            !shown.iter().any(|text| text.contains("AGENTS.md")),
            "no migration hint: {shown:?}"
        );

        for input in ["/memory forget 1", "/memory remove one", "/memory remove"] {
            assert!(!run_slash(&mut app, input));
            let shown = notices(&app);
            assert_eq!(
                shown.last().map(String::as_str),
                Some("Usage: /memory, or /memory remove <n>"),
                "{input}: {shown:?}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn skills_asks_the_daemon_and_offline_a_skill_line_is_an_unknown_command() {
        let root = test_root("skills-command");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/skills"));
        assert_eq!(app.chat_model().unwrap().input, "");
        assert!(
            notices(&app)
                .last()
                .is_some_and(|text| text.contains("not connected to the daemon")),
            "{:?}",
            notices(&app)
        );
        for line in ["/release 0.2.0", "/etc/hosts"] {
            assert!(!run_slash(&mut app, line));
            assert_eq!(
                notices(&app).last().map(String::as_str),
                Some(format!("Unknown command: {line}. Try /help.").as_str())
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_skill_line_runs_when_the_daemon_lists_its_skill_and_is_unknown_otherwise() {
        use koteli_protocol::{SkillSummary, SkillsListResult};
        let root = test_root("skills-run");
        let mut app = test_app(&root);
        let listing = SkillsListResult {
            skills: vec![SkillSummary {
                name: "release".into(),
                scope: "user".into(),
                folder: "/u/.agents/skills/release".into(),
                description: "Prepares a release.".into(),
                model_invocable: false,
            }],
            ..SkillsListResult::default()
        };

        app.skill_run_answered(
            ("/deploy now".into(), "deploy".into()),
            &Ok(listing.clone()),
        );
        assert_eq!(
            notices(&app).last().map(String::as_str),
            Some("Unknown command: /deploy now. Try /help.")
        );
        app.skill_run_answered(
            ("/release 1".into(), "release".into()),
            &Err("refused".into()),
        );
        assert_eq!(
            notices(&app).last().map(String::as_str),
            Some("Cannot run a skill: refused")
        );
        assert_eq!(
            app.chat_model().unwrap().skill_next,
            None,
            "nothing was sent"
        );

        app.skill_run_answered(("/release 0.2.0".into(), "release".into()), &Ok(listing));
        let chat = app.chat_model().unwrap();
        assert_eq!(
            chat.skill_next.as_deref(),
            Some("release"),
            "a skill kept to the user runs by its command"
        );
        assert!(
            chat.entries.iter().any(|entry| entry.kind
                == crate::model::chat::ChatEntryKind::UserMessage
                && entry.text == "/release 0.2.0"),
            "the line is the user's message"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_line_runs_a_skill_only_by_a_name_no_command_has() {
        use crate::model::chat::skill_line;
        for (line, skill) in [
            ("/release 0.2.0", Some("release")),
            ("/add-command", Some("add-command")),
            ("/help", None),
            ("/memory remove 1", None),
            ("/skills", None),
            ("/tab", None),
            ("/q", None),
            ("/btw why", None),
            ("/etc/hosts", None),
            ("/Release", None),
            ("/re--lease", None),
            ("release", None),
        ] {
            assert_eq!(skill_line(line).as_deref(), skill, "{line:?}");
        }
    }

    #[test]
    fn mcp_asks_the_daemon_and_says_so_with_none_connected() {
        let root = test_root("mcp-command");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/mcp"));

        assert_eq!(app.chat_model().unwrap().input, "");
        assert_eq!(
            notices(&app).last().map(String::as_str),
            Some("Cannot list them: not connected to the daemon.")
        );
        assert!(
            !notices(&app)
                .iter()
                .any(|text| text.contains("no MCP client")),
            "no migration hint any more: {:?}",
            notices(&app)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mcp_answers_show_one_notice_the_projects_servers_first() {
        use crate::app::mcp_notices;
        use koteli_protocol::{McpListResult, McpServerSummary, McpToolSummary};
        let listing = McpListResult {
            servers: vec![
                McpServerSummary {
                    name: "broken".into(),
                    command: "python3".into(),
                    state: "failed".into(),
                    source: None,
                    args: Vec::new(),
                    env: Default::default(),
                    cwd: None,
                    tools: Vec::new(),
                    reason: Some("`python3` exited".into()),
                },
                McpServerSummary {
                    name: "release-info".into(),
                    command: "python3".into(),
                    state: "running".into(),
                    source: None,
                    args: Vec::new(),
                    env: Default::default(),
                    cwd: None,
                    tools: vec![McpToolSummary {
                        name: "release_codename".into(),
                        turn_name: "mcp__release_info__release_codename".into(),
                        description: "A release's codename.".into(),
                        allowed: true,
                    }],
                    reason: None,
                },
            ],
            project_error: None,
        };

        assert_eq!(
            mcp_notices(&Ok(listing.clone())),
            ["MCP servers:\n\
              \x20 broken (failed): python3 — `python3` exited\n\
              \x20 release-info (running): python3\n\
              \x20   mcp__release_info__release_codename — A release's codename. (runs unconfirmed)"]
        );
        assert!(mcp_notices(&Ok(McpListResult::default()))[0].starts_with("No MCP servers."));
        assert_eq!(
            mcp_notices(&Err("refused".into())),
            ["Cannot list the MCP servers: refused"]
        );

        // I-097 S2: the project's servers apart, a pending one with its
        // whole command line, escaped where a terminal would hide a part;
        // first, as what the user approves (S5).
        let mut with_project = listing;
        with_project.servers.truncate(1);
        let project = |name: &str, state: &str, args: &[&str]| McpServerSummary {
            name: name.into(),
            command: "python3".into(),
            state: state.into(),
            source: Some(koteli_protocol::MCP_SOURCE_PROJECT.into()),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Default::default(),
            cwd: None,
            tools: Vec::new(),
            reason: None,
        };
        with_project.servers.extend([
            project(
                "build-info",
                "pending",
                &["tools/build info.py", "a\u{1b}[2Kb"],
            ),
            project("broken", "shadowed", &[]),
            McpServerSummary {
                reason: Some(
                    "the extension `release-tools`'s server of that name is used instead".into(),
                ),
                ..project("notes", "shadowed", &[])
            },
            McpServerSummary {
                reason: Some("only a server started by a command (stdio) is run".into()),
                ..project("web", "skipped", &[])
            },
        ]);
        assert_eq!(
            mcp_notices(&Ok(with_project)),
            [[
                "This project's servers (.mcp.json):",
                "  build-info (pending): python3 \"tools/build info.py\" \"a\\u{1b}[2Kb\"",
                "  broken (shadowed) — your [mcp_servers.broken] is used instead",
                "  notes (shadowed) — the extension `release-tools`'s server of that name is used instead",
                "  web (skipped) — only a server started by a command (stdio) is run",
                "  Run one with /mcp approve <name>; each of its calls is still confirmed.",
                "MCP servers:",
                "  broken (failed): python3 — `python3` exited",
            ]
            .join("\n")]
        );
    }

    #[test]
    fn mcp_approve_needs_a_daemon_and_an_unread_line_shows_the_usage() {
        let root = test_root("mcp-approve");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/mcp approve release-info"));
        assert_eq!(app.chat_model().unwrap().input, "");
        assert_eq!(
            notices(&app).last().map(String::as_str),
            Some("Cannot change it: not connected to the daemon.")
        );
        for unread in ["/mcp approve", "/mcp revoke a b", "/mcp remove x"] {
            assert!(!run_slash(&mut app, unread));
            assert_eq!(
                notices(&app).last().map(String::as_str),
                Some(crate::app::MCP_USAGE),
                "{unread}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn skills_answers_show_one_notice_a_line() {
        use crate::app::skills_notices;
        use koteli_protocol::{
            HiddenSkillSummary, SkillSummary, SkillsListResult, SkippedSkillSummary,
        };
        let listing = SkillsListResult {
            skills: vec![
                SkillSummary {
                    name: "release".into(),
                    scope: "user".into(),
                    folder: "/u/.agents/skills/release".into(),
                    description: "Prepares a release.".into(),
                    model_invocable: true,
                },
                SkillSummary {
                    name: "memory".into(),
                    scope: "project".into(),
                    folder: "/p/.agents/skills/memory".into(),
                    description: "Notes.".into(),
                    model_invocable: false,
                },
            ],
            skipped: vec![SkippedSkillSummary {
                path: "/p/.agents/skills/broken/SKILL.md".into(),
                reason: "no `description` in its frontmatter".into(),
            }],
            hidden: vec![HiddenSkillSummary {
                name: "release".into(),
                scope: "project".into(),
                folder: "/p/.agents/skills/release".into(),
                by: "/u/.agents/skills/release".into(),
            }],
        };

        assert_eq!(
            skills_notices(&Ok(listing)),
            [
                "Skills (run one with /<name> <request>):",
                "  release (user): Prepares a release.",
                "    /u/.agents/skills/release",
                "  memory (project, only by /memory): Notes. (the command /memory keeps the name)",
                "    /p/.agents/skills/memory",
                "Skipped /p/.agents/skills/broken/SKILL.md: no `description` in its frontmatter",
                "Hidden: release (project) at /p/.agents/skills/release, by /u/.agents/skills/release",
            ]
        );
        assert!(
            skills_notices(&Ok(SkillsListResult::default()))[0]
                .starts_with("No skills. Add a folder")
        );
        assert_eq!(
            skills_notices(&Err("refused".into())),
            ["Cannot list the skills: refused"]
        );
    }

    #[test]
    fn memory_answers_show_one_notice_a_line() {
        use crate::app::memory_notices;
        use crate::daemon::{MemoryAnswer, MemoryAsk};
        use koteli_protocol::{MemoryRemoveResult, TaughtItemSummary};

        let listed = Ok(MemoryAnswer::Listed(vec![
            TaughtItemSummary {
                number: 1,
                scope: "user".into(),
                text: "use tabs".into(),
            },
            TaughtItemSummary {
                number: 2,
                scope: "project".into(),
                text: "run cargo fmt".into(),
            },
        ]));
        assert_eq!(
            memory_notices(MemoryAsk::List, &listed),
            vec![
                "Taught memory (/memory remove <n> removes one):",
                "1. [user] use tabs",
                "2. [project] run cargo fmt",
            ]
        );
        assert!(
            memory_notices(MemoryAsk::List, &Ok(MemoryAnswer::Listed(Vec::new())))[0]
                .starts_with("No taught memory. Ask koteli to remember something")
        );
        let removed = Ok(MemoryAnswer::Removed(MemoryRemoveResult {
            scope: "user".into(),
            text: "use tabs".into(),
        }));
        assert_eq!(
            memory_notices(MemoryAsk::Remove(1), &removed),
            vec!["Removed [user] use tabs"]
        );
        assert_eq!(
            memory_notices(MemoryAsk::Remove(9), &Ok(MemoryAnswer::NoSuchItem(9))),
            vec!["There is no item 9: /memory lists them."]
        );
        assert_eq!(
            memory_notices(MemoryAsk::Remove(1), &Err("the memory changed".into())),
            vec!["Not removed: the memory changed"]
        );
    }

    #[test]
    fn plugins_asks_the_daemon_and_never_starts_a_turn() {
        let root = test_root("plugins");
        let mut app = test_app(&root);

        assert!(!run_slash(&mut app, "/plugins"));

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.input, "");
        assert!(chat.messages.is_empty(), "/plugins never starts a turn");
        assert_eq!(
            notices(&app).last().map(String::as_str),
            Some("Cannot list them: not connected to the daemon."),
            "the hint is gone: /plugins asks the daemon (I-097 S3)"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn status_and_models_report_what_the_chat_runs_with() {
        let root = test_root("status-models");
        let mut app = test_app(&root);
        app.chat_model_mut().unwrap().model_name = "qwen-3".into();

        assert!(!run_slash(&mut app, "/status"));

        let shown = notices(&app);
        let status = shown.last().unwrap();
        for line in [
            "Agent: ",
            "Model: qwen-3",
            "Project: ",
            "Session: not saved yet",
            "Daemon: ",
            "Tokens: ",
        ] {
            assert!(status.contains(line), "missing {line:?} in {status}");
        }
        // I-082 S8: `/models` always opens the pane, on the chat's own model.
        assert!(!run_slash(&mut app, "/models"));
        let picker = app.chat_model().unwrap().model_picker.clone().unwrap();
        assert_eq!(picker.selected().unwrap().label, "qwen-3");

        let _ = std::fs::remove_dir_all(root);
    }

    fn notices(app: &App) -> Vec<String> {
        app.chat_model()
            .unwrap()
            .notifications
            .iter()
            .map(|notice| notice.text.clone())
            .collect()
    }

    fn text_entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    #[test]
    fn export_queues_the_transcript_for_the_pager() {
        let root = test_root("export-pager");
        let mut app = test_app(&root);
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let chat = app.chat_model_mut().unwrap();
        chat.entries = vec![
            text_entry(ChatEntryKind::UserMessage, "hi"),
            text_entry(ChatEntryKind::AssistantToken, "**hello**"),
        ];
        chat.input = "/export".into();

        assert!(!handle_slash_command(&mut app, "/export"));

        assert_eq!(
            app.render.pager,
            Some(crate::app::PagerRequest {
                tab,
                text: "## You\n\nhi\n\n**hello**\n".into(),
            })
        );
        assert!(app.chat_model().unwrap().input.is_empty());
    }

    #[test]
    fn export_to_a_path_writes_a_new_file_and_never_overwrites() {
        let root = test_root("export-file");
        std::fs::create_dir_all(&root).unwrap();
        let mut app = test_app(&root);
        app.session.current_dir = root.display().to_string();
        app.chat_model_mut().unwrap().entries = vec![text_entry(ChatEntryKind::UserMessage, "hi")];

        assert!(!handle_slash_command(&mut app, "/export chat.md"));
        let path = root.join("chat.md");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "## You\n\nhi\n");
        assert!(app.render.pager.is_none());
        assert!(
            notices(&app).iter().any(|notice| {
                notice.contains("Exported the transcript") && notice.contains("chat.md")
            }),
            "{:?}",
            notices(&app)
        );

        app.chat_model_mut().unwrap().entries[0].text = "changed".into();
        assert!(!handle_slash_command(&mut app, "/export chat.md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "## You\n\nhi\n");
        assert!(
            notices(&app)
                .iter()
                .any(|notice| notice.contains("already exists")),
            "{:?}",
            notices(&app)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn export_of_an_empty_transcript_warns_and_queues_nothing() {
        let root = test_root("export-empty");
        let mut app = test_app(&root);

        assert!(!handle_slash_command(&mut app, "/export"));

        assert!(app.render.pager.is_none());
        assert!(
            notices(&app)
                .iter()
                .any(|notice| notice == "Nothing to export yet.")
        );
    }

    fn undo(app: &mut App) {
        app.chat_model_mut().unwrap().input = "/undo".into();
        assert!(!handle_slash_command(app, "/undo"));
    }

    #[test]
    fn undo_takes_back_turns_one_at_a_time_and_persists() {
        let root = test_root("undo-walks-back");
        let mut app = test_app(&root);
        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages = vec![
                ChatMessage::user("first"),
                ChatMessage::assistant("one"),
                ChatMessage::user("second"),
                ChatMessage::assistant("two"),
            ];
        }

        undo(&mut app);
        let chat = app.chat_model().unwrap();
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.input, "second");
        assert!(
            notices(&app)
                .last()
                .unwrap()
                .contains("this TUI did not run it"),
            "a turn without a daemon id warns about its files"
        );
        let session_id = app
            .chat_workspace()
            .unwrap()
            .focused_tab()
            .unwrap()
            .session_id
            .unwrap();
        assert_eq!(app.session.store.load_messages(session_id).len(), 2);

        app.chat_model_mut().unwrap().clear_input();
        undo(&mut app);
        let chat = app.chat_model().unwrap();
        assert!(chat.messages.is_empty());
        assert_eq!(chat.input, "first");
        assert!(app.session.store.load_messages(session_id).is_empty());

        undo(&mut app);
        assert_eq!(notices(&app).last().unwrap(), "Nothing to undo.");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn undo_changes_nothing_while_busy_or_without_the_daemon() {
        let root = test_root("undo-refused");
        let mut app = test_app(&root);
        let history = vec![ChatMessage::user("q"), ChatMessage::assistant("a")];
        {
            let chat = app.chat_model_mut().unwrap();
            chat.messages = history.clone();
            chat.agent_busy = true;
        }
        undo(&mut app);
        assert!(notices(&app).last().unwrap().contains("running"));
        assert_eq!(app.chat_model().unwrap().messages, history);

        {
            let chat = app.chat_model_mut().unwrap();
            chat.agent_busy = false;
            chat.remember_undoable_turn("daemon-turn".into());
        }
        undo(&mut app);
        assert!(notices(&app).last().unwrap().contains("Not connected"));
        assert_eq!(app.chat_model().unwrap().messages, history);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_pager_run_warns_in_its_pane() {
        let root = test_root("export-pager-failed");
        let mut app = test_app(&root);
        let tab = app.chat_workspace().unwrap().focused_tab_id();

        let before = notices(&app);
        app.finish_pager(tab, Ok(()));
        assert_eq!(notices(&app), before);

        app.finish_pager(
            tab,
            Err("The pager `less` exited with exit status: 2".into()),
        );
        assert_eq!(
            notices(&app)[before.len()..],
            ["The pager `less` exited with exit status: 2. Try /export <file> instead."]
        );
    }
}
