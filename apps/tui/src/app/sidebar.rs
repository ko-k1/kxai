//! The right sidebar: showing and hiding it, carrying out what its keys and
//! clicks ask for, and applying what the loader returns.

use std::path::{Path, PathBuf};

use crate::model::Mode;
use crate::model::chat::{ChatRegion, IdeLayout, MentionKind};
use crate::model::sidebar::{FileEntry, LoadState, SidebarAction, SidebarTab};
use crate::sidebar::{SidebarRequest, SidebarResult};

use super::App;

impl App {
    /// The directory the sidebar shows: the one the TUI was opened in, as
    /// the status bar names it.
    fn sidebar_root(&self) -> PathBuf {
        PathBuf::from(&self.session.terminal_dir)
    }

    pub fn sidebar_visible(&self) -> bool {
        self.chat
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.ide.sidebar_visible)
    }

    /// Whether keys go to the sidebar: it has focus, was drawn last frame
    /// (a too-narrow window hides it), and no confirmation or overlay owns
    /// input.
    pub fn sidebar_input_active(&self) -> bool {
        self.mode == Mode::Chat
            && self
                .chat
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.ide.focus() == ChatRegion::Sidebar)
            && self.render.chat_workspace.ide_areas.sidebar.is_some()
            && self.chat_model().is_some_and(|chat| {
                chat.pending_confirmation.is_none()
                    && !chat.show_help
                    && !chat.show_about
                    && !chat.show_agent_picker
                    && chat.model_picker.is_none()
                    && !chat.show_theme_picker
                    && !chat.show_session_picker
            })
    }

    /// Show and focus the sidebar, or hide it. Showing it refreshes the
    /// shown tab, since files may have changed while it was hidden.
    pub fn toggle_sidebar(&mut self) {
        if self.sidebar_visible() {
            if let Some(workspace) = self.chat.workspace.as_mut() {
                workspace.ide.hide_sidebar();
            }
            return;
        }
        let area = self.render.chat_workspace.ide_area;
        if area.width > 0 && !IdeLayout::sidebar_fits(area) {
            self.notify_focused_chat(format!(
                "The window is too narrow for the sidebar ({} columns needed).",
                IdeLayout::min_width_with_sidebar()
            ));
            return;
        }
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.ide.show_sidebar();
        }
        let tab = self.sidebar.model.tab;
        self.run_sidebar_action(SidebarAction::Load(tab));
    }

    /// Focus the sidebar when it is shown.
    pub fn focus_sidebar(&mut self) -> bool {
        self.chat
            .workspace
            .as_mut()
            .is_some_and(|workspace| workspace.ide.set_focus(ChatRegion::Sidebar))
    }

    /// Carry out what a sidebar key or click asked for.
    pub fn run_sidebar_action(&mut self, action: SidebarAction) {
        let root = self.sidebar_root();
        let project = self.mention_project_root();
        match action {
            SidebarAction::None => {}
            SidebarAction::Load(tab) => {
                let request = match tab {
                    SidebarTab::Files => SidebarRequest::Files { project, root },
                    SidebarTab::Changes => SidebarRequest::Changes { project, root },
                };
                if self.sidebar.service.request(request) {
                    self.sidebar.model.begin_load(tab);
                } else {
                    self.notify_focused_chat("The sidebar is busy; try again in a moment.");
                }
            }
            SidebarAction::LoadDiff(target) => {
                if !self.sidebar.service.request(SidebarRequest::Diff {
                    project,
                    root,
                    target,
                }) {
                    self.sidebar.model.changes.diff = None;
                    self.notify_focused_chat("The sidebar is busy; try again in a moment.");
                }
            }
            SidebarAction::Mention {
                target,
                is_directory,
            } => self.mention_from_sidebar(&root, &target, is_directory),
            SidebarAction::FocusChat => {
                if let Some(workspace) = self.chat.workspace.as_mut() {
                    workspace.ide.set_focus(ChatRegion::Panes);
                }
            }
        }
    }

    /// Insert a sidebar path into the composer as an `@` mention and focus
    /// the chat. WHY the conversion: the sidebar lists paths below the
    /// opened directory, but on a remote daemon mentions are named from the
    /// project root, which can be an ancestor of it.
    fn mention_from_sidebar(&mut self, root: &Path, target: &str, is_directory: bool) {
        let folder = self.mention_folder();
        let absolute = root.join(target);
        let mentioned = absolute.strip_prefix(&folder).ok().map(|relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        });
        if let Some(chat) = self.chat_model_mut() {
            match mentioned {
                Some(relative) if !relative.is_empty() => {
                    let kind = if is_directory {
                        MentionKind::Folder
                    } else {
                        MentionKind::File
                    };
                    chat.insert_mention(kind, relative);
                }
                // Outside the project the agent can read: plain text only.
                _ => {
                    chat.insert_str_at_cursor(&absolute.to_string_lossy());
                }
            }
        }
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.ide.set_focus(ChatRegion::Panes);
        }
    }

    /// Apply finished loads and refresh after a chat turn ends; `true` when
    /// anything shown changed.
    pub fn poll_sidebar(&mut self) -> bool {
        let mut changed = false;
        let root = self.sidebar_root();
        for result in self.sidebar.service.poll() {
            changed |= apply_result(&mut self.sidebar.model, &root, result);
        }

        let any_turn_running = self
            .chat_workspace()
            .is_some_and(|workspace| workspace.tabs().iter().any(|tab| tab.chat.agent_busy));
        let turn_ended = self.sidebar.any_turn_running && !any_turn_running;
        self.sidebar.any_turn_running = any_turn_running;
        if turn_ended && self.sidebar_visible() {
            for tab in SidebarTab::ALL {
                if *self.sidebar.model.load_state(tab) == LoadState::Loaded {
                    self.run_sidebar_action(SidebarAction::Load(tab));
                }
            }
        }
        changed
    }
}

/// Fold one loader result into `model`; results for another root, or for a
/// diff that is no longer open, are dropped.
fn apply_result(
    model: &mut crate::model::sidebar::SidebarModel,
    root: &Path,
    result: SidebarResult,
) -> bool {
    match result {
        SidebarResult::Files {
            root: loaded,
            entries,
        } if loaded == root => {
            model.files.set_entries(
                entries
                    .into_iter()
                    .map(|(target, is_directory)| FileEntry {
                        target,
                        is_directory,
                    })
                    .collect(),
            );
            true
        }
        SidebarResult::Changes {
            root: loaded,
            result,
        } if loaded == root => {
            match result {
                Ok(items) => model.changes.set_items(items),
                Err(error) => {
                    model.changes.load = LoadState::Failed(error);
                    model.changes.items.clear();
                    model.changes.diff = None;
                }
            }
            true
        }
        SidebarResult::Diff {
            root: loaded,
            target,
            result,
        } if loaded == root => {
            let Some(diff) = model
                .changes
                .diff
                .as_mut()
                .filter(|diff| diff.target == target)
            else {
                return false;
            };
            match result {
                Ok((text, truncated)) => {
                    diff.lines = text.lines().map(str::to_string).collect();
                    diff.truncated = truncated;
                    diff.load = LoadState::Loaded;
                }
                Err(error) => diff.load = LoadState::Failed(error),
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::sidebar::SidebarModel;
    use koteli_application::project_context::ChangeKind;

    #[test]
    fn results_for_another_root_or_a_closed_diff_are_dropped() {
        let mut model = SidebarModel::default();
        let root = Path::new("/project");

        assert!(!apply_result(
            &mut model,
            root,
            SidebarResult::Files {
                root: PathBuf::from("/elsewhere"),
                entries: vec![("a.rs".into(), false)],
            }
        ));
        assert_eq!(model.files.load, LoadState::NotLoaded);

        assert!(!apply_result(
            &mut model,
            root,
            SidebarResult::Diff {
                root: root.to_path_buf(),
                target: "a.rs".into(),
                result: Ok(("+x".into(), false)),
            }
        ));
    }

    #[test]
    fn a_changes_error_is_shown_instead_of_an_empty_list() {
        let mut model = SidebarModel::default();
        let root = Path::new("/project");
        apply_result(
            &mut model,
            root,
            SidebarResult::Changes {
                root: root.to_path_buf(),
                result: Ok(vec![("a.rs".into(), ChangeKind::Modified)]),
            },
        );
        assert_eq!(model.changes.items.len(), 1);

        assert!(apply_result(
            &mut model,
            root,
            SidebarResult::Changes {
                root: root.to_path_buf(),
                result: Err("not a git repository".into()),
            }
        ));
        assert_eq!(
            model.changes.load,
            LoadState::Failed("not a git repository".into())
        );
        assert!(model.changes.items.is_empty());
    }

    #[test]
    fn a_loaded_diff_fills_the_open_diff_view() {
        let mut model = SidebarModel::default();
        let root = Path::new("/project");
        model
            .changes
            .set_items(vec![("a.rs".into(), ChangeKind::Modified)]);
        model.changes.open_selected();

        assert!(apply_result(
            &mut model,
            root,
            SidebarResult::Diff {
                root: root.to_path_buf(),
                target: "a.rs".into(),
                result: Ok(("@@ -1 +1 @@\n-a\n+b\n".into(), true)),
            }
        ));
        let diff = model.changes.diff.unwrap();
        assert_eq!(diff.lines, ["@@ -1 +1 @@", "-a", "+b"]);
        assert!(diff.truncated);
        assert_eq!(diff.load, LoadState::Loaded);
    }
}
