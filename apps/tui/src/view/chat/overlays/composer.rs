//! The composer and the bars drawn in its place: the draft with its
//! cursor, transcript search, and transcript mode, all on one panel.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph},
};

use crate::model::chat::ChatModel;
use crate::theme::*;

use crate::app::Motion;
use crate::view::chat::motion::{bar_name, fade, faded_in};
use crate::view::chat::search::finds_nothing;
use crate::view::chat::shimmer::thinking_wave_spans;
use crate::view::chat::wrap_line_raw;

use super::panel_style;

/// Columns of padding before the composer's text.
pub(in crate::view::chat) const COMPOSER_TEXT_INDENT: u16 = 2;

/// Draw the composer's panel over `area`: the colour of a sent prompt with
/// no frame, a padding row, and `label` on the last row at the text column.
/// Returns the rows between them, where the draft or a bar's line goes.
///
/// WHY shared: the Find and Transcript bars take the composer's place, so
/// they draw on its panel and opening one moves nothing on screen.
fn render_composer_panel(f: &mut Frame, area: Rect, label: &Line<'_>) -> Rect {
    f.render_widget(Block::default().style(panel_style()), area);
    let text_x = area
        .x
        .saturating_add(COMPOSER_TEXT_INDENT)
        .min(area.right());
    let text_width = area.right() - text_x;
    if area.height >= 2 {
        f.buffer_mut()
            .set_line(text_x, area.bottom() - 1, label, text_width);
    }
    Rect {
        x: text_x,
        y: area.y.saturating_add(1).min(area.bottom()),
        width: text_width,
        height: area.height.saturating_sub(2),
    }
}

/// What moves on a bar in the composer's place this frame.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::view::chat) struct BarMotion {
    /// The bar just opened: its line fades in and its name shimmers once.
    pub(in crate::view::chat) intro: Option<Motion>,
    /// The search just stopped finding anything: its count flashes once.
    pub(in crate::view::chat) no_match: Option<Motion>,
    /// The busy shimmer's phase, for a search still reading entries.
    pub(in crate::view::chat) phase: f64,
}

/// A bar's name, where the composer names its agent: bold, and in the
/// accent while the bar has focus, as the agent's name is in its colour.
fn bar_label(name: &'static str, focused: bool, intro: Option<Motion>) -> Line<'static> {
    let color = if focused {
        theme().accent
    } else {
        theme().muted
    };
    bar_name(
        name,
        Style::default().fg(color).add_modifier(Modifier::BOLD),
        intro,
    )
}

/// `hints` as `key action` pairs in at most `room` columns: each key in the
/// text colour so it reads at a glance, its action and the separators muted.
/// Pairs that do not fit are left out for a trailing ` …`.
fn hint_spans(hints: &[(&'static str, &'static str)], room: usize) -> Vec<Span<'static>> {
    use unicode_width::UnicodeWidthStr;

    const SEPARATOR: &str = " · ";
    const MORE: &str = " …";
    let key = Style::default().fg(theme().text);
    let muted = Style::default().fg(theme().muted);
    let width = |(k, action): &(&str, &str)| k.width() + 1 + action.width();
    let total =
        hints.iter().map(width).sum::<usize>() + SEPARATOR.width() * hints.len().saturating_sub(1);
    let mut spans = Vec::new();
    let mut used = 0;
    for (index, hint) in hints.iter().enumerate() {
        let separator = if index == 0 { 0 } else { SEPARATOR.width() };
        let reserve = if total <= room { 0 } else { MORE.width() };
        if used + separator + width(hint) + reserve > room {
            if used + MORE.width() <= room {
                spans.push(Span::styled(MORE, muted));
            }
            break;
        }
        if index > 0 {
            spans.push(Span::styled(SEPARATOR, muted));
        }
        spans.push(Span::styled(hint.0, key));
        spans.push(Span::styled(format!(" {}", hint.1), muted));
        used += separator + width(hint);
    }
    spans
}

/// The keys of the Find bar, shown while its query is empty.
const FIND_HINTS: [(&str, &str); 3] = [("↵", "next"), ("⇧↵", "previous"), ("esc", "close")];

/// The keys of transcript mode, and of a selection being made in it.
const TRANSCRIPT_HINTS: [(&str, &str); 6] = [
    ("j/k", "move"),
    ("v", "select"),
    ("y", "copy"),
    ("/", "find"),
    ("n/N", "match"),
    ("esc", "close"),
];
const SELECTING_HINTS: [(&str, &str); 3] = [("j/k", "extend"), ("y", "copy"), ("esc", "cancel")];

/// The row a bar in the composer's place writes on: the panel's first text
/// row, a column short of its right edge.
///
/// WHY the column: what stands at the right ends where the agent tabs end
/// on the composer, not against the pane's edge.
fn bar_line_area(text: Rect) -> Rect {
    Rect {
        width: text.width.saturating_sub(1),
        height: text.height.min(1),
        ..text
    }
}

pub(super) fn styled_input_line(chat: &ChatModel) -> Line<'static> {
    let mut spans = Vec::new();
    let mut cursor = 0;
    for mention in chat.completed_mentions() {
        if mention.range.start < cursor
            || mention.range.end > chat.input.len()
            || !chat.input.is_char_boundary(mention.range.start)
            || !chat.input.is_char_boundary(mention.range.end)
        {
            continue;
        }
        if cursor < mention.range.start {
            spans.push(Span::raw(
                chat.input[cursor..mention.range.start].to_string(),
            ));
        }
        spans.push(Span::styled(
            chat.input[mention.range.clone()].to_string(),
            Style::default()
                .fg(theme().link)
                .add_modifier(Modifier::UNDERLINED),
        ));
        cursor = mention.range.end;
    }
    if cursor < chat.input.len() {
        spans.push(Span::raw(chat.input[cursor..].to_string()));
    }
    Line::from(spans)
}

pub(super) fn chat_input_lines(
    chat: &ChatModel,
    thinking_wave_phase: f64,
    width: usize,
) -> Vec<Line<'static>> {
    // While the user answers an interactive `bash` prompt, the composer shows
    // the ephemeral input buffer instead of the chat draft.
    if chat.interactive_call_id.is_some() {
        let display = if chat.interactive_masked {
            "•".repeat(chat.interactive_buffer.chars().count())
        } else {
            chat.interactive_buffer.clone()
        };
        let line = if display.is_empty() {
            Line::from("")
        } else {
            Line::from(Span::raw(display))
        };
        return wrap_line_raw(&line, width);
    }
    if !chat.agent_busy {
        if chat.input.is_empty() {
            return vec![Line::from("")];
        }
        return wrap_line_raw(&styled_input_line(chat), width);
    }
    let spinner = chat
        .thinking_anim
        .as_ref()
        .map(|animation| animation.current())
        .unwrap_or("⠸⠉");
    let spinner_len = spinner.chars().count();
    if chat.input.is_empty() {
        // WHY: a turn held by the user's approval is not thinking (I-082
        // F15).
        let status = if chat.pending_confirmation.is_some() {
            "Waiting for your answer".to_owned()
        } else {
            chat.retry_status_text()
                .unwrap_or_else(|| "Thinking…".into())
        };
        let run_len = spinner_len + 1 + status.chars().count();
        let mut spans = thinking_wave_spans(spinner, thinking_wave_phase, 0, run_len);
        spans.push(Span::raw(" "));
        spans.extend(thinking_wave_spans(
            &status,
            thinking_wave_phase,
            spinner_len + 1,
            run_len,
        ));
        return wrap_line_raw(&Line::from(spans), width);
    }
    let mut spans = thinking_wave_spans(spinner, thinking_wave_phase, 0, spinner_len);
    spans.push(Span::raw(" "));
    spans.extend(styled_input_line(chat).spans);
    wrap_line_raw(&Line::from(spans), width)
}

pub(super) fn visual_position(lines: &[Line<'_>], mut offset: usize) -> (usize, usize) {
    for (line_index, line) in lines.iter().enumerate() {
        let line_chars = line
            .spans
            .iter()
            .map(|span| span.content.chars().count())
            .sum::<usize>();
        if offset < line_chars {
            let prefix = line
                .spans
                .iter()
                .flat_map(|span| span.content.chars())
                .take(offset)
                .collect::<String>();
            return (line_index, Line::from(prefix).width());
        }
        offset = offset.saturating_sub(line_chars);
    }
    (
        lines.len().saturating_sub(1),
        lines.last().map(Line::width).unwrap_or(0),
    )
}

pub(in crate::view::chat) fn render_input_with_focus(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    area: Rect,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let agent_color = chat.current_agent.color();

    // WHY the old title's place: with no frame, the agent and model move to
    // the panel's last row, under the draft.
    let label_style = Style::default().fg(theme().muted);
    let label = if chat.interactive_call_id.is_some() {
        Line::from(Span::styled("bash input", label_style))
    } else if let Some(search) = &chat.history_search {
        // WHY here: the input shows the match itself, as readline's
        // reverse search does.
        let found = if search.query.is_empty() || search.matched.is_some() {
            ""
        } else {
            " (no match)"
        };
        Line::from(Span::styled(
            format!("history search: {}{found}", search.query),
            label_style,
        ))
    } else {
        // WHY: the name is the composer's only mark of focus.
        let name_color = if !focused || chat.agent_busy {
            theme().muted
        } else {
            agent_color
        };
        let mut spans = vec![Span::styled(
            chat.current_agent.name().to_string(),
            Style::default().fg(name_color).add_modifier(Modifier::BOLD),
        )];
        let model = chat.model_display();
        if !model.is_empty() {
            spans.push(Span::styled(format!(" · {model}"), label_style));
        }
        Line::from(spans)
    };
    let text_area = render_composer_panel(f, area, &label);

    let input_inner = (area.width.saturating_sub(COMPOSER_TEXT_INDENT) as usize).max(1);
    let input_lines = chat_input_lines(chat, thinking_wave_phase, input_inner);
    f.render_widget(
        Paragraph::new(Text::from(input_lines.clone())).style(panel_style()),
        text_area,
    );

    let interactive_active = chat.interactive_call_id.is_some();
    if focused && !(chat.agent_busy && chat.input.is_empty() && !interactive_active) {
        let prefix_chars = if chat.agent_busy && !interactive_active {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = if interactive_active {
            chat.interactive_buffer.chars().count()
        } else {
            chat.input[..chat.cursor]
                .chars()
                .filter(|&c| c != '\n')
                .count()
        } + prefix_chars;
        let (cursor_visual_line, cursor_visual_col) = visual_position(&input_lines, visible_cursor);
        let cursor_col =
            (text_area.x + cursor_visual_col as u16).min(area.right().saturating_sub(1));
        let cursor_row = text_area.y + cursor_visual_line as u16;
        f.set_cursor_position((cursor_col, cursor_row));
    }
}

/// The search bar drawn in place of the composer (ADR-0011 decision 7), on
/// its panel: the query with its cursor, `current/total` or `no matches` at
/// the right, and `Find` under them.
pub(in crate::view::chat) fn render_search_bar(
    f: &mut Frame,
    search: &crate::app::TranscriptSearch,
    area: Rect,
    focused: bool,
    motion: BarMotion,
) {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    if area.is_empty() {
        return;
    }
    let label = bar_label("Find", focused, motion.intro);
    let inner = bar_line_area(render_composer_panel(f, area, &label));
    if inner.is_empty() {
        return;
    }

    // WHY: an empty bar says what it does and which keys step through it,
    // until the first character replaces the hint.
    if search.query.is_empty() {
        let muted = Style::default().fg(theme().muted);
        let lead = "type to find";
        let mut spans = vec![Span::styled(lead, muted)];
        let room = (inner.width as usize).saturating_sub(lead.width() + 3);
        let hints = hint_spans(&FIND_HINTS, room);
        if !hints.is_empty() {
            spans.push(Span::styled(" · ", muted));
            spans.extend(hints);
        }
        let line = faded_in(Line::from(spans), theme().user_bg, motion.intro);
        f.buffer_mut()
            .set_line(inner.x, inner.y, &line, inner.width);
        if focused {
            f.set_cursor_position((inner.x, inner.y));
        }
        return;
    }

    // While texts are still being built the total can grow: `…` says so.
    let more = if search.complete { "" } else { "…" };
    let nothing = finds_nothing(search);
    let count = match search.current {
        Some(current) => format!("{}/{}{more}", current + 1, search.matches.len()),
        None if !search.complete => "searching…".to_string(),
        None => "no matches".to_string(),
    };
    let count_width = count.width() as u16;
    let query_width = inner.width.saturating_sub(count_width + 1).max(1) as usize;
    // Keep the cursor in view: drop leading graphemes of a long query.
    let mut start = 0;
    while search.query[start..search.cursor].width() >= query_width {
        let Some(first) = search.query[start..search.cursor].graphemes(true).next() else {
            break;
        };
        start += first.len();
    }
    let mut shown = String::new();
    for grapheme in search.query[start..].graphemes(true) {
        if shown.width() + grapheme.width() > query_width {
            break;
        }
        shown.push_str(grapheme);
    }
    let pad = (inner.width as usize).saturating_sub(shown.width() + count_width as usize);
    // WHY: a query that finds nothing turns the warning colour as you type,
    // as a browser's find bar does, so the miss shows where you look.
    let query_color = if nothing { theme().warn } else { theme().text };
    let mut spans = vec![
        Span::styled(shown, Style::default().fg(query_color)),
        Span::raw(" ".repeat(pad)),
    ];
    spans.extend(count_spans(&count, search.complete, nothing, motion));
    let line = faded_in(Line::from(spans), theme().user_bg, motion.intro);
    f.buffer_mut()
        .set_line(inner.x, inner.y, &line, inner.width);
    if focused {
        let column = search.query[start..search.cursor].width() as u16;
        f.set_cursor_position((inner.x + column.min(inner.width - 1), inner.y));
    }
}

/// The Find bar's count: muted; shimmering while the search still reads
/// entries; in the warning colour once nothing matches, flashing as that
/// starts.
fn count_spans(
    count: &str,
    complete: bool,
    nothing: bool,
    motion: BarMotion,
) -> Vec<Span<'static>> {
    if !complete {
        return thinking_wave_spans(count, motion.phase, 0, count.chars().count());
    }
    if !nothing {
        return vec![Span::styled(
            count.to_string(),
            Style::default().fg(theme().muted),
        )];
    }
    let mut style = Style::default().fg(theme().warn);
    if let Some(flash) = motion.no_match {
        let settled = flash.eased();
        let lit = mix_colors(theme().user_bg, theme().warn, 35);
        style = style.fg(fade(theme().text, theme().warn, settled)).bg(fade(
            lit,
            theme().user_bg,
            settled,
        ));
    }
    vec![Span::styled(count.to_string(), style)]
}

/// The transcript mode bar in the composer's place, on its panel: its keys,
/// then whether rows are being selected and where a parked search stands,
/// and `Transcript` under them.
pub(in crate::view::chat) fn render_transcript_mode_bar(
    f: &mut Frame,
    mode: crate::app::TranscriptMode,
    search: Option<&crate::app::TranscriptSearch>,
    area: Rect,
    focused: bool,
    motion: BarMotion,
) {
    use unicode_width::UnicodeWidthStr;

    if area.is_empty() {
        return;
    }
    let label = bar_label("Transcript", focused, motion.intro);
    let inner = bar_line_area(render_composer_panel(f, area, &label));
    if inner.is_empty() {
        return;
    }

    let mut state = Vec::new();
    if mode.mark.is_some() {
        state.push("selecting".to_string());
    }
    if let Some(search) = search.filter(|search| !search.query.is_empty()) {
        state.push(match search.current {
            Some(current) => format!("{}/{}", current + 1, search.matches.len()),
            None => "no matches".to_string(),
        });
    }
    let state = state.join(" · ");
    let hints: &[_] = if mode.mark.is_some() {
        &SELECTING_HINTS
    } else {
        &TRANSCRIPT_HINTS
    };
    let room = (inner.width as usize).saturating_sub(state.width() + 1);
    let mut spans = hint_spans(hints, room);
    let hints_width = Line::from(spans.clone()).width();
    let pad = (inner.width as usize).saturating_sub(hints_width + state.width());
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(Span::styled(state, Style::default().fg(theme().text)));
    let line = faded_in(Line::from(spans), theme().user_bg, motion.intro);
    f.buffer_mut()
        .set_line(inner.x, inner.y, &line, inner.width);
}
