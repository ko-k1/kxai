//! The right sidebar: a tab header, the opened directory, and the shown
//! tab's tree, change list, or diff. No frame: the line separator to its
//! left is its only edge.

use koteli_application::project_context::{ChangeKind, MAX_DIFF_BYTES};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::app::ChatWorkspaceRenderState;
use crate::model::sidebar::{DiffView, LoadState, SidebarModel, SidebarTab};
use crate::theme::theme;

use super::{display_width, truncate_to_width};

/// One level of a file-tree row's indent, drawn muted under the open
/// folder's arrow.
const TREE_RAIL: &str = "│ ";

/// Rows above the list: the tab header and the directory line.
const HEADER_ROWS: u16 = 2;

/// Draw the sidebar into `area` and record its hit areas.
pub(super) fn render_sidebar(
    f: &mut Frame,
    area: Rect,
    model: &mut SidebarModel,
    root_label: &str,
    focused: bool,
    render: &mut ChatWorkspaceRenderState,
) {
    f.render_widget(
        Block::default().style(Style::default().bg(theme().background)),
        area,
    );
    render.sidebar_tabs.clear();
    render.sidebar_list = Rect::default();
    // A one-column gutter on each side, like the transcript's.
    let inner = Rect {
        x: area.x.saturating_add(1),
        width: area.width.saturating_sub(2),
        ..area
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    render_tab_header(f, inner, model.tab, focused, render);
    if inner.height < HEADER_ROWS {
        return;
    }
    let subheader = match (model.tab, &model.changes.diff) {
        (SidebarTab::Changes, Some(diff)) => format!("← {}", diff.target),
        (SidebarTab::Changes, None) if model.changes.load == LoadState::Loaded => {
            match model.changes.items.len() {
                1 => "1 changed file".to_string(),
                count => format!("{count} changed files"),
            }
        }
        _ => root_label.to_string(),
    };
    f.buffer_mut().set_string(
        inner.x,
        inner.y + 1,
        truncate_to_width(&subheader, inner.width as usize),
        Style::default().fg(theme().muted),
    );

    let list = Rect {
        y: inner.y + HEADER_ROWS,
        height: inner.height - HEADER_ROWS,
        ..inner
    };
    render.sidebar_list = list;
    if list.height == 0 {
        return;
    }
    match model.tab {
        SidebarTab::Files => render_files(f, list, model, focused, render),
        SidebarTab::Changes => match model.changes.diff.as_mut() {
            Some(diff) => render_diff(f, list, diff),
            None => render_changes(f, list, model, focused, render),
        },
    }
}

fn render_tab_header(
    f: &mut Frame,
    area: Rect,
    active: SidebarTab,
    focused: bool,
    render: &mut ChatWorkspaceRenderState,
) {
    let mut x = area.x;
    for tab in SidebarTab::ALL {
        let label = tab.title();
        let width = display_width(label) as u16;
        if x + width > area.right() {
            break;
        }
        let style = if tab == active {
            Style::default()
                .fg(if focused {
                    theme().accent
                } else {
                    theme().text
                })
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(theme().muted)
        };
        f.buffer_mut().set_string(x, area.y, label, style);
        render
            .sidebar_tabs
            .push((tab, Rect::new(x, area.y, width, 1)));
        x += width + 2;
    }
}

/// Keep `selected` inside a `height`-row window starting at `scroll`.
fn scroll_to_show(scroll: usize, selected: usize, height: usize, len: usize) -> usize {
    let scroll = if selected < scroll {
        selected
    } else if selected >= scroll + height {
        selected + 1 - height
    } else {
        scroll
    };
    scroll.min(len.saturating_sub(height))
}

/// A load that has not produced rows yet, or failed.
fn render_load_state(f: &mut Frame, area: Rect, load: &LoadState, empty: &str) {
    let (text, color) = match load {
        LoadState::NotLoaded | LoadState::Loading => ("Loading…".to_string(), theme().muted),
        LoadState::Failed(error) => (error.clone(), theme().error),
        LoadState::Loaded => (empty.to_string(), theme().muted),
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(text, Style::default().fg(color))))
            .wrap(ratatui::widgets::Wrap { trim: true }),
        area,
    );
}

fn row_style(selected: bool, focused: bool) -> Style {
    if selected && focused {
        Style::default().bg(theme().selected)
    } else if selected {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
    }
}

fn render_files(
    f: &mut Frame,
    area: Rect,
    model: &SidebarModel,
    focused: bool,
    render: &mut ChatWorkspaceRenderState,
) {
    let files = &model.files;
    let rows = files.rows();
    if rows.is_empty() {
        render_load_state(f, area, &files.load, "No files");
        return;
    }
    let height = area.height as usize;
    let scroll = scroll_to_show(render.sidebar_scroll, files.selected, height, rows.len());
    render.sidebar_scroll = scroll;
    for (offset, row) in rows.iter().skip(scroll).take(height).enumerate() {
        let index = scroll + offset;
        let icon = match (row.is_directory, row.expanded) {
            (true, true) => "▾ ",
            (true, false) => "▸ ",
            _ => "  ",
        };
        // WHY a rail per level: like an expanded thought's rail, it shows
        // which open folder a row belongs to; each `│` sits under its
        // folder's arrow, since every ancestor of a shown row is open.
        let indent = TREE_RAIL.repeat(row.depth);
        let name_style = if row.is_directory {
            Style::default()
                .fg(theme().accent_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme().text)
        };
        let text = truncate_to_width(&format!("{indent}{icon}{}", row.name), area.width as usize);
        let y = area.y + offset as u16;
        let style = row_style(index == files.selected, focused);
        f.buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), style);
        let prefix = (indent.len() + icon.len()).min(text.len());
        // WHY the boundary check: a cut row may end inside the icon.
        let prefix = if text.is_char_boundary(prefix) {
            prefix
        } else {
            0
        };
        let (lead, name) = text.split_at(prefix);
        f.buffer_mut().set_string(
            area.x,
            y,
            lead,
            Style::default().fg(theme().muted).patch(style),
        );
        f.buffer_mut().set_string(
            area.x + display_width(lead) as u16,
            y,
            name,
            name_style.patch(style),
        );
    }
}

fn change_color(kind: ChangeKind) -> Color {
    let colors = theme();
    match kind {
        ChangeKind::Modified | ChangeKind::TypeChanged => colors.warn,
        ChangeKind::Added => colors.success,
        ChangeKind::Deleted | ChangeKind::Conflicted => colors.error,
        ChangeKind::Renamed | ChangeKind::Copied => colors.accent,
        ChangeKind::Untracked => colors.accent_alt,
    }
}

fn render_changes(
    f: &mut Frame,
    area: Rect,
    model: &SidebarModel,
    focused: bool,
    render: &mut ChatWorkspaceRenderState,
) {
    let changes = &model.changes;
    if changes.items.is_empty() {
        render_load_state(f, area, &changes.load, "No changes");
        return;
    }
    let height = area.height as usize;
    let scroll = scroll_to_show(
        render.sidebar_scroll,
        changes.selected,
        height,
        changes.items.len(),
    );
    render.sidebar_scroll = scroll;
    for (offset, (target, kind)) in changes.items.iter().skip(scroll).take(height).enumerate() {
        let index = scroll + offset;
        let y = area.y + offset as u16;
        let style = row_style(index == changes.selected, focused);
        f.buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), style);
        // Name first, then its folder dimmed, as editors list changes.
        let (dir, name) = target.rsplit_once('/').unwrap_or(("", target));
        let spans = vec![
            Span::styled(
                format!("{:<3}", kind.marker()),
                Style::default()
                    .fg(change_color(*kind))
                    .add_modifier(Modifier::BOLD)
                    .patch(style),
            ),
            Span::styled(
                name.to_string(),
                Style::default().fg(theme().text).patch(style),
            ),
            Span::styled(
                if dir.is_empty() {
                    String::new()
                } else {
                    format!("  {dir}")
                },
                Style::default().fg(theme().muted).patch(style),
            ),
        ];
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

fn diff_line_style(line: &str) -> Style {
    let colors = theme();
    if line.starts_with("+++") || line.starts_with("---") {
        Style::default().fg(colors.muted)
    } else if line.starts_with('+') {
        Style::default().fg(colors.success).bg(colors.diff_add_bg)
    } else if line.starts_with('-') {
        Style::default().fg(colors.error).bg(colors.diff_remove_bg)
    } else if line.starts_with("@@") {
        Style::default().fg(colors.accent)
    } else if line.starts_with(' ') {
        Style::default().fg(colors.text)
    } else {
        // `diff --git`, `index`, `new file mode`, and the like.
        Style::default().fg(colors.muted)
    }
}

fn render_diff(f: &mut Frame, area: Rect, diff: &mut DiffView) {
    if diff.lines.is_empty() {
        render_load_state(f, area, &diff.load, "No textual difference");
        return;
    }
    let mut lines: Vec<(String, Style)> = diff
        .lines
        .iter()
        .map(|line| (line.replace('\t', "    "), diff_line_style(line)))
        .collect();
    if diff.truncated {
        lines.push((
            format!("… cut at {} KiB", MAX_DIFF_BYTES / 1024),
            Style::default().fg(theme().muted),
        ));
    }
    let height = area.height as usize;
    // WHY write back: End jumps past the last line; clamping here keeps the
    // next Up one line, not dozens of no-op presses.
    diff.scroll = diff.scroll.min(lines.len().saturating_sub(height));
    for (offset, (text, style)) in lines.iter().skip(diff.scroll).take(height).enumerate() {
        let y = area.y + offset as u16;
        f.buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), *style);
        f.buffer_mut().set_string(
            area.x,
            y,
            truncate_to_width(text, area.width as usize),
            *style,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::sidebar::FileEntry;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    fn draw(
        model: &mut SidebarModel,
        width: u16,
        height: u16,
    ) -> (Buffer, ChatWorkspaceRenderState) {
        let mut render = ChatWorkspaceRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let buffer = terminal
            .draw(|f| {
                render_sidebar(
                    f,
                    Rect::new(0, 0, width, height),
                    model,
                    "~/src/project",
                    true,
                    &mut render,
                );
            })
            .unwrap()
            .buffer
            .clone();
        (buffer, render)
    }

    fn rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn files_show_tabs_the_opened_directory_and_the_tree() {
        let mut model = SidebarModel::default();
        model.files.set_entries(vec![
            FileEntry {
                target: "src".into(),
                is_directory: true,
            },
            FileEntry {
                target: "src/main.rs".into(),
                is_directory: false,
            },
            FileEntry {
                target: "README.md".into(),
                is_directory: false,
            },
        ]);
        model.files.activate();

        let (buffer, render) = draw(&mut model, 30, 6);

        assert_eq!(
            rows(&buffer)[..5],
            [
                " Files  Changes",
                " ~/src/project",
                " ▾ src",
                " │   main.rs",
                "   README.md",
            ]
        );
        assert_eq!(
            render.sidebar_tabs[1],
            (SidebarTab::Changes, Rect::new(8, 0, 7, 1))
        );
        assert_eq!(render.sidebar_list, Rect::new(1, 2, 28, 4));
    }

    #[test]
    fn nested_open_folders_draw_one_rail_per_level_under_their_arrows() {
        let entry = |target: &str, is_directory| FileEntry {
            target: target.into(),
            is_directory,
        };
        let mut model = SidebarModel::default();
        model.files.set_entries(vec![
            entry("src", true),
            entry("src/app", true),
            entry("src/app/mod.rs", false),
            entry("src/main.rs", false),
        ]);
        model.files.activate(); // open src
        model.files.move_by(1);
        model.files.activate(); // open src/app

        let (buffer, _) = draw(&mut model, 30, 7);

        assert_eq!(
            rows(&buffer)[2..6],
            [" ▾ src", " │ ▾ app", " │ │   mod.rs", " │   main.rs"]
        );
        // Muted like the thought rail, so it recedes behind the names.
        assert_eq!(buffer[(1, 4)].fg, theme().muted);
        assert_eq!(buffer[(3, 4)].fg, theme().muted);
    }

    #[test]
    fn changes_list_marks_each_file_and_a_failure_shows_its_reason() {
        let mut model = SidebarModel {
            tab: SidebarTab::Changes,
            ..SidebarModel::default()
        };
        model.changes.set_items(vec![
            ("src/app.rs".into(), ChangeKind::Modified),
            ("new.txt".into(), ChangeKind::Untracked),
        ]);

        let (buffer, _) = draw(&mut model, 30, 5);
        let shown = rows(&buffer);
        assert_eq!(shown[1], " 2 changed files");
        assert_eq!(shown[2], " M  app.rs  src");
        assert_eq!(shown[3], " ?? new.txt");

        model.changes.load = LoadState::Failed("not a git repository".into());
        model.changes.items.clear();
        let (buffer, _) = draw(&mut model, 30, 5);
        assert_eq!(rows(&buffer)[2], " not a git repository");
    }

    #[test]
    fn a_long_list_scrolls_to_keep_the_selection_in_view() {
        let mut model = SidebarModel::default();
        model.files.set_entries(
            (0..20)
                .map(|index| FileEntry {
                    target: format!("file{index:02}.txt"),
                    is_directory: false,
                })
                .collect(),
        );
        model.files.select(15);

        let (buffer, render) = draw(&mut model, 30, 6);

        assert_eq!(render.sidebar_scroll, 12);
        assert_eq!(rows(&buffer)[5], "   file15.txt");
    }

    #[test]
    fn a_diff_is_coloured_by_line_kind_and_says_when_it_was_cut() {
        let mut model = SidebarModel {
            tab: SidebarTab::Changes,
            ..SidebarModel::default()
        };
        model
            .changes
            .set_items(vec![("a.rs".into(), ChangeKind::Modified)]);
        model.changes.open_selected();
        let diff = model.changes.diff.as_mut().unwrap();
        diff.lines = vec!["@@ -1 +1 @@".into(), "-old".into(), "+new".into()];
        diff.truncated = true;
        diff.load = LoadState::Loaded;

        let (buffer, _) = draw(&mut model, 30, 7);
        let shown = rows(&buffer);

        assert_eq!(shown[1], " ← a.rs");
        assert_eq!(
            &shown[2..6],
            [" @@ -1 +1 @@", " -old", " +new", " … cut at 256 KiB"]
        );
        assert_eq!(buffer[(1, 4)].fg, theme().success);
        assert_eq!(buffer[(1, 3)].fg, theme().error);
    }
}
