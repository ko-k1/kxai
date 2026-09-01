use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::theme::*;

fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        let value = format!("{:.1}", n as f64 / 1_000_000.0);
        format!("{}M", value.strip_suffix(".0").unwrap_or(&value))
    } else if n >= 100_000 {
        format!("{}K", n / 1_000)
    } else if n >= 10_000 {
        let value = format!("{:.1}", n as f64 / 1_000.0);
        format!("{}K", value.strip_suffix(".0").unwrap_or(&value))
    } else {
        n.to_string()
    }
}

fn token_meter_text(current: u64, window: Option<u64>) -> String {
    let window = window.map(format_tokens).unwrap_or_else(|| "?".into());
    format!("{}/{window}", format_tokens(current))
}

fn token_status_text(
    current: u64,
    window: Option<u64>,
    cache_percent: Option<u8>,
    spent: u64,
    show_cache: bool,
    show_spend: bool,
) -> String {
    let mut parts = vec![format!("{} tokens", token_meter_text(current, window))];
    if show_cache {
        parts.push(format!(
            "cache hit {}",
            cache_percent.map_or_else(|| "?".into(), |percent| format!("{percent}%"))
        ));
    }
    if show_spend {
        parts.push(format!("spent {}", format_tokens(spent)));
    }
    parts.join(" · ")
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    draw_info_line(f, chunks[0], app);
    draw_status_line(f, chunks[1], app);
}

fn draw_status_line(f: &mut Frame, area: Rect, app: &App) {
    let connected_color = if app.connection.connected {
        theme().success
    } else {
        theme().warn
    };
    let mode_hint = if !app.connection.connected && app.mode != Mode::Chat {
        match app.mode {
            Mode::ManualConnect => "[Tab] switch  [Enter] port  [p] path  [Esc] back",
            _ => "[r] retry now  [m] connection  [i] chat  [q] quit",
        }
    } else {
        match app.mode {
            Mode::TaskList => {
                "[j/k] nav  [Enter] detail  [n] new  [g] graph  [c] cancel  [r] refresh  [i] chat  [q] quit"
            }
            Mode::TaskDetail(_) => "[Esc] back  [g] graph  [c] cancel  [t] retry  [q] quit",
            Mode::Graph(_) => "[j/k] nav  [Enter] expand  [Esc] back",
            Mode::Submit => "[Tab] switch  [Enter] submit  [Esc] back",
            Mode::Chat => chat_mode_hint(app),
            Mode::ManualConnect => "[Tab] switch  [Enter] port  [p] path  [Esc] back",
        }
    };

    let connection_label = if app.connection.connected {
        "Connected"
    } else if app.is_user_connecting() {
        "Connecting"
    } else {
        "Looking for daemon"
    };
    let status_message = app.connection.status_message.trim();
    let mut status_spans = vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(connection_label, Style::default().fg(connected_color)),
    ];
    if app.connection.connected {
        let task_count = app.task.list.tasks.len();
        let running = app
            .task
            .list
            .tasks
            .iter()
            .filter(|t| t.state == "running" || t.state == "in_progress")
            .count();
        status_spans.extend([
            Span::raw(" | "),
            Span::styled(
                format!("Tasks: {task_count}"),
                Style::default().fg(theme().text),
            ),
            Span::raw(" | "),
            Span::styled(
                format!("Running: {running}"),
                Style::default().fg(theme().accent),
            ),
        ]);
    }
    status_spans.extend([
        Span::raw(" "),
        Span::styled(mode_hint, Style::default().fg(theme().muted)),
    ]);
    if app.connection.connected && !status_message.is_empty() && status_message != connection_label
    {
        status_spans.push(Span::raw(" "));
        status_spans.push(Span::styled(
            status_message.to_string(),
            Style::default().fg(theme().muted),
        ));
    }
    let status = Line::from(status_spans);
    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(Paragraph::new(status).block(block), area);
}

fn chat_mode_hint(app: &App) -> &'static str {
    let landing = app.chat_model().is_some_and(|chat| {
        chat.entries.is_empty()
            && !chat.agent_busy
            && chat.pending_confirmation.is_none()
            && !app.shell_pane_visible()
    });

    if landing {
        "[Enter] send  [Shift+Enter] new line  [Tab] agent  [/] commands  [!] shell  [F1] help  [Esc] back"
    } else {
        "[Enter] send  [Esc] back  [/] commands"
    }
}

fn draw_info_line(f: &mut Frame, area: Rect, app: &App) {
    let token_text = if let Some(chat) = app.chat_model() {
        token_status_text(
            chat.estimated_context_tokens(),
            chat.context_window,
            chat.last_cache_percent(),
            chat.token_usage,
            app.overlay.show_cache,
            app.overlay.show_spend,
        )
    } else {
        token_status_text(
            app.task.token_usage,
            app.connection.daemon.get_context_window(),
            None,
            app.task.token_usage,
            app.overlay.show_cache,
            app.overlay.show_spend,
        )
    };

    let dir = &app.session.terminal_dir;

    let left_width = dir.chars().count() as u16;
    let right_width = token_text.chars().count() as u16;

    let left = Span::styled(dir.clone(), Style::default().fg(theme().muted));
    let right = Span::styled(token_text, Style::default().fg(theme().muted));
    let padding = area.width.saturating_sub(left_width + right_width + 2);

    let line = if padding > 0 {
        Line::from(vec![left, Span::raw(" ".repeat(padding as usize)), right])
    } else {
        Line::from(vec![
            Span::styled(
                dir.chars()
                    .take(area.width.saturating_sub(right_width + 3) as usize)
                    .collect::<String>(),
                Style::default().fg(theme().muted),
            ),
            Span::raw(" "),
            right,
        ])
    };

    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(Paragraph::new(line).block(block), area);
}

pub fn draw_preferences(f: &mut Frame, area: Rect, app: &App) {
    let popup = super::centered_rect(area, 52, 40);
    let option = |label: &str, enabled: bool, selected: bool| {
        Line::from(vec![
            Span::styled(
                if selected { "  > " } else { "    " },
                Style::default().fg(theme().accent),
            ),
            Span::styled(
                if enabled { "[x] " } else { "[ ] " },
                Style::default().fg(theme().accent),
            ),
            Span::styled(
                label.to_string(),
                Style::default().fg(theme().text).add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::default()
                }),
            ),
        ])
    };
    let value = |label: &str, value: String, selected: bool| {
        Line::from(vec![
            Span::styled(
                if selected { "  > " } else { "    " },
                Style::default().fg(theme().accent),
            ),
            Span::styled(
                format!("{label}: "),
                Style::default().fg(theme().text).add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::default()
                }),
            ),
            Span::styled(value, Style::default().fg(theme().accent)),
        ])
    };
    let content = vec![
        Line::from(""),
        option(
            "Cache hit percentage",
            app.overlay.show_cache,
            app.overlay.preferences_selection == 0,
        ),
        option(
            "Cumulative token spend",
            app.overlay.show_spend,
            app.overlay.preferences_selection == 1,
        ),
        value(
            "Frame rate",
            format!("{} FPS", app.render.preferences.fps),
            app.overlay.preferences_selection == 2,
        ),
        value(
            "Synchronized output",
            app.render
                .preferences
                .synchronized_output
                .label()
                .to_string(),
            app.overlay.preferences_selection == 3,
        ),
        Line::from(""),
        Line::from(Span::styled(
            "  ↑/↓ or j/k select · Enter/Space change · Esc close",
            Style::default().fg(theme().muted),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Preferences ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );
    clear(f, popup);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{RenderPreferences, SynchronizedOutputMode};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn token_meter_matches_compact_display_examples() {
        assert_eq!(token_meter_text(12_300, Some(256_000)), "12.3K/256K");
        assert_eq!(token_meter_text(1_234, Some(1_000_000)), "1234/1M");
        assert_eq!(token_meter_text(123_000, Some(200_000)), "123K/200K");
        assert_eq!(token_meter_text(1_234, None), "1234/?");
        assert_eq!(
            token_status_text(12_300, Some(256_000), Some(75), 123_000, true, true),
            "12.3K/256K tokens · cache hit 75% · spent 123K"
        );
    }

    #[test]
    fn preferences_popup_displays_custom_render_values() {
        let mut app = App::new_disconnected();
        app.overlay.preferences_open = true;
        app.overlay.preferences_selection = 2;
        app.apply_render_preferences(RenderPreferences {
            fps: 73,
            synchronized_output: SynchronizedOutputMode::On,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        terminal
            .draw(|frame| draw_preferences(frame, frame.area(), &app))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rendered = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Preferences"));
        assert!(rendered.contains("Frame rate: 73 FPS"));
        assert!(rendered.contains("Synchronized output: On"));
    }
}
