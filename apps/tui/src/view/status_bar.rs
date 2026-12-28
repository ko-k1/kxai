use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::theme::*;

/// Cells in the context meter. Deliberately short: the info line is a single
/// row shared with the working directory, which truncates to make room.
const METER_WIDTH: usize = 8;
/// One meter cell, used for both the fill and the unused track so the gauge
/// keeps an even weight across its width — only the color changes.
///
/// WHY `▬` over a full block (`█`/`░`): a full block fills the whole cell
/// height, and on a one-row bar wedged between the chat and the status line it
/// reads as a solid slab with no breathing room above or below. A rule (`─`)
/// leaves that gap but is too thin to read as a gauge.
const METER_CELL: char = '▬';
const METER_WARN_PERCENT: u8 = 75;
const METER_CRITICAL_PERCENT: u8 = 90;
/// Strength of the fill on an all-but-empty window, as a percentage of the
/// base color. The floor is high enough that the first cell still reads at a
/// glance — opacity is a secondary cue, not the difference between seen and
/// missed.
const MIN_FILL_OPACITY: u32 = 50;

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

/// `12.3K/256K`, or only `12.3K` used while the window is unknown: a
/// profile that declares no window read `0/?` (I-082 F6).
fn token_meter_text(current: u64, window: Option<u64>) -> String {
    match window.filter(|window| *window > 0) {
        Some(window) => format!("{}/{}", format_tokens(current), format_tokens(window)),
        None => format_tokens(current),
    }
}

/// Share of the context window in use, or `None` while the window size is
/// unknown. Saturates at 100 so an over-budget estimate fills the meter instead
/// of overflowing it.
fn context_percent(current: u64, window: Option<u64>) -> Option<u8> {
    let window = window.filter(|window| *window > 0)?;
    let percent = current.saturating_mul(100) / window;
    Some(percent.min(100) as u8)
}

/// Filled cells, rounded to nearest so a half-full window reads as half a
/// meter, with a floor of one cell once any context is in use.
///
/// WHY the floor: a session carries a system prompt and tool schemas before it
/// sends anything, so the estimate is never 0 in practice. Rounding alone
/// leaves the gauge blank below 1/16 of the window, which reads as "nothing
/// used" while the counts beside it say `12.3K/256K`. Taking tokens rather
/// than [`context_percent`] is what makes the floor possible — the integer
/// percent is 0 for both an empty window and a lightly used one.
fn meter_filled_cells(current: u64, window: Option<u64>) -> usize {
    let Some(window) = window.filter(|window| *window > 0) else {
        return 0;
    };
    if current == 0 {
        return 0;
    }
    // Widened: `current` is an estimate that may exceed the window, and the
    // product would otherwise saturate before the division brings it back.
    let scaled = u128::from(current) * METER_WIDTH as u128;
    let rounded = (scaled + u128::from(window) / 2) / u128::from(window);
    (rounded as usize).clamp(1, METER_WIDTH)
}

/// The hue the fill carries at full strength, stepping up as the window fills.
fn meter_base_color(percent: Option<u8>) -> Color {
    match percent {
        Some(percent) if percent >= METER_CRITICAL_PERCENT => theme().error,
        Some(percent) if percent >= METER_WARN_PERCENT => theme().warn,
        _ => theme().accent,
    }
}

/// How much of the base color shows through, ramping from [`MIN_FILL_OPACITY`]
/// on a nearly empty window to full strength at the limit.
fn fill_opacity(percent: Option<u8>) -> u32 {
    let percent = percent.unwrap_or(0) as u32;
    MIN_FILL_OPACITY + (100 - MIN_FILL_OPACITY) * percent / 100
}

/// The fill color, blended toward the bar's own background so a light window
/// reads as faint and a full one as solid.
///
/// WHY it reinforces rather than fights [`meter_base_color`]: both intensify in
/// the same direction, so pressure on the window shows up twice — as a longer,
/// hotter, more opaque fill. Terminals have no alpha channel, so this is a
/// blend against the known surface rather than real transparency; on a
/// named-color theme it degrades to the base color (see [`mix_colors`]).
fn meter_fill_color(percent: Option<u8>) -> Color {
    mix_colors(
        theme().surface,
        meter_base_color(percent),
        fill_opacity(percent),
    )
}

/// `ctx ▬▬▬▬▬▬▬▬ 12.3K/256K · cache hit 75% · spent 123K`, split into spans so
/// the used portion of the meter can carry its own color.
fn context_spans(
    current: u64,
    window: Option<u64>,
    cache_percent: Option<u8>,
    spent: u64,
    show_cache: bool,
    show_spend: bool,
) -> Vec<Span<'static>> {
    let percent = context_percent(current, window);
    let filled = meter_filled_cells(current, window);
    let muted = Style::default().fg(theme().muted);

    let cells = |count: usize| METER_CELL.to_string().repeat(count);
    let mut spans = vec![Span::styled("ctx ", muted)];
    // WHY no meter without a window: an empty bar claimed a share it
    // cannot know.
    let known = context_percent(current, window).is_some();
    if known && filled > 0 {
        spans.push(Span::styled(
            cells(filled),
            Style::default().fg(meter_fill_color(percent)),
        ));
    }
    if known && filled < METER_WIDTH {
        spans.push(Span::styled(
            cells(METER_WIDTH - filled),
            Style::default().fg(theme().border),
        ));
    }

    let mut parts = vec![token_meter_text(current, window)];
    if show_cache {
        parts.push(format!(
            "cache hit {}",
            cache_percent.map_or_else(|| "?".into(), |percent| format!("{percent}%"))
        ));
    }
    if show_spend {
        parts.push(format!("spent {}", format_tokens(spent)));
    }
    let lead = if known { " " } else { "" };
    spans.push(Span::styled(format!("{lead}{}", parts.join(" · ")), muted));
    spans
}

/// The terminal cells `spans` fill.
fn spans_width(spans: &[Span<'_>]) -> u16 {
    let cells: usize = spans
        .iter()
        .map(|span| crate::markdown::str_display_width(&span.content))
        .sum();
    u16::try_from(cells).unwrap_or(u16::MAX)
}

/// Rows the status bar takes: the location and context row, and below it,
/// in developer mode only, the connection, task, and key-hint row.
pub fn height(app: &App) -> u16 {
    1 + u16::from(app.render.ui.developer_mode)
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    draw_info_line(f, chunks[0], app);
    if app.render.ui.developer_mode {
        draw_status_line(f, chunks[1], app);
    }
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
            _ => "[r] retry now  [m] connection  [q] quit  [Esc] chat",
        }
    } else {
        match app.mode {
            Mode::TaskList => {
                "[j/k] nav  [Enter] detail  [g] graph  [c] cancel  [r] refresh  [q] quit  [Esc] chat"
            }
            Mode::TaskDetail(_) => "[Esc] chat  [g] graph  [c] cancel  [t] retry  [q] quit",
            Mode::Graph(_) => "[j/k] nav  [Enter] expand  [Esc] chat  [q] quit",
            Mode::Chat => chat_mode_hint(app),
            Mode::ManualConnect => "[Tab] switch  [Enter] port  [p] path  [Esc] back",
        }
    };

    let connection_label = if app.connection.connected {
        "Connected"
    } else if app.is_user_connecting() {
        "Connecting"
    } else {
        "Not connected"
    };
    let status_message = app.connection.status_message.trim();
    let mut status_spans = vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(connection_label, Style::default().fg(connected_color)),
    ];
    if app.connection.connected {
        let task_count = app.task.list.tasks.len();
        let running = running_task_count(&app.task.list.tasks);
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
    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(Paragraph::new(Line::from(status_spans)).block(block), area);
}

fn chat_mode_hint(app: &App) -> &'static str {
    let landing = app.chat_model().is_some_and(|chat| {
        chat.entries.is_empty()
            && !chat.agent_busy
            && chat.pending_confirmation.is_none()
            && !app.shell_pane_visible()
    });

    if landing {
        "[Enter] send  [Shift+Enter] new line  [Tab] agent  [/] commands  [!] shell  [F1] help  [Ctrl+Q] leave"
    } else {
        "[Enter] send  [/] commands  [Ctrl+Q] leave"
    }
}

fn draw_info_line(f: &mut Frame, area: Rect, app: &App) {
    let right = if let Some(chat) = app.chat_model() {
        context_spans(
            chat.estimated_context_tokens(),
            chat.context_window,
            chat.last_cache_percent(),
            chat.token_usage,
            app.overlay.show_cache,
            app.overlay.show_spend,
        )
    } else {
        context_spans(
            app.task.token_usage,
            app.connection.daemon.get_context_window(),
            None,
            app.task.token_usage,
            app.overlay.show_cache,
            app.overlay.show_spend,
        )
    };

    let block = Block::default().style(Style::default().bg(theme().surface).fg(theme().text));
    f.render_widget(block, area);

    let context_width = spans_width(&right).min(area.width);
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    let location = location_spans(
        &display_dir(&app.session.terminal_dir, home.as_deref()),
        app.session.git_head.label(),
        area.width.saturating_sub(context_width + LOCATION_GAP),
    );
    let [location_area, context_area] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(context_width)])
        .areas(area);
    f.render_widget(Paragraph::new(Line::from(location)), location_area);
    f.render_widget(
        Paragraph::new(Line::from(right).right_aligned()),
        context_area,
    );
}

/// Columns kept blank between the location and the context readout.
const LOCATION_GAP: u16 = 2;

/// `dir` with the home directory written as `~`.
pub(crate) fn display_dir(dir: &str, home: Option<&str>) -> String {
    let Some(home) = home.filter(|home| !home.is_empty()) else {
        return dir.to_string();
    };
    match dir.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with(std::path::MAIN_SEPARATOR) => format!("~{rest}"),
        _ => dir.to_string(),
    }
}

/// The working directory, then its git branch in the link colour, drawn at
/// the left end of the context row; only the directory's name once the full
/// path does not fit the `width` columns left of the context readout.
fn location_spans(dir: &str, branch: Option<&str>, width: u16) -> Vec<Span<'static>> {
    let spans = |dir: String| {
        let mut spans = vec![
            Span::raw(" "),
            Span::styled(dir, Style::default().fg(theme().muted)),
        ];
        if let Some(branch) = branch {
            spans.extend([
                Span::raw("  "),
                Span::styled(branch.to_string(), Style::default().fg(theme().link)),
            ]);
        }
        spans
    };
    let full = spans(dir.to_string());
    if spans_width(&full) <= width {
        return full;
    }
    let name = std::path::Path::new(dir).file_name().map_or_else(
        || dir.to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    spans(name)
}

pub fn draw_preferences(f: &mut Frame, area: Rect, app: &App) {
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
        value(
            "Mouse",
            app.render.mouse.mode.label().to_string(),
            app.overlay.preferences_selection == 4,
        ),
        option(
            "Copy on select",
            app.render.copy.on_select,
            app.overlay.preferences_selection == 5,
        ),
        value(
            "Clipboard",
            app.render.copy.clipboard.label().to_string(),
            app.overlay.preferences_selection == 6,
        ),
        option(
            "Developer mode (status and key-hint row)",
            app.render.ui.developer_mode,
            app.overlay.preferences_selection == 7,
        ),
        value(
            "Sidebar file icons",
            app.render.ui.file_icons.label().to_string(),
            app.overlay.preferences_selection == 8,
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
    // Tall enough for every row, centered, as wide as before.
    let height = (content.len() as u16 + 2).min(area.height);
    let popup = Rect {
        y: area.y + (area.height - height) / 2,
        height,
        ..super::centered_rect(area, 52, 40)
    };
    clear(f, popup);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup);
}

/// Tasks an agent is working on right now.
fn running_task_count(tasks: &[koteli_protocol::TaskSummary]) -> usize {
    tasks
        .iter()
        .filter(|task| task.state_category() == koteli_protocol::TaskStateCategory::Active)
        .count()
}

#[cfg(test)]
mod tests {
    fn summary(state: &str) -> koteli_protocol::TaskSummary {
        koteli_protocol::TaskSummary {
            id: "task".into(),
            description: "task".into(),
            kind: "implement".into(),
            state: state.into(),
            created_at: String::new(),
            session: None,
            parent_id: None,
            ..Default::default()
        }
    }

    #[test]
    fn the_home_directory_reads_as_a_tilde() {
        let sep = std::path::MAIN_SEPARATOR;
        let home = format!("{sep}home{sep}me");
        let project = format!("{home}{sep}src{sep}kxai");
        assert_eq!(display_dir(&home, Some(&home)), "~");
        assert_eq!(
            display_dir(&project, Some(&home)),
            format!("~{sep}src{sep}kxai")
        );
        // A sibling that merely shares the prefix keeps its full path.
        let sibling = format!("{home}2{sep}x");
        assert_eq!(display_dir(&sibling, Some(&home)), sibling);
        assert_eq!(display_dir(&project, None), project);
    }

    #[test]
    fn location_shows_the_branch_in_the_link_colour_and_shortens_when_narrow() {
        let text = |spans: &[Span<'_>]| {
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        let wide = location_spans("~/src/kxai", Some("main"), 80);
        assert_eq!(text(&wide), " ~/src/kxai  main");
        let branch = wide.iter().find(|span| span.content == "main").unwrap();
        assert_eq!(branch.style.fg, Some(theme().link));

        // Exactly the full width still fits; one column less shortens it.
        assert_eq!(
            text(&location_spans("~/src/kxai", Some("main"), 17)),
            " ~/src/kxai  main"
        );
        let narrow = location_spans("~/src/kxai", Some("main"), 16);
        assert_eq!(text(&narrow), " kxai  main");

        let outside = location_spans("/tmp/scratch", None, 80);
        assert_eq!(text(&outside), " /tmp/scratch");
    }

    /// A directory in wide characters is measured in cells: 20 characters
    /// but 26 cells do not fit in 22 columns, so it shortens to its name
    /// and keeps the branch in view.
    #[test]
    fn a_wide_directory_shortens_by_the_cells_it_fills() {
        let text = |spans: &[Span<'_>]| {
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        let dir = "~/ドキュメント/kxai";
        assert_eq!(
            text(&location_spans(dir, Some("main"), 26)),
            " ~/ドキュメント/kxai  main"
        );
        assert_eq!(text(&location_spans(dir, Some("main"), 22)), " kxai  main");
    }

    #[test]
    fn running_count_counts_the_daemons_running_state() {
        let tasks = [summary("Running"), summary("Running"), summary("Queued")];
        assert_eq!(running_task_count(&tasks), 2);
    }

    #[test]
    fn running_count_ignores_finished_and_waiting_tasks() {
        let tasks = [
            summary("Passed"),
            summary("Merged"),
            summary("Failed"),
            summary("Pending"),
        ];
        assert_eq!(running_task_count(&tasks), 0);
    }

    use super::*;
    use crate::app::{RenderPreferences, SynchronizedOutputMode};
    use ratatui::{Terminal, backend::TestBackend};

    fn context_text(
        current: u64,
        window: Option<u64>,
        cache_percent: Option<u8>,
        spent: u64,
        show_cache: bool,
        show_spend: bool,
    ) -> String {
        context_spans(
            current,
            window,
            cache_percent,
            spent,
            show_cache,
            show_spend,
        )
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
    }

    #[test]
    fn token_meter_matches_compact_display_examples() {
        assert_eq!(token_meter_text(12_300, Some(256_000)), "12.3K/256K");
        assert_eq!(token_meter_text(1_234, Some(1_000_000)), "1234/1M");
        assert_eq!(token_meter_text(123_000, Some(200_000)), "123K/200K");
        assert_eq!(token_meter_text(1_234, None), "1234");
        assert_eq!(token_meter_text(1_234, Some(0)), "1234");
    }

    /// `(filled, track)` cell counts. Both halves use `METER_CELL` and are told
    /// apart by color; the track is the only one with a fixed color, since the
    /// fill is blended per usage level.
    fn meter_split(spans: &[Span<'_>]) -> (usize, usize) {
        let (mut filled, mut track) = (0, 0);
        for span in spans {
            let cells = span
                .content
                .chars()
                .filter(|character| *character == METER_CELL)
                .count();
            if span.style.fg == Some(theme().border) {
                track += cells;
            } else {
                filled += cells;
            }
        }
        (filled, track)
    }

    #[test]
    fn context_readout_pairs_meter_with_counts() {
        assert_eq!(
            context_text(128_000, Some(256_000), Some(75), 123_000, true, true),
            "ctx ▬▬▬▬▬▬▬▬ 128K/256K · cache hit 75% · spent 123K"
        );
        assert_eq!(
            context_text(12_300, Some(256_000), None, 0, false, false),
            "ctx ▬▬▬▬▬▬▬▬ 12.3K/256K"
        );
    }

    #[test]
    fn context_meter_colors_only_the_used_portion() {
        let half = context_spans(128_000, Some(256_000), None, 0, false, false);
        assert_eq!(meter_split(&half), (4, 4));

        // An untouched window is all track, a full one is all fill.
        let empty = context_spans(0, Some(256_000), None, 0, false, false);
        assert_eq!(meter_split(&empty), (0, METER_WIDTH));

        let full = context_spans(256_000, Some(256_000), None, 0, false, false);
        assert_eq!(meter_split(&full), (METER_WIDTH, 0));
    }

    #[test]
    fn meter_fill_opacity_ramps_from_the_floor_to_full_strength() {
        assert_eq!(fill_opacity(Some(0)), MIN_FILL_OPACITY);
        assert_eq!(fill_opacity(Some(100)), 100);
        // Unknown windows render no fill at all, but must not dip below the
        // floor if they ever do.
        assert_eq!(fill_opacity(None), MIN_FILL_OPACITY);
        assert!(fill_opacity(Some(10)) < fill_opacity(Some(50)));
        assert!(fill_opacity(Some(50)) < fill_opacity(Some(90)));
    }

    #[test]
    fn meter_fill_reaches_full_strength_only_at_the_limit() {
        assert_eq!(meter_fill_color(Some(100)), meter_base_color(Some(100)));
        // Blending needs channels to interpolate; a named-color theme has none
        // and correctly falls back to the unblended base.
        if matches!(theme().surface, Color::Rgb(..)) {
            assert_ne!(meter_fill_color(Some(5)), meter_base_color(Some(5)));
        }
    }

    /// F6: with no known window the bar shows only what is used, with no
    /// meter and no `/?`.
    #[test]
    fn context_meter_shows_only_the_used_tokens_without_a_known_window() {
        assert_eq!(context_percent(1_234, None), None);
        assert_eq!(context_percent(1_234, Some(0)), None);
        assert_eq!(meter_filled_cells(1_234, None), 0);
        assert_eq!(meter_filled_cells(1_234, Some(0)), 0);
        assert_eq!(context_text(1_234, None, None, 0, false, false), "ctx 1234");
        assert_eq!(context_text(0, Some(0), None, 0, false, false), "ctx 0");
        let unknown = context_spans(1_234, None, None, 0, false, false);
        assert_eq!(meter_split(&unknown), (0, 0));
    }

    #[test]
    fn context_meter_fills_proportionally_and_saturates() {
        for (current, window, expected) in [
            // Only an untouched window is blank; any usage lights a cell, even
            // when it rounds to 0% of the window.
            (0, 100_000, 0),
            (1, 100_000, 1),
            (6_000, 100_000, 1),
            (7_000, 100_000, 1),
            (18_750, 100_000, 2),
            (50_000, 100_000, 4),
            (100_000, 100_000, METER_WIDTH),
            // An estimate past the window fills the meter rather than overflowing.
            (200_000, 100_000, METER_WIDTH),
            (u64::MAX, 100_000, METER_WIDTH),
        ] {
            assert_eq!(
                meter_filled_cells(current, Some(window)),
                expected,
                "{current}/{window} should fill {expected} cells"
            );
        }
        assert_eq!(context_percent(u64::MAX, Some(256_000)), Some(100));
    }

    #[test]
    fn context_meter_escalates_color_near_the_window_limit() {
        assert_eq!(meter_base_color(Some(0)), theme().accent);
        assert_eq!(
            meter_base_color(Some(METER_WARN_PERCENT - 1)),
            theme().accent
        );
        assert_eq!(meter_base_color(Some(METER_WARN_PERCENT)), theme().warn);
        assert_eq!(
            meter_base_color(Some(METER_CRITICAL_PERCENT - 1)),
            theme().warn
        );
        assert_eq!(
            meter_base_color(Some(METER_CRITICAL_PERCENT)),
            theme().error
        );
        assert_eq!(meter_base_color(None), theme().accent);
    }

    #[test]
    fn preferences_popup_displays_custom_render_values() {
        let mut app = App::new_disconnected();
        app.overlay.preferences_open = true;
        app.overlay.preferences_selection = 2;
        app.apply_tui_preferences(crate::app::TuiPreferences {
            render: RenderPreferences {
                fps: 73,
                synchronized_output: SynchronizedOutputMode::On,
            },
            ..app.tui_preferences()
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
