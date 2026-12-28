use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};
use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use crate::markdown;
use crate::model::chat::{AgentType, ChatModel, ChatNotification, SidePanel};
use crate::theme::*;

use super::{pad_line_to_width, wrap_line};

const USER_PREFIX: &str = "> ";
const USER_VERTICAL_PADDING: usize = 1;
const ASSISTANT_PREFIX: &str = "│  ";
const ASSISTANT_RAIL: &str = "│  ";
const NOTIFICATION_MAX_WIDTH: u16 = 54;
const NOTIFICATION_MIN_WIDTH: u16 = 18;
const NOTIFICATION_MAX_HEIGHT: u16 = 10;

/// The three styles that make up a user-message row, so the full block and the
/// sticky header always read as the same surface.
struct UserStyles {
    prefix: Style,
    content: Style,
    pane: Style,
}

fn user_styles() -> UserStyles {
    let pane = Style::default().bg(theme().user_bg);
    UserStyles {
        prefix: pane.fg(theme().accent).add_modifier(Modifier::BOLD),
        content: pane.fg(theme().text),
        pane,
    }
}

/// Background for the pinned prompt row while the pointer rests on it.
pub(super) fn sticky_hover_bg() -> Color {
    hover_bg(theme().user_bg)
}

/// Renders a single compact line of a user message for the sticky header.
/// The text is truncated to fit `width` with a `>` prefix and the user
/// background, so it reads at a glance when pinned while scrolling.
pub(super) fn render_sticky_user_line(text: &str, width: usize) -> Line<'static> {
    let styles = user_styles();
    let content_width = width.saturating_sub(USER_PREFIX.chars().count()).max(1);
    // A prompt that opens with blank lines would otherwise pin an empty row.
    let text = markdown::strip_terminal_controls(text);
    let summary = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");

    let spans = vec![
        Span::styled(USER_PREFIX, styles.prefix),
        Span::styled(markdown::ellipsize(summary, content_width), styles.content),
    ];
    let mut line = Line::from(spans).style(styles.pane);
    pad_line_to_width(&mut line, width, styles.pane);
    line
}

/// An answer as Render Blocks (ADR-0011): the same rail, with code on
/// Surfaces instead of borders.
pub(super) fn render_assistant_blocks(
    text: &str,
    avail: usize,
    mode: markdown::MarkdownRenderMode,
    rail_color: Color,
    parts: &mut crate::render::MarkdownLayoutCache,
) -> crate::render::BlockLayout {
    let width = avail
        .saturating_sub(ASSISTANT_PREFIX.chars().count())
        .max(1);
    let mut layout = parts.layout(text, width, mode, crate::render::active_profile());
    if layout.lines.is_empty() {
        layout.lines.push(crate::render::RenderedLine::default());
    }
    let prefix_style = Style::default().fg(rail_color).add_modifier(Modifier::BOLD);
    let rail_style = Style::default().fg(rail_color);
    layout.prefixed(|row| {
        if row == 0 {
            Span::styled(ASSISTANT_PREFIX, prefix_style)
        } else {
            Span::styled(ASSISTANT_RAIL, rail_style)
        }
    })
}

/// Tool output on a tool Surface (ADR-0011).
pub(super) fn render_tool_output_block(
    succeeded: bool,
    text: &str,
    avail: usize,
) -> crate::render::BlockLayout {
    use crate::render::BlockLayout;

    // Indented and set apart like a tool call's body (`tool_body_inset`).
    let (indent, width) = super::tool_calls::tool_body_inset(avail.max(4));
    let output =
        crate::render::tool_output_layout(text, succeeded, width, crate::render::active_profile());
    let blank = || BlockLayout::chrome(vec![Line::default()]);
    let mut layout = blank();
    layout.append(if indent > 0 {
        output.prefixed(|_| Span::raw(" ".repeat(indent)))
    } else {
        output
    });
    layout.append(blank());
    layout
}

/// A prompt on the user Surface (ADR-0011): the `> ` marker and padding are
/// chrome, the typed text is the projection.
pub(super) fn render_user_block(text: &str, avail: usize) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, Cell, Surface, push_grapheme, wrap_graphemes};
    use unicode_segmentation::UnicodeSegmentation;

    let styles = user_styles();
    let surface = Surface {
        bg: theme().user_bg,
        accent: None,
        header: None,
        header_fg: theme().muted,
    };
    let prefix_width = USER_PREFIX.chars().count();
    let content_width = surface
        .content_width(avail)
        .saturating_sub(prefix_width)
        .max(1);
    let mut projection = String::new();
    let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); USER_VERTICAL_PADDING];
    // WHY: prompts are pasted text; ratatui drops raw control bytes, which
    // would glue tab-separated words and leave `[31m` remnants on screen.
    for typed in markdown::strip_terminal_controls(text).split('\n') {
        let mut cells = Vec::new();
        for grapheme in typed.graphemes(true) {
            let start = projection.len();
            projection.push_str(grapheme);
            push_grapheme(
                &mut cells,
                grapheme,
                styles.content,
                start..projection.len(),
                crate::render::active_profile(),
            );
        }
        projection.push('\n');
        // Pasted text keeps its spacing: a hard wrap that trims nothing.
        for (idx, row) in wrap_graphemes(cells, content_width).into_iter().enumerate() {
            let marker = if idx == 0 {
                Cell::chrome(USER_PREFIX, styles.prefix)
            } else {
                Cell::chrome(" ".repeat(prefix_width), styles.pane)
            };
            rows.push(std::iter::once(marker).chain(row).collect());
        }
    }
    rows.extend(std::iter::repeat_with(Vec::new).take(USER_VERTICAL_PADDING));
    BlockLayout::from_rows(&surface.frame(rows, avail), projection)
}

/// A thought (ADR-0011): the heading is chrome; the body, shown or
/// collapsed, is the projection, so a search finds text in a collapsed one.
pub(super) fn render_thought_block(
    text: &str,
    avail: usize,
    duration: Option<Duration>,
    expanded: bool,
    live: Option<LiveThought>,
    parts: &mut crate::render::MarkdownLayoutCache,
) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, RenderedLine, markdown_projection};

    let mode = if duration.is_none() {
        markdown::MarkdownRenderMode::Streaming
    } else {
        markdown::MarkdownRenderMode::Final
    };
    let heading = RenderedLine::chrome(render_thought_heading(duration, expanded, live));
    if !expanded {
        return BlockLayout {
            lines: vec![heading],
            text: markdown_projection(text, mode),
        };
    }
    let width = avail.saturating_sub(ASSISTANT_RAIL.chars().count()).max(1);
    let rail_style = Style::default().fg(theme().muted);
    let mut body = parts.layout(text, width, mode, crate::render::active_profile());
    // WHY: reasoning is background, not answer. Washing each colour toward
    // muted keeps every markdown and syntax hue, unlike replacing them with
    // one grey, and fades the same in every terminal: the DIM attribute does
    // not (WezTerm draws it as a thinner font, not a fainter colour).
    for line in &mut body.lines {
        for span in &mut line.line.spans {
            span.style = thought_style(span.style);
        }
    }
    // The rail is already muted; washing it too made it disappear.
    let mut body = body.prefixed(|_| Span::styled(ASSISTANT_RAIL, rail_style));
    body.lines.insert(0, heading);
    body
}

/// Percent of the way a thought's colours move toward `theme().muted`.
const THOUGHT_WASH_PERCENT: u32 = 50;

/// `color` faded and desaturated for a thought body: mixed halfway toward the
/// theme's muted grey, so a hue stays recognisable but recedes. A palette
/// colour has no channels to mix and comes back unchanged.
fn thought_wash(color: Color) -> Color {
    match (color, theme().muted) {
        (Color::Rgb(..), muted @ Color::Rgb(..)) => mix_colors(color, muted, THOUGHT_WASH_PERCENT),
        _ => color,
    }
}

/// `style` for a thought body span: an RGB foreground (plain text counts as
/// `theme().text`) is washed; any other falls back to the terminal's DIM.
fn thought_style(style: Style) -> Style {
    let fg = style
        .fg
        .filter(|fg| *fg != Color::Reset)
        .unwrap_or(theme().text);
    match (fg, theme().muted) {
        (Color::Rgb(..), Color::Rgb(..)) => style.fg(thought_wash(fg)),
        _ => style.add_modifier(Modifier::DIM),
    }
}

/// The footer (ADR-0011): its text is selectable, so an error can be copied.
pub(super) fn render_footer_block(text: &str, avail: usize) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, push_grapheme, wrap_words};
    use unicode_segmentation::UnicodeSegmentation;

    let mut projection = String::new();
    let mut cells = Vec::new();
    for (piece, style) in footer_pieces(text) {
        for grapheme in piece.graphemes(true) {
            let start = projection.len();
            projection.push_str(grapheme);
            push_grapheme(
                &mut cells,
                grapheme,
                style,
                start..projection.len(),
                crate::render::active_profile(),
            );
        }
    }
    projection.push('\n');
    BlockLayout::from_rows(&wrap_words(cells, avail.max(1)), projection)
}

/// Rows an answer will take, estimated from its markdown source.
///
/// WHY: the transcript needs a height for every answer to size its scrollbar
/// and place the viewport, but rendering one costs syntect time; this counts
/// wrapped source lines instead. Paragraph lines are counted apart (the
/// render joins them) and blank lines not at all (the render drops them), so
/// the estimate errs both ways by a few rows; the scroll anchor absorbs that
/// when the answer renders.
pub(super) fn estimate_assistant_rows(text: &str, avail: usize) -> usize {
    let width = avail
        .saturating_sub(ASSISTANT_PREFIX.chars().count())
        .max(1);
    let code_width = width.saturating_sub(4).max(1);
    let wrapped = |line: &str, width: usize| UnicodeWidthStr::width(line).div_ceil(width).max(1);
    let mut rows = 0;
    let mut in_code = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            // Fences become the code pane's top and bottom borders.
            in_code = !in_code;
            rows += 1;
        } else if in_code {
            rows += wrapped(line, code_width);
        } else if trimmed.is_empty() {
        } else if trimmed.starts_with('#') {
            // Headings after other rows get a blank row above them.
            rows += 1 + usize::from(rows > 0);
        } else {
            rows += wrapped(trimmed, width);
        }
    }
    rows.max(1)
}

/// A thought that is still streaming: the colour-wave phase and how long it has run.
#[derive(Clone, Copy)]
pub(super) struct LiveThought {
    pub(super) phase: f64,
    pub(super) elapsed: Duration,
}

/// Thought heading row. While `live` is set the label reads "Thinking" on the
/// busy shimmer, followed by a running elapsed count.
pub(super) fn render_thought_heading(
    duration: Option<Duration>,
    expanded: bool,
    live: Option<LiveThought>,
) -> Line<'static> {
    let mut heading = vec![
        Span::styled(
            if expanded { "▼" } else { "▶" },
            Style::default().fg(theme().accent),
        ),
        // WHY two cells: the label lines up with the body under the
        // `│  ` rail, and a terminal that draws the triangle wider than its
        // cell still leaves a gap before the label.
        Span::raw("  "),
    ];
    match live {
        Some(live) => heading.extend(super::shimmer::thinking_wave_spans(
            "Thinking", live.phase, 0, 8,
        )),
        None => heading.push(Span::styled(
            "Thought",
            Style::default()
                .fg(theme().muted_light)
                .add_modifier(Modifier::BOLD),
        )),
    }
    if let Some(elapsed) = live.map(|live| live.elapsed).or(duration) {
        heading.extend([
            Span::styled(" · ", Style::default().fg(theme().muted)),
            Span::styled(
                ChatModel::format_elapsed(elapsed),
                Style::default().fg(theme().muted),
            ),
        ]);
    }
    Line::from(heading)
}

pub(super) fn render_labeled_plain_entry(
    label: &str,
    color: Color,
    text: &str,
    avail: usize,
) -> Vec<Line<'static>> {
    let prefix_width = label.chars().count() + 1;
    let content_width = avail.saturating_sub(prefix_width).max(1);
    let content_style = Style::default().fg(theme().text);

    wrap_line(
        &Line::from(Span::styled(
            markdown::strip_terminal_controls(text),
            content_style,
        )),
        content_width,
    )
    .into_iter()
    .enumerate()
    .map(|(idx, line)| {
        let mut spans = if idx == 0 {
            vec![
                Span::styled(
                    label.to_string(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ]
        } else {
            vec![Span::raw(" ".repeat(prefix_width))]
        };
        spans.extend(line.spans);
        Line::from(spans)
    })
    .collect()
}

fn render_notification_content(
    notifications: &[ChatNotification],
    width: usize,
) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }

    let mut lines = Vec::new();
    for notification in notifications.iter().rev() {
        lines.extend(wrap_line(
            &Line::from(Span::styled(
                markdown::strip_terminal_controls(&notification.text),
                Style::default().fg(theme().text),
            )),
            width,
        ));
    }

    lines
}

pub(super) fn render_notification_pane(
    f: &mut Frame,
    notifications: &[ChatNotification],
    area: Rect,
) {
    if notifications.is_empty() || area.width < 12 || area.height < 3 {
        return;
    }

    let pane_width = area
        .width
        .min(NOTIFICATION_MAX_WIDTH)
        .max(NOTIFICATION_MIN_WIDTH.min(area.width));
    let content_width = pane_width.saturating_sub(2) as usize;
    let mut content = render_notification_content(notifications, content_width);
    if content.is_empty() {
        return;
    }

    let content_cap = NOTIFICATION_MAX_HEIGHT
        .saturating_sub(2)
        .min(area.height.saturating_sub(2)) as usize;
    content.truncate(content_cap.max(1));

    let pane_height = (content.len() as u16 + 2)
        .min(NOTIFICATION_MAX_HEIGHT)
        .min(area.height);
    let top = Rect {
        x: area.x + area.width.saturating_sub(pane_width),
        y: area.y,
        width: pane_width,
        height: pane_height,
    };
    // WHY only two places: a notice that looked for room anywhere would hop
    // about as an answer streams. A full screen keeps its newest rows, where
    // an answer or an error ends, at the bottom, so there it covers the
    // oldest ones, at the top (I-105 S5).
    let bottom = Rect {
        y: area.bottom() - pane_height,
        ..top
    };
    let pane_area = if !is_blank(f, top) && is_blank(f, bottom) {
        bottom
    } else {
        top
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().muted))
        .title(" System ")
        .title_style(
            Style::default()
                .fg(theme().muted_light)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, pane_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), pane_area);
}

/// Whether nothing is written in `area`, nor a wide character just left of
/// it that it would cut in half.
fn is_blank(f: &mut Frame, area: Rect) -> bool {
    use unicode_width::UnicodeWidthStr;
    let buffer = f.buffer_mut();
    area.intersection(buffer.area).rows().all(|row| {
        let cut = row
            .x
            .checked_sub(1)
            .is_some_and(|x| buffer[(x, row.y)].symbol().width() > 1);
        !cut && row
            .positions()
            .all(|cell| buffer[cell].symbol().trim().is_empty())
    })
}

/// The widest the `/btw` panel grows.
const SIDE_PANEL_MAX_WIDTH: u16 = 76;

/// Draw the open `/btw` panel at the bottom of `area`, apart from the
/// transcript (I-094 S3): each question, then its answer as it arrives, the
/// newest rows kept when they do not fit in half the area.
pub(super) fn render_side_panel(f: &mut Frame, panel: Option<&SidePanel>, area: Rect) {
    let Some(panel) = panel else {
        return;
    };
    if area.width < 12 || area.height < 4 {
        return;
    }
    let width = area.width.min(SIDE_PANEL_MAX_WIDTH);
    let content_width = width.saturating_sub(2) as usize;
    let question_style = Style::default()
        .fg(theme().accent)
        .add_modifier(Modifier::BOLD);
    let answer_style = Style::default().fg(theme().text);
    let mut lines = Vec::new();
    let last = panel.exchanges.len().saturating_sub(1);
    for (index, exchange) in panel.exchanges.iter().enumerate() {
        lines.extend(wrap_line(
            &Line::from(Span::styled(
                format!(
                    "› {}",
                    markdown::strip_terminal_controls(&exchange.question)
                ),
                question_style,
            )),
            content_width,
        ));
        let answer = if exchange.answer.is_empty() && panel.waiting && index == last {
            "…".to_owned()
        } else {
            markdown::strip_terminal_controls(&exchange.answer)
        };
        for line in answer.lines() {
            lines.extend(wrap_line(
                &Line::from(Span::styled(line.to_owned(), answer_style)),
                content_width,
            ));
        }
    }
    let cap = (area.height / 2).max(4).saturating_sub(2) as usize;
    if lines.len() > cap {
        lines.drain(..lines.len() - cap);
    }
    let height = (lines.len() as u16 + 2).min(area.height);
    let pane_area = Rect {
        x: area.x + area.width.saturating_sub(width),
        y: area.y + area.height.saturating_sub(height),
        width,
        height,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().muted))
        .title(" btw · Esc closes ")
        .title_style(
            Style::default()
                .fg(theme().muted_light)
                .add_modifier(Modifier::BOLD),
        );
    clear(f, pane_area);
    f.render_widget(Paragraph::new(Text::from(lines)).block(block), pane_area);
}

/// The footer's text pieces and styles: the agent, then each status part.
fn footer_pieces(text: &str) -> Vec<(String, Style)> {
    // WHY: the status carries provider error text, which can embed escapes.
    let text = markdown::strip_terminal_controls(text);
    let parts: Vec<&str> = text.split('|').collect();
    let agent_name = parts.first().copied().unwrap_or("");
    let rest: &[&str] = parts.get(1..).unwrap_or(&[]);
    let agent_color = AgentType::from_name(agent_name)
        .map(|agent| agent.color())
        .unwrap_or(theme().muted);

    let mut pieces = Vec::new();
    if !agent_name.is_empty() {
        pieces.push((
            agent_name.to_string(),
            Style::default()
                .fg(agent_color)
                .add_modifier(Modifier::BOLD),
        ));
    }
    // An unknown time is empty (T-515).
    for part in rest.iter().filter(|part| !part.is_empty()) {
        pieces.push((" · ".to_string(), Style::default()));
        let is_error = part.starts_with("error") || *part == "interrupted";
        let color = if is_error {
            theme().error
        } else {
            theme().muted
        };
        pieces.push((part.to_string(), Style::default().fg(color)));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("")
    }

    fn lines_text(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    fn drawn(layout: crate::render::BlockLayout) -> Vec<Line<'static>> {
        layout.lines.into_iter().map(|line| line.line).collect()
    }

    fn render_user_message(text: &str, avail: usize) -> Vec<Line<'static>> {
        drawn(render_user_block(text, avail))
    }

    fn render_response_footer(text: &str, avail: usize) -> Vec<Line<'static>> {
        drawn(render_footer_block(text, avail))
    }

    #[test]
    fn a_prompt_sits_on_the_user_surface_with_its_marker() {
        let layout = render_user_block("hello from the user message", 12);
        let lines = &layout.lines;
        assert!(lines.len() > 3);
        // Padding rows above and below are chrome.
        assert!(lines.first().unwrap().segments.is_empty());
        assert!(lines.last().unwrap().segments.is_empty());
        for line in lines {
            assert!(!line_text(&line.line).contains("[You]"));
            let (style, columns) = line.fill.clone().expect("the Surface fills the row");
            assert_eq!(style.bg, Some(theme().user_bg));
            assert_eq!(columns.end, 12);
            assert!(
                line.line
                    .spans
                    .iter()
                    .all(|span| span.style.bg == Some(theme().user_bg))
            );
        }
        let rows = &lines[USER_VERTICAL_PADDING..lines.len() - USER_VERTICAL_PADDING];
        assert!(
            line_text(&rows[0].line)
                .trim_start()
                .starts_with(USER_PREFIX)
        );
        assert!(
            rows.iter()
                .skip(1)
                .any(|line| !line_text(&line.line).trim_start().starts_with(USER_PREFIX))
        );
        let marker = rows[0]
            .line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == USER_PREFIX)
            .unwrap();
        assert_eq!(marker.style.fg, Some(theme().accent));
        assert!(marker.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_prompt_marks_typed_lines_but_not_wrapped_rows() {
        let layout = render_user_block("alpha beta gamma\nsecond typed line", 14);
        let rows = &layout.lines[USER_VERTICAL_PADDING..layout.lines.len() - USER_VERTICAL_PADDING];
        let text: Vec<String> = rows.iter().map(|line| line_text(&line.line)).collect();
        assert!(text.len() >= 4, "{text:?}");
        let marked: Vec<usize> = text
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| line.trim_start().starts_with(USER_PREFIX).then_some(idx))
            .collect();
        assert_eq!(marked.len(), 2, "{text:?}");
        assert_eq!(marked[0], 0);
        assert_eq!(layout.text, "alpha beta gamma\nsecond typed line\n");
    }

    #[test]
    fn an_answer_uses_the_rail_in_its_agent_color() {
        let layout = render_assistant_blocks(
            "**bold** words that wrap across several lines",
            11,
            markdown::MarkdownRenderMode::Final,
            AgentType::Plan.color(),
            &mut crate::render::MarkdownLayoutCache::default(),
        );
        let lines = drawn(layout);
        let text = lines_text(&lines);
        assert!(lines.len() > 1);
        assert!(text[0].starts_with(ASSISTANT_PREFIX));
        assert!(
            text.iter()
                .skip(1)
                .all(|line| line.starts_with(ASSISTANT_RAIL))
        );
        assert!(text.join("\n").contains("bold"));
        assert!(lines.iter().all(|line| line.width() <= 11));
        let prefix = lines[0].spans[0].style;
        assert_eq!(prefix.fg, Some(theme().accent));
        assert!(prefix.add_modifier.contains(Modifier::BOLD));
        let rail = lines[1].spans[0].style;
        assert_eq!(rail.fg, Some(theme().accent));
        assert!(!rail.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn labeled_plain_entries_use_semantic_labels() {
        let tool_lines = render_labeled_plain_entry(
            "tool",
            theme().warn,
            "run command with several arguments",
            15,
        );
        let tool_text = lines_text(&tool_lines);

        assert!(tool_lines.len() > 1);
        assert!(tool_text[0].starts_with("tool "));
        assert!(
            tool_text
                .iter()
                .skip(1)
                .all(|line| line.starts_with("     "))
        );
        assert!(tool_text.iter().all(|line| !line.contains("[Tool]")));
        assert!(tool_text.iter().all(|line| !line.contains("[OK]")));
        assert!(tool_text.iter().all(|line| !line.contains("[ERR]")));

        let label_style = tool_lines[0].spans[0].style;
        assert_eq!(label_style.fg, Some(theme().warn));
        assert!(label_style.add_modifier.contains(Modifier::BOLD));

        let ok_lines = render_labeled_plain_entry("ok", theme().success, "ready", 20);
        assert!(line_text(&ok_lines[0]).starts_with("ok "));
        assert!(!line_text(&ok_lines[0]).contains("["));
    }

    #[test]
    fn plain_entries_render_terminal_output_cleanly() {
        let dirty = "col\tval \x1b[31mred\x1b[0m\n5%\r100%";
        let user = lines_text(&render_user_message(dirty, 60)).join("\n");
        let err =
            lines_text(&render_labeled_plain_entry("err", theme().error, dirty, 60)).join("\n");
        let footer = lines_text(&render_response_footer(
            &format!("Ask|m|1s|error: {dirty}"),
            60,
        ))
        .join("\n");
        for text in [&user, &err, &footer] {
            assert!(text.contains("col    val red"), "unclean: {text:?}");
            assert!(text.contains("100%"), "unclean: {text:?}");
            assert!(!text.contains("[31m") && !text.contains("5%"));
            // `\n` only joins the rendered rows here.
            assert!(!text.chars().any(|ch| ch.is_control() && ch != '\n'));
        }

        // Clean text is rendered exactly as typed.
        let plain = lines_text(&render_labeled_plain_entry(
            "ok",
            theme().success,
            "a [b] c",
            60,
        ));
        assert_eq!(plain, vec!["ok a [b] c".to_string()]);
    }

    #[test]
    fn plain_entries_wrap_emoji_sequences_within_width() {
        for text in [
            "⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️",
            "ok ✔️ ok ✔️ ok ✔️ ok ✔️ ok ✔️ ok ✔️",
            "1️⃣2️⃣3️⃣4️⃣5️⃣6️⃣7️⃣8️⃣9️⃣",
        ] {
            for avail in [9usize, 12, 13] {
                let rows = [
                    render_user_message(text, avail),
                    render_labeled_plain_entry("err", theme().error, text, avail),
                    render_response_footer(&format!("Build|m|1s|error: {text}"), avail),
                ];
                for line in rows.iter().flatten() {
                    assert!(
                        line.width() <= avail,
                        "{:?} overflows {avail}: {}",
                        line_text(line),
                        line.width()
                    );
                }
                // Nothing is dropped: every grapheme still appears once.
                let joined = lines_text(&rows[1]).join("");
                assert_eq!(
                    joined.matches(['⚠', '✔', '⃣']).count(),
                    text.matches(['⚠', '✔', '⃣']).count()
                );
            }
        }

        // Double-width CJK keeps its exact width-based wrapping.
        let lines = render_labeled_plain_entry("err", theme().error, "全角全角全角全角", 12);
        assert_eq!(lines_text(&lines), vec!["err 全角全角", "    全角全角"]);
    }

    #[test]
    fn notification_content_wraps_within_pane_width() {
        let notifications = vec![ChatNotification {
            text: "A notification message that should wrap cleanly within the pane".into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(5),
        }];

        let lines = render_notification_content(&notifications, 24);

        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| line.width() <= 24));
        assert!(line_text(&lines[0]).starts_with("A notification"));
        assert!(!lines_text(&lines).join("\n").contains("warn "));
    }

    /// The screen of `width` by 24 with `rows` written from its top and the
    /// Shift+Enter notice drawn over it, as a turn's error met it.
    fn under_a_notice(width: u16, rows: &[String]) -> Vec<String> {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let notifications = vec![ChatNotification {
            text: "This terminal sends Shift+Enter as Enter: Alt+Enter adds a line. Turn on its \
                   kitty keyboard protocol for Shift+Enter."
                .into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(5),
        }];
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        let frame = terminal
            .draw(|f| {
                let text = rows.iter().cloned().map(Line::from).collect::<Vec<_>>();
                f.render_widget(Paragraph::new(text), f.area());
                render_notification_pane(f, &notifications, f.area());
            })
            .unwrap();
        (0..24)
            .map(|y| {
                (0..width)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    /// I-105 S5: a first turn's error was covered by a notice for seconds.
    #[test]
    fn a_notice_goes_where_nothing_is_written() {
        for width in [80, 100] {
            let written = |text: &str, count| {
                let row = text.repeat(usize::from(width));
                vec![row.chars().take(width.into()).collect::<String>(); count]
            };
            let holds = |row: &String| row.contains('│') || row.contains("System");

            let error = written("error ", 4);
            let screen = under_a_notice(width, &error);
            assert_eq!(screen[..4], error, "the error is whole at {width}");
            assert!(holds(&screen[23 - 1]), "the notice is at the bottom");

            let short = vec!["hi".to_owned(); 24];
            let screen = under_a_notice(width, &short);
            assert!(holds(&screen[0]), "room at the top right is taken first");
            assert!(screen.iter().all(|row| row.starts_with("hi")));

            // Wide characters: none is cut in half by the notice's left edge.
            // The notice is 54 columns wide, so 13 of these end one column
            // into it at 80.
            let characters = usize::from(width - 54) / 2 + 1;
            let screen = under_a_notice(width, &["全".repeat(characters)]);
            assert_eq!(screen[0].matches('全').count(), characters);

            let full = written("prose ", 24);
            let screen = under_a_notice(width, &full);
            assert_eq!(screen[12..], full[12..], "a full screen's end is whole");
            assert!(holds(&screen[0]), "it covers the oldest rows");
        }
    }

    #[test]
    fn notification_content_does_not_render_countdown() {
        let notifications = vec![ChatNotification {
            text: "Token usage: 10 / 100 (10.0%)".into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(5),
        }];

        let text = lines_text(&render_notification_content(&notifications, 40)).join("\n");

        assert!(text.contains("Token usage"));
        assert!(!text.contains("00:"));
        assert!(!text.contains("info "));
        assert!(!text.contains("warn "));
        assert!(!text.contains("error "));
        assert!(!text.contains("expires"));
        assert!(!text.contains("remaining"));
    }

    #[test]
    fn response_footer_starts_with_agent_name_without_meta_label() {
        // A turn whose time is not known (T-515) shows no gap for it.
        let untimed = render_response_footer("Build|m||error: boom", 80);
        assert_eq!(lines_text(&untimed), ["Build · m · error: boom"]);

        let lines = render_response_footer("Build|tokens 10|interrupted", 80);
        let text = line_text(&lines[0]);

        assert!(text.starts_with("Build"));
        assert!(!text.contains("meta"));
        assert!(!text.contains("["));
        assert_eq!(lines[0].spans[0].style.fg, Some(AgentType::Build.color()));
        assert!(
            lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    /// What `line` shows in `columns`.
    fn shown(line: &Line<'static>, columns: std::ops::Range<u16>) -> String {
        use unicode_segmentation::UnicodeSegmentation;
        let mut column = 0u16;
        let mut out = String::new();
        for span in &line.spans {
            for grapheme in span.content.graphemes(true) {
                if columns.contains(&column) {
                    out.push_str(grapheme);
                }
                column += UnicodeWidthStr::width(grapheme) as u16;
            }
        }
        out
    }

    /// Every segment shows its projection slice; from 20 columns up (room
    /// for a thought heading or a Surface) no line passes `avail`.
    fn assert_maps_text(layout: &crate::render::BlockLayout, avail: usize) {
        for line in &layout.lines {
            let end = line
                .fill
                .as_ref()
                .map_or(line.width(), |(_, columns)| usize::from(columns.end));
            assert!(avail < 20 || end <= avail, "{line:?}");
            for segment in &line.segments {
                assert_eq!(
                    shown(&line.line, segment.columns.clone()),
                    layout.text[segment.text.clone()],
                    "{line:?}"
                );
            }
        }
    }

    #[test]
    fn every_new_entry_kind_maps_its_text_at_any_width() {
        let thought = "Plan: **check** the `cache`, then ▶️ 日本語 notes.\n\n- one\n- two";
        for avail in [1, 6, 40, 120] {
            let mut parts = crate::render::MarkdownLayoutCache::default();
            let layouts = [
                render_user_block("hello  pasted\ttext\nsecond line ▶️ 日本語", avail),
                render_thought_block(
                    thought,
                    avail,
                    Some(Duration::from_secs(2)),
                    true,
                    None,
                    &mut parts,
                ),
                render_thought_block(
                    thought,
                    avail,
                    Some(Duration::from_secs(2)),
                    false,
                    None,
                    &mut parts,
                ),
                render_footer_block("Build|3.2s|error: provider failed", avail),
                render_tool_output_block(false, "cargo test\nfailed", avail),
            ];
            for layout in &layouts {
                assert_maps_text(layout, avail);
            }
        }
    }

    #[test]
    fn a_prompt_keeps_its_spacing_and_leaves_the_marker_out_of_its_text() {
        let layout = render_user_block("a  b", 20);
        assert_eq!(layout.text, "a  b\n");
        let content = layout
            .lines
            .iter()
            .find(|line| !line.segments.is_empty())
            .unwrap();
        assert!(shown(&content.line, 0..20).contains("> a  b"));
        assert_eq!(
            shown(&content.line, content.segments[0].columns.clone()),
            "a  b"
        );
        // Padding rows above and below, each filled to the edge.
        assert!(layout.lines.first().unwrap().segments.is_empty());
        assert!(layout.lines.last().unwrap().segments.is_empty());
        for line in &layout.lines {
            let (style, columns) = line.fill.clone().expect("the Surface fills the row");
            assert_eq!(style.bg, Some(theme().user_bg));
            assert_eq!(columns.end, 20);
        }
    }

    #[test]
    fn a_collapsed_thought_shows_its_heading_but_keeps_its_text_for_search() {
        let mut parts = crate::render::MarkdownLayoutCache::default();
        let text = "Check the **cache** first.";
        let collapsed = render_thought_block(
            text,
            40,
            Some(Duration::from_secs(1)),
            false,
            None,
            &mut parts,
        );
        assert_eq!(collapsed.lines.len(), 1);
        assert!(
            collapsed.lines[0].segments.is_empty(),
            "the heading is chrome"
        );
        assert_eq!(collapsed.text, "Check the cache first.\n");
        let expanded = render_thought_block(
            text,
            40,
            Some(Duration::from_secs(1)),
            true,
            None,
            &mut parts,
        );
        assert!(expanded.lines.len() > 1);
        assert_eq!(expanded.text, collapsed.text);
    }

    #[test]
    fn a_thought_body_is_washed_but_keeps_its_colours() {
        let mut parts = crate::render::MarkdownLayoutCache::default();
        let text = "# Plan\n\nCheck **cache** and [docs](https://example.com).\n\n```rust\nlet x = 1;\n```";
        let layout = render_thought_block(
            text,
            60,
            Some(Duration::from_secs(2)),
            true,
            None,
            &mut parts,
        );
        let spans: Vec<_> = layout.lines[1..]
            .iter()
            .flat_map(|line| line.line.spans.iter().skip(1))
            .filter(|span| !span.content.trim().is_empty())
            .collect();
        assert!(!spans.is_empty());
        for line in &layout.lines[1..] {
            let rail = line
                .line
                .spans
                .first()
                .expect("every body row carries its rail");
            assert_eq!(rail.content, ASSISTANT_RAIL);
            assert_eq!(rail.style.fg, Some(theme().muted));
        }
        // WHY: the terminal's DIM attribute is drawn per terminal (WezTerm
        // thins the font instead of fading it), so the fade is in the colour.
        let width = 60 - ASSISTANT_RAIL.chars().count();
        let plain = crate::render::MarkdownLayoutCache::default().layout(
            text,
            width,
            markdown::MarkdownRenderMode::Final,
            crate::render::active_profile(),
        );
        let plain: Vec<_> = plain
            .lines
            .iter()
            .flat_map(|line| line.line.spans.iter())
            .filter(|span| !span.content.trim().is_empty())
            .collect();
        assert_eq!(plain.len(), spans.len());
        for (span, plain) in spans.iter().zip(&plain) {
            let fg = span.style.fg.expect("every body span carries a colour");
            assert!(
                ![theme().text, theme().warn, theme().link].contains(&fg),
                "{:?} keeps its full colour {fg:?}",
                span.content
            );
            assert_eq!(
                span.style.add_modifier, plain.style.add_modifier,
                "{:?} gains the terminal's DIM attribute instead of a washed colour",
                span.content
            );
        }
        let colours: std::collections::HashSet<_> =
            spans.iter().filter_map(|span| span.style.fg).collect();
        assert!(
            colours.len() > 1,
            "the body keeps its markdown and syntax hues: {colours:?}"
        );
        assert!(
            colours.contains(&thought_wash(theme().warn)),
            "the heading keeps a washed form of its colour"
        );
        assert!(
            colours.contains(&thought_wash(theme().link)),
            "the link keeps a washed form of its colour"
        );
        assert!(
            colours.contains(&thought_wash(theme().text)),
            "plain prose is washed text colour"
        );
        assert!(
            spans
                .iter()
                .any(|span| span.style.add_modifier.contains(Modifier::BOLD)),
            "emphasis survives the wash"
        );
        // The heading is not part of the washed body.
        assert_eq!(layout.lines[0].line.spans[0].style.fg, Some(theme().accent));
    }

    #[test]
    fn a_thought_wash_fades_toward_muted_and_dims_palette_colours() {
        let (Color::Rgb(tr, tg, tb), Color::Rgb(mr, mg, mb)) = (theme().text, theme().muted) else {
            panic!("the default theme is RGB");
        };
        let Color::Rgb(wr, wg, wb) = thought_wash(theme().text) else {
            panic!("an RGB colour washes to an RGB colour");
        };
        for (washed, full, muted) in [(wr, tr, mr), (wg, tg, mg), (wb, tb, mb)] {
            assert!(
                washed < full && washed > muted,
                "{washed} not between {muted} and {full}"
            );
        }
        // A palette colour has no channels to mix; the terminal dims it.
        assert_eq!(thought_wash(Color::Yellow), Color::Yellow);
        assert_eq!(
            thought_style(Style::default().fg(Color::Yellow)).add_modifier,
            Modifier::DIM
        );
        assert_eq!(
            thought_style(Style::default().fg(theme().warn)).add_modifier,
            Modifier::empty()
        );
    }

    #[test]
    fn a_footer_reads_as_its_parts_and_styles_errors() {
        let layout = render_footer_block("Build|3.2s|interrupted", 80);
        assert_eq!(layout.text, "Build · 3.2s · interrupted\n");
        let error = layout.lines[0]
            .line
            .spans
            .iter()
            .find(|span| span.content.contains("interrupted"))
            .unwrap();
        assert_eq!(error.style.fg, Some(theme().error));
        assert_eq!(render_footer_block("", 80).text, "\n");
    }
}
