//! The chat screen's right sidebar: switchable tabs over the directory the
//! TUI was opened in (the one the status bar shows).
//!
//! Pure state and key reduction only. Loading goes through the sidebar
//! service; a key that needs data or touches the composer returns a
//! `SidebarAction` for the app to carry out.

use std::collections::{BTreeSet, HashMap};

use koteli_application::project_context::ChangeKind;

/// The sidebar's tabs, in the order the header shows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SidebarTab {
    /// The opened directory as an expandable tree.
    #[default]
    Files,
    /// `git status` below the opened directory, and one file's diff.
    Changes,
}

impl SidebarTab {
    pub const ALL: [SidebarTab; 2] = [SidebarTab::Files, SidebarTab::Changes];

    pub fn title(self) -> &'static str {
        match self {
            SidebarTab::Files => "Files",
            SidebarTab::Changes => "Changes",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    fn offset(self, delta: isize) -> SidebarTab {
        let len = Self::ALL.len() as isize;
        Self::ALL[(self.index() as isize + delta).rem_euclid(len) as usize]
    }
}

/// What the app must do after a sidebar key or click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarAction {
    None,
    /// (Re)load the given tab's list.
    Load(SidebarTab),
    /// Load the diff of a changed file.
    LoadDiff(String),
    /// Insert an `@` mention of a file or folder (relative to the opened
    /// directory) into the composer and focus it.
    Mention {
        target: String,
        is_directory: bool,
    },
    /// Give focus back to the chat.
    FocusChat,
}

/// A load's progress for one list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoadState {
    #[default]
    NotLoaded,
    Loading,
    Loaded,
    Failed(String),
}

/// A file or directory below the opened directory.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileEntry {
    /// Path relative to the opened directory, `/`-separated.
    pub target: String,
    pub is_directory: bool,
}

/// One drawn row of the file tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub target: String,
    pub name: String,
    pub depth: usize,
    pub is_directory: bool,
    pub expanded: bool,
}

/// The Files tab.
#[derive(Clone, Debug, Default)]
pub struct FileTree {
    pub load: LoadState,
    /// Children of each directory ("" for the root), directories first.
    children: HashMap<String, Vec<FileEntry>>,
    expanded: BTreeSet<String>,
    rows: Vec<TreeRow>,
    pub selected: usize,
}

impl FileTree {
    /// Replace the tree with `entries`, keeping expanded folders and the
    /// selected path where they still exist.
    pub fn set_entries(&mut self, entries: Vec<FileEntry>) {
        let selected_target = self.selected_row().map(|row| row.target.clone());
        let mut children: HashMap<String, Vec<FileEntry>> = HashMap::new();
        for entry in entries {
            let parent = entry
                .target
                .rsplit_once('/')
                .map_or(String::new(), |(parent, _)| parent.to_string());
            children.entry(parent).or_default().push(entry);
        }
        for list in children.values_mut() {
            // Folders first, then names case-insensitively, as explorers do.
            list.sort_by(|a, b| {
                b.is_directory.cmp(&a.is_directory).then_with(|| {
                    name_of(&a.target)
                        .to_lowercase()
                        .cmp(&name_of(&b.target).to_lowercase())
                })
            });
            list.dedup_by(|a, b| a.target == b.target);
        }
        self.expanded.retain(|dir| children.contains_key(dir));
        self.children = children;
        self.load = LoadState::Loaded;
        self.rebuild_rows();
        self.selected = selected_target
            .and_then(|target| self.rows.iter().position(|row| row.target == target))
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn selected_row(&self) -> Option<&TreeRow> {
        self.rows.get(self.selected)
    }

    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        self.push_children("", 0, &mut rows);
        self.rows = rows;
    }

    fn push_children(&self, parent: &str, depth: usize, rows: &mut Vec<TreeRow>) {
        let Some(children) = self.children.get(parent) else {
            return;
        };
        for child in children {
            let expanded = child.is_directory && self.expanded.contains(&child.target);
            rows.push(TreeRow {
                target: child.target.clone(),
                name: name_of(&child.target).to_string(),
                depth,
                is_directory: child.is_directory,
                expanded,
            });
            if expanded {
                self.push_children(&child.target, depth + 1, rows);
            }
        }
    }

    fn set_expanded(&mut self, target: &str, expanded: bool) {
        let changed = if expanded {
            self.expanded.insert(target.to_string())
        } else {
            self.expanded.remove(target)
        };
        if changed {
            self.rebuild_rows();
            if let Some(index) = self.rows.iter().position(|row| row.target == target) {
                self.selected = index;
            }
        }
    }

    /// Expand a collapsed folder, collapse an expanded one, or mention a
    /// file: what Enter and a click on the selected row do.
    pub fn activate(&mut self) -> SidebarAction {
        let Some(row) = self.selected_row().cloned() else {
            return SidebarAction::None;
        };
        if row.is_directory {
            self.set_expanded(&row.target, !row.expanded);
            SidebarAction::None
        } else {
            SidebarAction::Mention {
                target: row.target,
                is_directory: false,
            }
        }
    }

    /// Right: open a folder, or step into an open one.
    pub fn expand(&mut self) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if !row.is_directory {
            return;
        }
        if row.expanded {
            self.move_by(1);
        } else {
            self.set_expanded(&row.target, true);
        }
    }

    /// Left: close an open folder, or step out to the parent.
    pub fn collapse(&mut self) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.is_directory && row.expanded {
            self.set_expanded(&row.target, false);
        } else if let Some((parent, _)) = row.target.rsplit_once('/')
            && let Some(index) = self.rows.iter().position(|r| r.target == parent)
        {
            self.selected = index;
        }
    }

    pub fn move_by(&mut self, delta: isize) {
        self.selected = step(self.selected, delta, self.rows.len());
    }

    pub fn select(&mut self, index: usize) {
        if index < self.rows.len() {
            self.selected = index;
        }
    }
}

/// A file's diff opened from the Changes tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffView {
    pub target: String,
    pub load: LoadState,
    pub lines: Vec<String>,
    pub truncated: bool,
    /// First line shown; clamped by the view.
    pub scroll: usize,
}

/// The Changes tab.
#[derive(Clone, Debug, Default)]
pub struct ChangesList {
    pub load: LoadState,
    pub items: Vec<(String, ChangeKind)>,
    pub selected: usize,
    /// The open diff; the list shows again when it closes.
    pub diff: Option<DiffView>,
}

impl ChangesList {
    pub fn set_items(&mut self, items: Vec<(String, ChangeKind)>) {
        let selected_target = self.items.get(self.selected).map(|item| item.0.clone());
        self.items = items;
        self.load = LoadState::Loaded;
        self.selected = selected_target
            .and_then(|target| self.items.iter().position(|item| item.0 == target))
            .unwrap_or(0)
            .min(self.items.len().saturating_sub(1));
        // WHY: a diff of a file that is no longer changed would show stale
        // text as if it were current.
        if let Some(diff) = &self.diff
            && !self.items.iter().any(|item| item.0 == diff.target)
        {
            self.diff = None;
        }
    }

    /// Open the selected file's diff.
    pub fn open_selected(&mut self) -> SidebarAction {
        let Some((target, _)) = self.items.get(self.selected).cloned() else {
            return SidebarAction::None;
        };
        self.diff = Some(DiffView {
            target: target.clone(),
            load: LoadState::Loading,
            ..DiffView::default()
        });
        SidebarAction::LoadDiff(target)
    }

    pub fn move_by(&mut self, delta: isize) {
        self.selected = step(self.selected, delta, self.items.len());
    }

    pub fn select(&mut self, index: usize) {
        if index < self.items.len() {
            self.selected = index;
        }
    }
}

/// Everything the sidebar shows; lives for the TUI run.
#[derive(Clone, Debug, Default)]
pub struct SidebarModel {
    pub tab: SidebarTab,
    pub files: FileTree,
    pub changes: ChangesList,
}

/// A key the sidebar understands, already decoded from the terminal event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Left,
    Right,
    Enter,
    NextTab,
    PreviousTab,
    Tab(SidebarTab),
    Refresh,
    Back,
}

/// Rows a page key moves.
const PAGE: isize = 10;

impl SidebarModel {
    pub fn load_state(&self, tab: SidebarTab) -> &LoadState {
        match tab {
            SidebarTab::Files => &self.files.load,
            SidebarTab::Changes => &self.changes.load,
        }
    }

    pub fn is_loading(&self) -> bool {
        self.files.load == LoadState::Loading
            || self.changes.load == LoadState::Loading
            || self
                .changes
                .diff
                .as_ref()
                .is_some_and(|diff| diff.load == LoadState::Loading)
    }

    /// Switch to `tab`; loads it the first time it is shown.
    pub fn switch_to(&mut self, tab: SidebarTab) -> SidebarAction {
        self.tab = tab;
        if *self.load_state(tab) == LoadState::NotLoaded {
            SidebarAction::Load(tab)
        } else {
            SidebarAction::None
        }
    }

    /// Mark `tab` as loading; the app has asked the service for it.
    pub fn begin_load(&mut self, tab: SidebarTab) {
        match tab {
            SidebarTab::Files => self.files.load = LoadState::Loading,
            SidebarTab::Changes => self.changes.load = LoadState::Loading,
        }
    }

    pub fn on_key(&mut self, key: SidebarKey) -> SidebarAction {
        match key {
            SidebarKey::NextTab => return self.switch_to(self.tab.offset(1)),
            SidebarKey::PreviousTab => return self.switch_to(self.tab.offset(-1)),
            SidebarKey::Tab(tab) => return self.switch_to(tab),
            SidebarKey::Refresh => return SidebarAction::Load(self.tab),
            _ => {}
        }
        match self.tab {
            SidebarTab::Files => self.files_key(key),
            SidebarTab::Changes => self.changes_key(key),
        }
    }

    fn files_key(&mut self, key: SidebarKey) -> SidebarAction {
        let files = &mut self.files;
        match key {
            SidebarKey::Up => files.move_by(-1),
            SidebarKey::Down => files.move_by(1),
            SidebarKey::PageUp => files.move_by(-PAGE),
            SidebarKey::PageDown => files.move_by(PAGE),
            SidebarKey::Home => files.select(0),
            SidebarKey::End => files.select(files.rows.len().saturating_sub(1)),
            SidebarKey::Right => files.expand(),
            SidebarKey::Left => files.collapse(),
            SidebarKey::Enter => return files.activate(),
            SidebarKey::Back => return SidebarAction::FocusChat,
            _ => {}
        }
        SidebarAction::None
    }

    fn changes_key(&mut self, key: SidebarKey) -> SidebarAction {
        let changes = &mut self.changes;
        if let Some(diff) = changes.diff.as_mut() {
            match key {
                SidebarKey::Up => diff.scroll = diff.scroll.saturating_sub(1),
                SidebarKey::Down => diff.scroll = diff.scroll.saturating_add(1),
                SidebarKey::PageUp => diff.scroll = diff.scroll.saturating_sub(PAGE as usize),
                SidebarKey::PageDown => diff.scroll = diff.scroll.saturating_add(PAGE as usize),
                SidebarKey::Home => diff.scroll = 0,
                SidebarKey::End => diff.scroll = diff.lines.len(),
                SidebarKey::Left | SidebarKey::Back => changes.diff = None,
                _ => {}
            }
            return SidebarAction::None;
        }
        match key {
            SidebarKey::Up => changes.move_by(-1),
            SidebarKey::Down => changes.move_by(1),
            SidebarKey::PageUp => changes.move_by(-PAGE),
            SidebarKey::PageDown => changes.move_by(PAGE),
            SidebarKey::Home => changes.select(0),
            SidebarKey::End => changes.select(changes.items.len().saturating_sub(1)),
            SidebarKey::Enter | SidebarKey::Right => return changes.open_selected(),
            SidebarKey::Back => return SidebarAction::FocusChat,
            _ => {}
        }
        SidebarAction::None
    }
}

fn name_of(target: &str) -> &str {
    target.rsplit_once('/').map_or(target, |(_, name)| name)
}

fn step(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    current.saturating_add_signed(delta).min(len - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(target: &str) -> FileEntry {
        FileEntry {
            target: target.into(),
            is_directory: false,
        }
    }

    fn dir(target: &str) -> FileEntry {
        FileEntry {
            target: target.into(),
            is_directory: true,
        }
    }

    fn tree() -> FileTree {
        let mut tree = FileTree::default();
        tree.set_entries(vec![
            file("README.md"),
            dir("src"),
            file("src/main.rs"),
            dir("src/app"),
            file("src/app/mod.rs"),
            file("Cargo.toml"),
            dir("docs"),
        ]);
        tree
    }

    fn names(tree: &FileTree) -> Vec<String> {
        tree.rows()
            .iter()
            .map(|row| format!("{}{}", "  ".repeat(row.depth), row.name))
            .collect()
    }

    #[test]
    fn the_tree_lists_folders_first_and_starts_collapsed() {
        assert_eq!(names(&tree()), ["docs", "src", "Cargo.toml", "README.md"]);
    }

    #[test]
    fn enter_expands_and_collapses_a_folder_and_mentions_a_file() {
        let mut tree = tree();
        tree.select(1);
        assert_eq!(tree.activate(), SidebarAction::None);
        assert_eq!(
            names(&tree),
            [
                "docs",
                "src",
                "  app",
                "  main.rs",
                "Cargo.toml",
                "README.md"
            ]
        );

        tree.move_by(2);
        assert_eq!(
            tree.activate(),
            SidebarAction::Mention {
                target: "src/main.rs".into(),
                is_directory: false
            }
        );

        tree.select(1);
        tree.activate();
        assert_eq!(names(&tree), ["docs", "src", "Cargo.toml", "README.md"]);
    }

    #[test]
    fn left_closes_a_folder_or_steps_out_to_its_parent() {
        let mut tree = tree();
        tree.select(1);
        tree.expand();
        tree.expand(); // into the open folder: `app`
        tree.expand(); // open `app`
        assert_eq!(tree.selected_row().unwrap().target, "src/app");
        tree.move_by(1);
        assert_eq!(tree.selected_row().unwrap().target, "src/app/mod.rs");

        tree.collapse();
        assert_eq!(tree.selected_row().unwrap().target, "src/app");
        tree.collapse();
        assert!(!tree.selected_row().unwrap().expanded);
        tree.collapse();
        assert_eq!(tree.selected_row().unwrap().target, "src");
    }

    #[test]
    fn a_reload_keeps_open_folders_and_the_selected_path() {
        let mut tree = tree();
        tree.select(1);
        tree.activate();
        tree.select(3);
        assert_eq!(tree.selected_row().unwrap().target, "src/main.rs");

        tree.set_entries(vec![
            file("a.txt"),
            dir("src"),
            file("src/main.rs"),
            dir("src/app"),
        ]);

        assert_eq!(names(&tree), ["src", "  app", "  main.rs", "a.txt"]);
        assert_eq!(tree.selected_row().unwrap().target, "src/main.rs");
    }

    #[test]
    fn selection_stays_inside_the_list() {
        let mut tree = tree();
        tree.move_by(-5);
        assert_eq!(tree.selected, 0);
        tree.move_by(50);
        assert_eq!(tree.selected, 3);
        let mut empty = FileTree::default();
        empty.move_by(1);
        assert_eq!(empty.selected, 0);
        assert_eq!(empty.activate(), SidebarAction::None);
    }

    #[test]
    fn tabs_cycle_and_load_the_first_time_they_show() {
        let mut model = SidebarModel::default();
        assert_eq!(
            model.on_key(SidebarKey::NextTab),
            SidebarAction::Load(SidebarTab::Changes)
        );
        assert_eq!(model.tab, SidebarTab::Changes);
        model.begin_load(SidebarTab::Changes);
        assert_eq!(
            model.on_key(SidebarKey::NextTab),
            SidebarAction::Load(SidebarTab::Files)
        );
        model.begin_load(SidebarTab::Files);
        assert_eq!(model.on_key(SidebarKey::PreviousTab), SidebarAction::None);
        assert_eq!(model.tab, SidebarTab::Changes);
        assert_eq!(
            model.on_key(SidebarKey::Refresh),
            SidebarAction::Load(SidebarTab::Changes)
        );
    }

    #[test]
    fn enter_opens_a_changed_files_diff_and_left_closes_it() {
        let mut model = SidebarModel {
            tab: SidebarTab::Changes,
            ..SidebarModel::default()
        };
        model.changes.set_items(vec![
            ("a.rs".into(), ChangeKind::Modified),
            ("b.rs".into(), ChangeKind::Untracked),
        ]);
        model.on_key(SidebarKey::Down);

        assert_eq!(
            model.on_key(SidebarKey::Enter),
            SidebarAction::LoadDiff("b.rs".into())
        );
        let diff = model.changes.diff.as_ref().unwrap();
        assert_eq!(
            (diff.target.as_str(), &diff.load),
            ("b.rs", &LoadState::Loading)
        );

        model.on_key(SidebarKey::Down);
        assert_eq!(model.changes.selected, 1, "diff keys moved the list");
        assert_eq!(model.changes.diff.as_ref().unwrap().scroll, 1);

        assert_eq!(model.on_key(SidebarKey::Left), SidebarAction::None);
        assert!(model.changes.diff.is_none());
        assert_eq!(model.on_key(SidebarKey::Back), SidebarAction::FocusChat);
    }

    #[test]
    fn a_reload_closes_the_diff_of_a_file_no_longer_changed() {
        let mut changes = ChangesList::default();
        changes.set_items(vec![("a.rs".into(), ChangeKind::Modified)]);
        changes.open_selected();

        changes.set_items(vec![("a.rs".into(), ChangeKind::Modified)]);
        assert!(changes.diff.is_some());
        changes.set_items(vec![("b.rs".into(), ChangeKind::Added)]);
        assert!(changes.diff.is_none());
    }
}
