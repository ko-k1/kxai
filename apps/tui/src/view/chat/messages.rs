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
use crate::model::chat::{AgentType, ChatModel, ChatNotification};
use crate::theme::*;

use super::{pad_line_to_width, truncate_to_width, wrap_line, wrap_line_raw};

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
const USER_HORIZONTAL_PADDING: usize = 1;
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

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
pub(super) fn render_user_message(text: &str, avail: usize) -> Vec<Line<'static>> {
    let prefix_width = USER_PREFIX.chars().count();
    let horizontal_padding = if avail > prefix_width + USER_HORIZONTAL_PADDING * 2 {
        USER_HORIZONTAL_PADDING
    } else {
        0
    };
    let content_width = avail
        .saturating_sub(prefix_width + horizontal_padding * 2)
        .max(1);
    let UserStyles {
        prefix: prefix_style,
        content: content_style,
        pane: pane_style,
    } = user_styles();

    let mut lines = Vec::new();
    for _ in 0..USER_VERTICAL_PADDING {
        lines.push(Line::from(Span::styled(" ".repeat(avail), pane_style)).style(pane_style));
    }

    // WHY: prompts are pasted text; ratatui drops raw control bytes, which
    // would glue tab-separated words and leave `[31m` remnants on screen.
    let text = markdown::strip_terminal_controls(text);
    for typed_line in text.split('\n') {
        lines.extend(
            wrap_line_raw(
                &Line::from(Span::styled(typed_line.to_string(), content_style)),
                content_width,
            )
            .into_iter()
            .enumerate()
            .map(|(idx, line)| {
                let mut spans = Vec::new();
                if horizontal_padding > 0 {
                    spans.push(Span::styled(" ".repeat(horizontal_padding), pane_style));
                }
                if idx == 0 {
                    spans.push(Span::styled(USER_PREFIX, prefix_style));
                } else {
                    spans.push(Span::styled(" ".repeat(prefix_width), pane_style));
                }
                spans.extend(line.spans);
                let mut line = Line::from(spans).style(pane_style);
                pad_line_to_width(&mut line, avail, pane_style);
                line
            }),
        );
    }

    for _ in 0..USER_VERTICAL_PADDING {
        lines.push(Line::from(Span::styled(" ".repeat(avail), pane_style)).style(pane_style));
    }

    lines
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
        Span::styled(truncate_to_width(summary, content_width), styles.content),
    ];
    let mut line = Line::from(spans).style(styles.pane);
    pad_line_to_width(&mut line, width, styles.pane);
    line
}

fn prefix_rich_line(
    prefix: &'static str,
    prefix_style: Style,
    line: Line<'static>,
) -> Line<'static> {
    let style = line.style;
    let mut spans = vec![Span::styled(prefix, prefix_style)];
    spans.extend(line.spans);
    Line::from(spans).style(style)
}

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
pub(super) fn render_assistant_message(
    text: &str,
    avail: usize,
    mode: markdown::MarkdownRenderMode,
    blocks: &mut markdown::MarkdownBlockCache,
) -> Vec<Line<'static>> {
    let markdown_width = avail
        .saturating_sub(ASSISTANT_PREFIX.chars().count())
        .max(1);
    let mut lines = blocks.render(
        text,
        markdown::MarkdownRenderOptions {
            max_width: Some(markdown_width),
            mode,
        },
    );
    if lines.is_empty() {
        lines.push(Line::from(""));
    }

    let prefix_style = Style::default()
        .fg(theme().success)
        .add_modifier(Modifier::BOLD);
    let rail_style = Style::default().fg(theme().success);

    lines
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            if idx == 0 {
                prefix_rich_line(ASSISTANT_PREFIX, prefix_style, line)
            } else {
                prefix_rich_line(ASSISTANT_RAIL, rail_style, line)
            }
        })
        .collect()
}

/// An answer as Render Blocks (ADR-0011): the same rail, with code on
/// Surfaces instead of borders.
#[cfg(feature = "render-blocks")]
pub(super) fn render_assistant_blocks(
    text: &str,
    avail: usize,
    mode: markdown::MarkdownRenderMode,
    parts: &mut crate::render::MarkdownLayoutCache,
) -> crate::render::BlockLayout {
    let width = avail
        .saturating_sub(ASSISTANT_PREFIX.chars().count())
        .max(1);
    let mut layout = parts.layout(
        text,
        width,
        mode,
        crate::render::TerminalWidthProfile::default(),
    );
    if layout.lines.is_empty() {
        layout.lines.push(crate::render::RenderedLine::default());
    }
    let prefix_style = Style::default()
        .fg(theme().success)
        .add_modifier(Modifier::BOLD);
    let rail_style = Style::default().fg(theme().success);
    layout.prefixed(|row| {
        if row == 0 {
            Span::styled(ASSISTANT_PREFIX, prefix_style)
        } else {
            Span::styled(ASSISTANT_RAIL, rail_style)
        }
    })
}

/// Tool output on a tool Surface (ADR-0011).
#[cfg(feature = "render-blocks")]
pub(super) fn render_tool_output_block(
    succeeded: bool,
    text: &str,
    avail: usize,
) -> crate::render::BlockLayout {
    crate::render::tool_output_layout(
        text,
        succeeded,
        avail.max(4),
        crate::render::TerminalWidthProfile::default(),
    )
}

/// A prompt on the user Surface (ADR-0011): the `> ` marker and padding are
/// chrome, the typed text is the projection.
#[cfg(feature = "render-blocks")]
pub(super) fn render_user_block(text: &str, avail: usize) -> crate::render::BlockLayout {
    use crate::render::{
        BlockLayout, Cell, Surface, TerminalWidthProfile, push_grapheme, wrap_graphemes,
    };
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
                TerminalWidthProfile::default(),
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
#[cfg(feature = "render-blocks")]
pub(super) fn render_thought_block(
    text: &str,
    avail: usize,
    duration: Option<Duration>,
    expanded: bool,
    live: Option<LiveThought>,
    parts: &mut crate::render::MarkdownLayoutCache,
) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, RenderedLine, TerminalWidthProfile, markdown_projection};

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
    let mut body = parts
        .layout(text, width, mode, TerminalWidthProfile::default())
        .prefixed(|_| Span::styled(ASSISTANT_RAIL, rail_style));
    body.lines.insert(0, heading);
    body
}

/// The footer (ADR-0011): its text is selectable, so an error can be copied.
#[cfg(feature = "render-blocks")]
pub(super) fn render_footer_block(text: &str, avail: usize) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, TerminalWidthProfile, push_grapheme, wrap_words};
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
                TerminalWidthProfile::default(),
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
/// busy-input colour wave, followed by a running elapsed count.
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
        Span::raw(" "),
    ];
    match live {
        Some(live) => heading.extend(super::overlays::thinking_wave_spans(
            "Thinking", live.phase, 0,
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

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
pub(super) fn render_thought(
    text: &str,
    avail: usize,
    duration: Option<Duration>,
    expanded: bool,
    live: Option<LiveThought>,
) -> Vec<Line<'static>> {
    let mut lines = vec![render_thought_heading(duration, expanded, live)];
    if expanded {
        let width = avail.saturating_sub(ASSISTANT_RAIL.chars().count()).max(1);
        let rail_style = Style::default().fg(theme().muted);
        lines.extend(
            markdown::render_markdown(
                text,
                markdown::MarkdownRenderOptions {
                    max_width: Some(width),
                    mode: if duration.is_none() {
                        markdown::MarkdownRenderMode::Streaming
                    } else {
                        markdown::MarkdownRenderMode::Final
                    },
                },
            )
            .into_iter()
            .map(|line| prefix_rich_line(ASSISTANT_RAIL, rail_style, line)),
        );
    }
    lines
}

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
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
    let pane_area = Rect {
        x: area.x + area.width.saturating_sub(pane_width),
        y: area.y,
        width: pane_width,
        height: pane_height,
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

#[cfg_attr(feature = "render-blocks", allow(dead_code))]
pub(super) fn render_response_footer(text: &str, avail: usize) -> Vec<Line<'static>> {
    let spans: Vec<Span<'static>> = footer_pieces(text)
        .into_iter()
        .map(|(piece, style)| Span::styled(piece, style))
        .collect();
    wrap_line(&Line::from(spans), avail)
}

/// The footer's text pieces and styles: the agent, then each status part.
fn footer_pieces(text: &str) -> Vec<(String, Style)> {
    // WHY: the status carries provider error text, which can embed escapes.
    let text = markdown::strip_terminal_controls(text);
    let parts: Vec<&str> = text.split('|').collect();
    let agent_name = parts.first().copied().unwrap_or("");
    let rest: &[&str] = parts.get(1..).unwrap_or(&[]);
    let agent_color = AgentType::list()
        .iter()
        .find(|a| a.name() == agent_name)
        .map(|a| a.color())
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
    for part in rest {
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

    #[test]
    fn user_message_uses_marker_background_and_no_bracket_prefix() {
        let lines = render_user_message("hello from the user message", 12);

        assert!(lines.len() > 3);
        assert_eq!(line_text(lines.first().unwrap()), " ".repeat(12));
        assert_eq!(line_text(lines.last().unwrap()), " ".repeat(12));
        for line in &lines {
            let text = line_text(line);
            assert!(!text.contains("[You]"));
            assert_eq!(line.width(), 12);
            assert_eq!(line.style.bg, Some(theme().user_bg));
            assert!(
                line.spans
                    .iter()
                    .all(|span| span.style.bg == Some(theme().user_bg))
            );
        }

        let text_lines = &lines[USER_VERTICAL_PADDING..lines.len() - USER_VERTICAL_PADDING];
        for line in text_lines {
            let text = line_text(line);
            assert!(text.starts_with(' '));
        }
        assert!(
            line_text(&text_lines[0])
                .trim_start()
                .starts_with(USER_PREFIX)
        );
        assert!(
            text_lines
                .iter()
                .skip(1)
                .any(|line| !line_text(line).trim_start().starts_with(USER_PREFIX))
        );

        let marker_span = text_lines[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == USER_PREFIX)
            .unwrap();
        let marker_style = marker_span.style;
        assert_eq!(marker_style.fg, Some(theme().accent));
        assert!(marker_style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn user_message_marks_typed_lines_but_not_soft_wraps() {
        let lines = render_user_message("alpha beta gamma\nsecond typed line", 14);
        let text_lines = &lines[USER_VERTICAL_PADDING..lines.len() - USER_VERTICAL_PADDING];
        let text = lines_text(text_lines);

        assert!(text.len() >= 4);
        assert!(text.iter().all(|line| !line.contains("[You]")));
        assert!(text_lines.iter().all(|line| line.width() == 14));
        assert!(
            text_lines
                .iter()
                .all(|line| line.style.bg == Some(theme().user_bg))
        );
        assert!(text_lines.iter().all(|line| {
            line.spans
                .iter()
                .all(|span| span.style.bg == Some(theme().user_bg))
        }));

        let marked_rows: Vec<usize> = text
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| line.trim_start().starts_with(USER_PREFIX).then_some(idx))
            .collect();
        assert_eq!(marked_rows, vec![0, 2]);

        for idx in [1usize, 3] {
            assert!(text[idx].starts_with("   "));
            assert!(!text[idx].trim_start().starts_with(USER_PREFIX));
        }
    }

    #[test]
    fn assistant_message_uses_rail_prefix_and_markdown_width() {
        let lines = render_assistant_message(
            "**bold** words that wrap across several lines",
            11,
            markdown::MarkdownRenderMode::Final,
            &mut markdown::MarkdownBlockCache::default(),
        );
        let text = lines_text(&lines);

        assert!(lines.len() > 1);
        assert!(text[0].starts_with(ASSISTANT_PREFIX));
        assert!(
            text.iter()
                .skip(1)
                .all(|line| line.starts_with(ASSISTANT_RAIL))
        );
        assert!(text.iter().all(|line| !line.contains("[AI]")));
        assert!(text.join("\n").contains("bold"));
        assert!(lines.iter().all(|line| line.width() <= 11));

        let prefix_style = lines[0].spans[0].style;
        assert_eq!(prefix_style.fg, Some(theme().success));
        assert!(prefix_style.add_modifier.contains(Modifier::BOLD));
        let rail_style = lines[1].spans[0].style;
        assert_eq!(rail_style.fg, Some(theme().success));
        assert!(!rail_style.add_modifier.contains(Modifier::BOLD));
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
    #[cfg(feature = "render-blocks")]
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
    #[cfg(feature = "render-blocks")]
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

    #[cfg(feature = "render-blocks")]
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

    #[cfg(feature = "render-blocks")]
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

    #[cfg(feature = "render-blocks")]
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

    #[cfg(feature = "render-blocks")]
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
