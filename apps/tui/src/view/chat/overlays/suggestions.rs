//! Lists that open above the composer: slash commands, `@` mentions, and
//! Ctrl+R history search.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use crate::model::chat::{ChatModel, displayed_slash_commands};
use crate::theme::*;

use crate::markdown::ellipsize;

use super::composer::{COMPOSER_TEXT_INDENT, chat_input_lines, visual_position};
use super::{centered_window_start, panel_style};

pub(super) const SLASH_COMMAND_VISIBLE_ROWS: usize = 11;

/// The widest the slash list's command column grows.
const SLASH_LABEL_COLUMN: usize = 16;

const MENTION_VISIBLE_ROWS: usize = 11;

const HISTORY_SEARCH_VISIBLE_ROWS: usize = 8;

pub(super) fn mention_anchor(
    chat: &ChatModel,
    thinking_wave_phase: f64,
    input_area: Rect,
) -> (u16, u16) {
    let input_lines = chat_input_lines(
        chat,
        thinking_wave_phase,
        input_area.width.saturating_sub(2).max(1) as usize,
    );
    let spinner_chars = usize::from(chat.agent_busy)
        * (chat
            .thinking_anim
            .as_ref()
            .map(|animation| animation.current().chars().count())
            .unwrap_or(0)
            + 1);
    let trigger = chat.mention_trigger.unwrap_or(chat.cursor);
    let visible_trigger = spinner_chars
        + chat.input[..trigger]
            .chars()
            .filter(|character| *character != '\n')
            .count();
    let (line, column) = visual_position(&input_lines, visible_trigger);
    (
        (input_area.x + COMPOSER_TEXT_INDENT + column as u16)
            .min(input_area.x + input_area.width.saturating_sub(1)),
        (input_area.y + 1 + line as u16).min(input_area.y + input_area.height.saturating_sub(2)),
    )
}

pub(in crate::view::chat) fn should_show_slash_pane(chat: &ChatModel) -> bool {
    !chat.mention_picker_active()
        && should_show_slash_pane_for_state(&chat.input, chat.pending_confirmation.is_some())
}

pub(in crate::view::chat) fn should_show_mention_pane(chat: &ChatModel) -> bool {
    chat.pending_confirmation.is_none() && chat.mention_picker_active()
}

pub(super) fn should_show_slash_pane_for_state(input: &str, pending_confirmation: bool) -> bool {
    !pending_confirmation && input.starts_with('/')
}

pub(in crate::view::chat) fn render_slash_pane(
    f: &mut Frame,
    chat: &ChatModel,
    _thinking_wave_phase: f64,
    input_area: Rect,
) {
    let (display, no_match) = displayed_slash_commands(&chat.input);
    let room = (input_area.y as usize).saturating_sub(usize::from(no_match));
    let visible = SLASH_COMMAND_VISIBLE_ROWS.min(room);
    let sel = chat.slash_selection.min(display.len().saturating_sub(1));
    let start = centered_window_start(display.len(), sel, visible);
    let label = |name: &str, args: &str| match args.is_empty() {
        true => name.to_string(),
        false => format!("{name} {args}"),
    };
    // WHY over every command, not the shown ones: the description column
    // stays put while the list scrolls. WHY capped: one long label would
    // push every description toward the edge; a longer one runs past it.
    let label_width = display
        .iter()
        .map(|cmd| label(cmd.name, cmd.args).width())
        .max()
        .unwrap_or(0)
        .min(SLASH_LABEL_COLUMN);
    let thumb = (display.len() > visible).then(|| scroll_thumb(display.len(), start, visible));
    // WHY: a description stops one cell short of the edge, or of the
    // scroll bar's column and the gap before it.
    let text_room = (input_area.width as usize).saturating_sub(if thumb.is_some() { 3 } else { 1 });
    let mut rows: Vec<Line<'static>> = display
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(i, cmd)| {
            let chosen = i == sel;
            let name_style = suggestion_name_style(chosen);
            let rest_style = match chosen {
                true => chosen_row_style(),
                false => Style::default().fg(theme().muted),
            };
            let args = match cmd.args.is_empty() {
                true => String::new(),
                false => format!(" {}", cmd.args),
            };
            let pad = label_width.saturating_sub(label(cmd.name, cmd.args).width());
            let rest = format!("{args}{}  {}", " ".repeat(pad), cmd.description);
            let rest_room = text_room.saturating_sub(2 + cmd.name.width());
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled(cmd.name, name_style),
                Span::styled(ellipsize(&rest, rest_room), rest_style),
            ]);
            match chosen {
                true => line.style(chosen_row_style()),
                false => line,
            }
        })
        .collect();
    if no_match {
        rows.push(Line::from(Span::styled(
            "  Command not found",
            Style::default().fg(theme().error),
        )));
    }
    let Some(area) = render_suggestion_list(f, rows, input_area.x, input_area.width, input_area)
    else {
        return;
    };
    if !display.is_empty() {
        fade_list_rows(f, area, visible, sel - start);
    }
    if let Some(thumb) = thumb {
        paint_scroll_thumb(f, area, thumb, visible);
    }
}

/// The row fade over a suggestion list's first `visible` rows, around the
/// one `chosen` rows down. WHY before the thumb: it stays as bright as a
/// scroll position needs to be.
fn fade_list_rows(f: &mut Frame, area: Rect, visible: usize, chosen: usize) {
    let rows = Rect {
        height: area.height.min(visible as u16),
        ..area
    };
    crate::view::row_fade::fade_rows(f.buffer_mut(), rows, area.y + chosen as u16);
}

/// The rows a list scrolled to `start` of `total` marks as its thumb.
fn scroll_thumb(total: usize, start: usize, visible: usize) -> std::ops::Range<usize> {
    let height = (visible * visible / total.max(1)).clamp(1, visible.max(1));
    let position = start * (visible - height) / (total - visible).max(1);
    position..position + height
}

/// A thin, muted scroll thumb in the last column of a suggestion list's
/// first `visible` rows. WHY no track: a column of solid blocks down the
/// edge drew the eye more than the list did.
fn paint_scroll_thumb(f: &mut Frame, area: Rect, thumb: std::ops::Range<usize>, visible: usize) {
    let Some(x) = area.right().checked_sub(1) else {
        return;
    };
    let buffer = f.buffer_mut();
    for row in thumb.filter(|row| *row < visible.min(area.height as usize)) {
        buffer[(x, area.y + row as u16)]
            .set_symbol("▐")
            .set_fg(theme().muted);
    }
}

/// How far a chosen suggestion's background leans from the panel toward the
/// accent. WHY so little: a solid accent fill glared; this is enough to find
/// the row, and text stays readable on it in every built-in theme.
const CHOSEN_TINT_PERCENT: u32 = 15;

/// A chosen suggestion: the panel tinted toward the accent, its text in the
/// text colour.
pub(super) fn chosen_row_style() -> Style {
    Style::default()
        .fg(theme().text)
        .bg(chosen_tint(theme().user_bg))
}

/// The background of a chosen row or button on `panel`: the panel tinted
/// toward the accent, so every list and prompt marks its choice alike.
pub(in crate::view::chat) fn chosen_tint(panel: Color) -> Color {
    match (panel, theme().accent) {
        (panel @ Color::Rgb(..), accent @ Color::Rgb(..)) => {
            mix_colors(panel, accent, CHOSEN_TINT_PERCENT)
        }
        // WHY: a palette theme cannot mix; its selection colour is the
        // softest fill it has.
        _ => theme().selected,
    }
}

/// A suggestion's name: bold accent on the chosen row's tint, else plain
/// text. WHY the accent: the user wants the chosen name in the theme's
/// accent in every list. Bold keeps it legible where the accent sits dim on
/// the tint (solarized-dark: 2.8:1).
pub(super) fn suggestion_name_style(chosen: bool) -> Style {
    match chosen {
        true => chosen_row_style()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD),
        false => Style::default().fg(theme().text),
    }
}

/// Paint `rows` as a borderless list on the panel colour, ending on the row
/// right above `input_area`, at `x` and `width` wide. WHY no frame: the
/// panel colour sets the list apart without costing two rows and columns.
/// Returns where it drew; `None` with no room above the composer.
fn render_suggestion_list(
    f: &mut Frame,
    mut rows: Vec<Line<'static>>,
    x: u16,
    width: u16,
    input_area: Rect,
) -> Option<Rect> {
    // INVARIANT: callers window their rows to the room; this only guards.
    rows.truncate(input_area.y as usize);
    let height = rows.len() as u16;
    if height == 0 || width == 0 {
        return None;
    }
    let area = Rect {
        x,
        y: input_area.y - height,
        width,
        height,
    };
    // WHY: `Paragraph` patches a line's style only over its text, so a
    // chosen row's fill would stop where its words do.
    let fills: Vec<Option<Color>> = rows.iter().map(|row| row.style.bg).collect();
    clear(f, area);
    f.render_widget(Paragraph::new(Text::from(rows)).style(panel_style()), area);
    for (row, fill) in fills.into_iter().enumerate() {
        if let Some(fill) = fill {
            let row = Rect::new(area.x, area.y + row as u16, area.width, 1);
            f.buffer_mut().set_style(row, Style::default().bg(fill));
        }
    }
    Some(area)
}

/// The `Ctrl+R` search's matches, in a list just above the composer: the
/// newest nearest it, the chosen one highlighted, the query marked in each.
/// WHY above, not over, the composer: the composer shows the chosen match
/// itself, with its cursor, as readline's reverse search does.
pub(in crate::view::chat) fn render_history_search_pane(
    f: &mut Frame,
    chat: &ChatModel,
    input_area: Rect,
) {
    let Some(search) = chat.history_search.as_ref() else {
        return;
    };
    let matches = chat.history_matches();
    let visible = HISTORY_SEARCH_VISIBLE_ROWS.min(input_area.y as usize);
    let inner_w = input_area.width.saturating_sub(1) as usize;
    if visible == 0 || inner_w == 0 {
        return;
    }
    let chosen = search
        .matched
        .and_then(|matched| matches.iter().position(|index| *index == matched));
    // WHY a window over the newest-first list: older matches scroll in from
    // above as the choice moves past the top row.
    let start = chosen.map_or(0, |chosen| (chosen + 1).saturating_sub(visible));
    let mut lines: Vec<Line<'static>> = matches
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(position, index)| {
            let entry = &chat.input_history[chat.input_history.len() - 1 - index];
            history_search_line(entry, &search.query, inner_w, chosen == Some(position))
        })
        .collect();
    lines.reverse();
    let shown = lines.len();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            " no match",
            Style::default().fg(theme().error),
        )));
    }
    let area = render_suggestion_list(f, lines, input_area.x, input_area.width, input_area);
    // WHY counted from the bottom: the newest match sits lowest.
    if let (Some(area), Some(chosen)) = (area, chosen) {
        fade_list_rows(f, area, shown, shown - 1 - (chosen - start));
    }
}

/// One sent message as a search row: on one line (`⏎` for each line
/// break), cut to `width` with `…`, every occurrence of `query` marked.
fn history_search_line(entry: &str, query: &str, width: usize, chosen: bool) -> Line<'static> {
    let flat = entry.trim_end().replace('\n', " ⏎ ");
    let shown = ellipsize(&format!(" {flat}"), width);
    let (base, marked) = match chosen {
        // WHY the accent: the chosen entry reads as a chosen name does in
        // the other lists, and the bold match still marks the query.
        true => (
            chosen_row_style().fg(theme().accent),
            suggestion_name_style(true),
        ),
        false => (
            Style::default().fg(theme().muted_light),
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        ),
    };
    let chars: Vec<char> = shown.chars().collect();
    let lower: Vec<char> = chars.iter().map(|ch| fold(*ch)).collect();
    let query: Vec<char> = query.chars().map(fold).collect();
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut at = 0;
    while at < chars.len() {
        if !query.is_empty() && lower[at..].starts_with(&query) {
            if !plain.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut plain), base));
            }
            let found: String = chars[at..at + query.len()].iter().collect();
            spans.push(Span::styled(found, marked));
            at += query.len();
        } else {
            plain.push(chars[at]);
            at += 1;
        }
    }
    if !plain.is_empty() {
        spans.push(Span::styled(plain, base));
    }
    let line = Line::from(spans);
    match chosen {
        true => line.style(chosen_row_style()),
        false => line,
    }
}

/// `ch` lower-cased one character for one, so positions in the folded
/// text are positions in the shown text.
fn fold(ch: char) -> char {
    let mut lower = ch.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => ch,
    }
}

pub(in crate::view::chat) fn render_mention_pane(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    input_area: Rect,
) {
    let total = chat.mention_candidate_count();
    let no_match = total == 0;
    let room = (input_area.y as usize).saturating_sub(usize::from(no_match));
    let visible = MENTION_VISIBLE_ROWS.min(room);
    let selected = chat.mention_selection.min(total.saturating_sub(1));
    let start = centered_window_start(total, selected, visible);
    let thumb = (total > visible).then(|| scroll_thumb(total, start, visible));
    let scroll_column = usize::from(thumb.is_some()) * 2;
    let text_room = (input_area.width as usize).saturating_sub(scroll_column);
    let mut rows = (start..total.min(start + visible))
        .filter_map(|index| {
            let candidate = chat.mention_candidate_at(index)?;
            let chosen = index == selected;
            let name_style = suggestion_name_style(chosen);
            let detail_style = match chosen {
                true => chosen_row_style(),
                false => Style::default().fg(theme().muted),
            };
            let detail = if candidate.description.is_empty() {
                candidate.kind.label()
            } else {
                &candidate.description
            };
            let name = format!("@{}", candidate.target);
            let detail_room = text_room.saturating_sub(1 + name.width());
            let line = Line::from(vec![
                Span::raw(" "),
                Span::styled(name, name_style),
                Span::styled(
                    ellipsize(&format!("  {detail} "), detail_room),
                    detail_style,
                ),
            ]);
            Some(match chosen {
                true => line.style(chosen_row_style()),
                false => line,
            })
        })
        .collect::<Vec<Line<'static>>>();
    if no_match {
        rows.push(Line::from(Span::styled(
            " No mentions found ",
            Style::default().fg(theme().error),
        )));
    }

    // WHY at the `@`: the list reads as completing the word being typed.
    let (anchor_x, _) = mention_anchor(chat, thinking_wave_phase, input_area);
    let width = (rows.iter().map(Line::width).max().unwrap_or(0) + scroll_column)
        .min(input_area.width as usize) as u16;
    let x = anchor_x.saturating_sub(1).max(input_area.x).min(
        input_area
            .x
            .saturating_add(input_area.width)
            .saturating_sub(width),
    );
    let Some(area) = render_suggestion_list(f, rows, x, width, input_area) else {
        return;
    };
    if !no_match {
        fade_list_rows(f, area, visible, selected - start);
    }
    if let Some(thumb) = thumb {
        paint_scroll_thumb(f, area, thumb, visible);
    }
}
