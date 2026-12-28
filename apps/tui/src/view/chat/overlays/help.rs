//! The help and about overlays.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use crate::model::chat::{ChatModel, SLASH_COMMANDS};
use crate::theme::*;

/// One row of the help pane before it is laid out to a width.
pub(super) enum HelpRow {
    Blank,
    Header(&'static str),
    Key(&'static str, &'static str),
}

pub(super) fn help_rows() -> Vec<HelpRow> {
    use HelpRow::{Blank, Header, Key};
    let mut rows = vec![
        Blank,
        Header(" Keyboard Shortcuts"),
        Key("F1", "Toggle this help"),
        Key("Esc", "Close help"),
        Key("Ctrl+Q", "Leave koteli; a running turn goes on"),
        Key("Ctrl+C", "Copy the selection; twice with none: leave"),
        Key("↑ / ↓  PgUp / PgDn", "Scroll this help while it is open"),
        Key("Enter", "Send (into the running turn)"),
        Key("Shift+Enter", "New line"),
        Key("Tab", "Rotate agent (slash: complete command)"),
        Key("↑ / ↓", "Navigate history / command list"),
        Key("↑ (empty)", "Edit the last waiting message"),
        Key("PgUp / PgDn", "Scroll chat"),
        Key("Ctrl+End", "Jump to latest (or click ↓ latest)"),
        Key("Ctrl+F", "Find in the transcript"),
        Key("Ctrl+O", "Transcript mode (keyboard)"),
        Blank,
        Header(" Composer"),
        Key("Ctrl+A / Ctrl+E", "Line start / end (also Home / End)"),
        Key("Alt+B / Alt+F", "Word back / forward (also Ctrl+← / →)"),
        Key("Ctrl+U", "Delete to line start (the whole line at its end)"),
        Key("Alt+⌫ / Alt+D", "Delete word back / forward"),
        Key("Ctrl+D / Delete", "Delete the character under the cursor"),
        Key(
            "Ctrl+Y / Ctrl+T",
            "Paste the last deletion / swap characters",
        ),
        Key(
            "Ctrl+R",
            "Search sent messages (again or ↑: older, ↓: newer)",
        ),
        Key("Ctrl+N / Ctrl+P", "Next / previous in the command list"),
        Blank,
        Header(" Transcript Mode"),
        Key("j / k", "Move the cursor row"),
        Key("g / G", "Top / bottom"),
        Key("Ctrl+D / U", "Half a page down / up"),
        Key("v / y", "Select rows / copy"),
        Key("/  n / N", "Find, next / previous match"),
        Key("Esc", "Clear selection, then close"),
        Blank,
        Header(" Terminal Pane"),
        Key("!", "Open and focus the terminal from empty input"),
        Key("Ctrl+X", "Hide the terminal (the shell keeps running)"),
        Key("Ctrl+J / Ctrl+K", "Focus the terminal / back to chat"),
        Key("Alt+Shift+↑ / ↓", "Grow / shrink the terminal"),
        Key("Drag a separator", "Resize the terminal or sidebar"),
        Blank,
        Header(" Sidebar"),
        Key("Ctrl+B", "Show / hide the sidebar"),
        Key("Ctrl+L / Ctrl+H", "Focus the sidebar / back to chat"),
        Key("Tab  1 / 2", "Next tab / Files / Changes"),
        Key("Enter", "Open a folder or diff; mention a file"),
        Key("r  Esc", "Reload / back to chat"),
        Key("Alt+Shift+← / →", "Widen / narrow the sidebar"),
        Blank,
        Header(" Slash Commands"),
    ];
    rows.extend(
        SLASH_COMMANDS
            .iter()
            .map(|command| Key(command.name, command.description)),
    );
    rows
}

/// Split `text` into lines of at most `width` columns at spaces; a word
/// longer than `width` gets a line of its own.
pub(super) fn wrap_help_text(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let needed = if line.is_empty() {
            word.width()
        } else {
            line.width() + 1 + word.width()
        };
        if needed > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

/// The help laid out to `width` columns: the key column is as wide as the
/// longest key, and a description that does not fit wraps under itself.
fn help_lines(width: usize) -> Vec<Line<'static>> {
    use unicode_width::UnicodeWidthStr;
    const INDENT: usize = 2;
    const GAP: usize = 2;
    let rows = help_rows();
    let key_width = rows
        .iter()
        .filter_map(|row| match row {
            HelpRow::Key(key, _) => Some(key.width()),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    // WHY a floor: on a very narrow pane the description keeps some room,
    // and the key, not the text, is what wraps out of its column.
    let description_width = width.saturating_sub(INDENT + key_width + GAP).max(12);
    let hanging = " ".repeat(INDENT + key_width + GAP);
    let mut lines = Vec::new();
    for row in rows {
        match row {
            HelpRow::Blank => lines.push(Line::from("")),
            HelpRow::Header(text) => lines.push(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD),
            ))),
            HelpRow::Key(key, description) => {
                let pad = " ".repeat(key_width - key.width() + GAP);
                for (index, part) in wrap_help_text(description, description_width)
                    .into_iter()
                    .enumerate()
                {
                    let lead = if index == 0 {
                        Span::styled(
                            format!("{}{key}{pad}", " ".repeat(INDENT)),
                            Style::default().fg(theme().accent),
                        )
                    } else {
                        Span::raw(hanging.clone())
                    };
                    lines.push(Line::from(vec![
                        lead,
                        Span::styled(part, Style::default().fg(theme().text)),
                    ]));
                }
            }
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " ↑ / ↓ to scroll · click anywhere or press esc to close",
        Style::default().fg(theme().muted),
    )));
    lines
}

/// The help pane: most of the area, scrolled by `chat.help_scroll`, which
/// is clamped here to the last screenful.
pub(super) fn render_help_overlay(
    f: &mut Frame,
    chat: &mut ChatModel,
    help_area: &mut Rect,
    area: Rect,
) {
    let width = area.width.saturating_sub(4).min(96);
    let height = area.height.saturating_sub(2);
    let popup_area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    *help_area = popup_area;

    let inner_width = width.saturating_sub(2) as usize;
    let inner_height = height.saturating_sub(2) as usize;
    let content = help_lines(inner_width);
    let last = content.len().saturating_sub(inner_height);
    chat.help_scroll = chat.help_scroll.min(last);
    let more = if chat.help_scroll < last {
        format!(" ↓ {} more ", last - chat.help_scroll)
    } else {
        String::new()
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Help ")
        .title_bottom(Line::from(more).right_aligned())
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .scroll((chat.help_scroll as u16, 0)),
        popup_area,
    );
}

const REPOSITORY_URL: &str = "https://github.com/ko-k1/kxai";

/// The workspace license; this crate's manifest does not inherit it.
const LICENSE: &str = "MIT";

/// The About pane: what Koteli is, which build is running, and where to get
/// help, centred in the pane.
pub(super) fn render_about_overlay(f: &mut Frame, area: Rect) {
    fn row(label: &str, value: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {label:<10}"), Style::default().fg(theme().muted)),
            Span::styled(value.to_string(), Style::default().fg(theme().text)),
        ])
    }

    let content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Koteli",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "  AI orchestration runtime",
            Style::default().fg(theme().muted_light),
        )),
        Line::from(""),
        row("Version", env!("CARGO_PKG_VERSION")),
        row("License", LICENSE),
        Line::from(""),
        Line::from(Span::styled(
            "  Support",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        row("Source", REPOSITORY_URL),
        row("Issues", &format!("{REPOSITORY_URL}/issues")),
        row("Help", "Press F1 for shortcuts"),
        Line::from(""),
        Line::from(Span::styled(
            "  Click anywhere or press esc to close",
            Style::default().fg(theme().muted),
        )),
    ];

    let width = 60.min(area.width);
    let height = (content.len() as u16 + 2).min(area.height);
    let popup_area = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" About ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}
