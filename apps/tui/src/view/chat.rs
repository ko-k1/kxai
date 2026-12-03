mod confirmation;
mod messages;
mod new_session;
mod overlays;
mod search;
mod separators;
mod shell_surface;
mod shimmer;
mod sidebar;
mod tool_calls;
mod transcript;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph},
};

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{
    App, ChatEntryRenderCache, ChatPaneRenderState, ChatWorkspaceRenderState, DetailToggleHitArea,
    HitArea, SessionCatalogView,
};
use crate::markdown;
use crate::model::chat::{
    AgentType, ChatEntryKind, ChatModel, ChatRegion, ChatTabId, ChatWorkspace, PaneLayout,
    RegionSeparator,
};
use crate::theme::*;

use confirmation::{confirmation_pane_height, render_confirmation_pane};
use messages::{
    LiveThought, estimate_assistant_rows, render_notification_pane, render_sticky_user_line,
    render_thought_heading, sticky_hover_bg,
};
use overlays::{
    render_chat_overlays, render_history_search_pane, render_input_with_focus, render_mention_pane,
    render_search_bar, render_slash_pane, render_transcript_mode_bar, should_show_mention_pane,
    should_show_slash_pane,
};
use separators::{SeparatorLook, render_junction, render_labelled_line, render_line};
use shell_surface::{TerminalState, render_terminal_pane};
use tool_calls::{is_tool_toggle_line, refresh_running_tool_heading};

/// A fast, non-cryptographic hasher for render-cache keys (the FxHash
/// multiply-rotate scheme over 8-byte words).
///
/// WHY: every entry's key is recomputed on every frame, so hashing its text
/// and tool output is per-frame work over the whole transcript; with SipHash
/// it was half of each scroll frame on a 1.5 MB transcript. A key only tells
/// one process's frames apart: no adversary picks the input and nothing stores
/// the key, which is what SipHash's extra rounds guard against.
#[derive(Default)]
struct RenderKeyHasher(u64);

impl RenderKeyHasher {
    const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;

    fn mix(state: u64, word: u64) -> u64 {
        (state.rotate_left(5) ^ word).wrapping_mul(Self::MULTIPLIER)
    }

    fn add(&mut self, word: u64) {
        self.0 = Self::mix(self.0, word);
    }
}

impl Hasher for RenderKeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        // WHY: four independent lanes keep several multiplies in flight; one
        // chain waits for each multiply before the next word. `mix` is a
        // bijection in both arguments, so a change in one lane always
        // reaches the result.
        let (blocks, rest) = bytes.as_chunks::<32>();
        if !blocks.is_empty() {
            let mut lanes = [1_u64, 2, 3, 4];
            for block in blocks {
                for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
                    *lane = Self::mix(*lane, u64::from_le_bytes(*word));
                }
            }
            for lane in lanes {
                self.add(lane);
            }
        }
        let (words, rest) = rest.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
        // WHY: the zero padding above would make `ab` and `ab\0` one word.
        self.add(bytes.len() as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

fn render_cache_key(
    entry: &crate::model::chat::ChatEntry,
    mode: markdown::MarkdownRenderMode,
    thinking: bool,
) -> u64 {
    let mut hasher = RenderKeyHasher::default();
    theme_revision().hash(&mut hasher);
    (mode == markdown::MarkdownRenderMode::Streaming).hash(&mut hasher);
    thinking.hash(&mut hasher);
    std::mem::discriminant(&entry.kind).hash(&mut hasher);
    if let ChatEntryKind::Thought { duration, expanded } = &entry.kind {
        duration.hash(&mut hasher);
        expanded.hash(&mut hasher);
    }
    entry.text.hash(&mut hasher);
    match entry.action.as_ref() {
        Some(crate::model::chat::ToolActionState::Running {
            id,
            output,
            total_lines,
            expanded,
            ..
        }) => {
            0_u8.hash(&mut hasher);
            id.hash(&mut hasher);
            output.hash(&mut hasher);
            total_lines.hash(&mut hasher);
            expanded.hash(&mut hasher);
        }
        Some(crate::model::chat::ToolActionState::Finished {
            duration,
            succeeded,
            output,
            expanded,
        }) => {
            1_u8.hash(&mut hasher);
            duration.hash(&mut hasher);
            succeeded.hash(&mut hasher);
            output.hash(&mut hasher);
            expanded.hash(&mut hasher);
        }
        None => 2_u8.hash(&mut hasher),
    }
    hasher.finish()
}

/// A finished tool call with output collapses to its heading, so the heading toggles it.
fn tool_call_is_expandable(entry: &crate::model::chat::ChatEntry) -> bool {
    match &entry.action {
        Some(crate::model::chat::ToolActionState::Running { output, .. })
        | Some(crate::model::chat::ToolActionState::Finished { output, .. }) => !output.is_empty(),
        None => false,
    }
}

/// Where the pointer rests over the transcript.
#[derive(Clone, Copy)]
struct TranscriptHover {
    /// A hovered toggle row, highlighted across.
    toggle_row: Option<u16>,
    /// The hovered cell, which lifts a copy button under it.
    cell: Option<ratatui::layout::Position>,
}

/// What paints over the transcript text: the transcript mode's cursor row,
/// the selection, and search matches.
#[derive(Clone, Copy)]
struct TranscriptMarks<'a> {
    selection: Option<(crate::render::Anchor, crate::render::Anchor)>,
    search: Option<&'a crate::app::TranscriptSearch>,
    cursor: Option<crate::app::TranscriptRow>,
}

/// Draw the rows `scroll..` of the transcript from the entries in view.
///
/// INVARIANT: every entry with a row in view is rendered at this width
/// (`starts` come from its real line count); entries out of view may hold
/// stale lines and are never read.
fn render_transcript(
    f: &mut Frame,
    area: Rect,
    entries: &[ChatEntryRenderCache],
    starts: &[usize],
    scroll: usize,
    hover: TranscriptHover,
    marks: TranscriptMarks<'_>,
) {
    if area.is_empty() {
        return;
    }
    let TranscriptMarks {
        selection,
        search,
        cursor,
    } = marks;
    let cursor_style = Style::default().bg(theme().cursor_line);
    let selection_style = Style::default().bg(theme().selection);
    let match_style = Style::default().bg(theme().search_match);
    let current_style = Style::default()
        .bg(theme().search_current)
        .add_modifier(Modifier::BOLD);
    let current = search.and_then(|search| search.current);

    f.buffer_mut().set_style(area, Style::default());
    let visible_end = scroll.saturating_add(area.height as usize);
    let mut y = area.y;
    for idx in transcript::entries_in(starts, scroll..visible_end) {
        // WHY: matches index the expanded projection; a collapsed tool shows
        // a different one, and its hidden matches have nothing to paint.
        let matches = search
            .filter(|search| {
                search
                    .texts
                    .get(idx)
                    .and_then(Option::as_ref)
                    .is_some_and(|(_, _, text)| *text == entries[idx].projection)
            })
            .map(|search| {
                let first = search.matches.partition_point(|found| found.entry < idx);
                let count = search.matches[first..]
                    .iter()
                    .take_while(|found| found.entry == idx)
                    .count();
                (first, &search.matches[first..first + count])
            });
        let lines = &entries[idx].lines;
        let offset = starts[idx];
        let end = (visible_end - offset).min(lines.len());
        let start = scroll.saturating_sub(offset).min(end);
        for (index, line) in lines.iter().enumerate().take(end).skip(start) {
            f.buffer_mut().set_line(area.x, y, line, area.width);
            // A hovered toggle row brightens its text; its background stays.
            if Some(y) == hover.toggle_row {
                brighten_text(f.buffer_mut(), area.x, y, line.width() as u16);
            }
            if let Some((style, columns)) = line_fill(&entries[idx], index) {
                let fill = Rect::new(
                    area.x.saturating_add(columns.start),
                    y,
                    columns.end.saturating_sub(columns.start),
                    1,
                )
                .intersection(area);
                f.buffer_mut().set_style(fill, *style);
            }
            // The cursor row spans the pane, under the selection and matches.
            if cursor
                == Some(crate::app::TranscriptRow {
                    entry: idx,
                    line: index,
                })
            {
                f.buffer_mut()
                    .set_style(Rect::new(area.x, y, area.width, 1), cursor_style);
            }
            // A hovered copy button lifts like a hovered toggle row.
            if let Some(button) = entries[idx]
                .meta
                .get(index)
                .and_then(|meta| meta.copy.as_ref())
                .filter(|button| {
                    hover.cell.is_some_and(|cell| {
                        cell.y == y && button.columns.contains(&cell.x.saturating_sub(area.x))
                    })
                })
            {
                let style = Style::default().bg(hover_bg(theme().code_bg));
                crate::render::paint(
                    f.buffer_mut(),
                    area.x,
                    y,
                    std::slice::from_ref(&button.columns),
                    style,
                );
            }
            if let Some(range) =
                selection.and_then(|(from, to)| selected_bytes(idx, &entries[idx], from, to))
                && let Some(meta) = entries[idx].meta.get(index)
            {
                let columns = crate::render::columns(
                    &meta.segments,
                    &entries[idx].projection,
                    &range,
                    crate::render::active_profile(),
                );
                crate::render::paint(f.buffer_mut(), area.x, y, &columns, selection_style);
            }
            if let Some((first, found)) = matches
                && let Some(meta) = entries[idx].meta.get(index)
            {
                for (offset, found) in found.iter().enumerate() {
                    let columns = crate::render::columns(
                        &meta.segments,
                        &entries[idx].projection,
                        &found.range,
                        crate::render::active_profile(),
                    );
                    let style = if current == Some(first + offset) {
                        current_style
                    } else {
                        match_style
                    };
                    crate::render::paint(f.buffer_mut(), area.x, y, &columns, style);
                }
            }
            y += 1;
        }
    }
}

/// Brighten the text of the `width` columns at (`x`, `y`): each colored
/// character moves halfway toward the theme's text color, so dim parts (a
/// duration, a status) brighten most and every color keeps its hue. A named
/// terminal color has no channels to mix, so it turns bold instead.
fn brighten_text(buffer: &mut ratatui::buffer::Buffer, x: u16, y: u16, width: u16) {
    let text = theme().text;
    let area = Rect::new(x, y, width, 1).intersection(buffer.area);
    for column in area.left()..area.right() {
        let cell = &mut buffer[(column, y)];
        if cell.symbol().trim().is_empty() {
            continue;
        }
        match (cell.fg, text) {
            (ratatui::style::Color::Rgb(..), ratatui::style::Color::Rgb(..)) => {
                cell.fg = mix_colors(cell.fg, text, 50);
            }
            (ratatui::style::Color::Reset, _) => {}
            _ => cell.modifier.insert(Modifier::BOLD),
        }
    }
}

/// Keep line metadata beside `lines` after a running tool heading was
/// redrawn in place with a different row count (ADR-0011).
///
/// INVARIANT: the lead and heading rows open the entry and are all chrome, so
/// rows added or removed there take empty metadata from the front.
fn realign_heading_meta(cache: &mut ChatEntryRenderCache, lines_before: usize) {
    let lines = cache.lines.len();
    if lines > lines_before {
        let added = lines - lines_before;
        cache.meta.splice(
            0..0,
            std::iter::repeat_with(crate::render::LineMeta::default).take(added),
        );
    } else if lines < lines_before {
        let removed = (lines_before - lines).min(cache.meta.len());
        cache.meta.drain(..removed);
    }
}

/// The style-only fill painted after an entry's line (ADR-0011 spike).
fn line_fill(entry: &ChatEntryRenderCache, index: usize) -> Option<&(Style, std::ops::Range<u16>)> {
    entry.meta.get(index).and_then(|meta| meta.fill.as_ref())
}

/// The projection bytes of entry `idx` inside the selection `from..to`.
fn selected_bytes(
    idx: usize,
    entry: &ChatEntryRenderCache,
    from: crate::render::Anchor,
    to: crate::render::Anchor,
) -> Option<std::ops::Range<usize>> {
    if idx < from.block || idx > to.block {
        return None;
    }
    let start = if idx == from.block { from.offset } else { 0 };
    let end = if idx == to.block {
        to.offset
    } else {
        entry.projection.len()
    };
    (start < end).then_some(start..end)
}

/// Drop a selection whose text is gone: an entry under it was removed, or
/// changed for a reason other than the newest entry growing.
///
/// WHY: offsets into a changed projection would select other text; the
/// newest entry only appends while it streams, so its offsets stay valid.
fn retain_selection(pane: &mut ChatPaneRenderState, entry_count: usize) {
    let Some(selection) = pane.selection.as_mut() else {
        return;
    };
    let ends = [selection.anchor.start.block, selection.head.start.block];
    for (end, idx) in ends.into_iter().enumerate() {
        let Some(cache) = pane.entry_caches.get(idx).filter(|_| idx < entry_count) else {
            pane.selection = None;
            return;
        };
        if selection.keys[end] != cache.key {
            if idx + 1 == entry_count {
                selection.keys[end] = cache.key;
            } else {
                pane.selection = None;
                return;
            }
        }
    }
}

/// The selection end under a screen position in the last frame's
/// transcript; a position outside it is clamped to its rows and columns.
///
/// A row of only chrome snaps to the entry's next content, or to its end.
pub(crate) fn transcript_end_at(
    pane: &ChatPaneRenderState,
    position: ratatui::layout::Position,
) -> Option<crate::app::SelectionEnd> {
    use crate::render::{Anchor, offset_at};

    let geometry = &pane.transcript;
    let area = geometry.area;
    let total = *geometry.entry_starts.last()?;
    if area.is_empty() || total == 0 {
        return None;
    }
    let row_in_view = position
        .y
        .saturating_sub(area.y)
        .min(area.height.saturating_sub(1));
    let row = geometry.scroll + usize::from(row_in_view);
    let column = position.x.saturating_sub(area.x);
    let at = |block: usize, range: std::ops::Range<usize>| crate::app::SelectionEnd {
        start: Anchor {
            block,
            offset: range.start,
        },
        end: Anchor {
            block,
            offset: range.end,
        },
    };
    let entries = geometry.entry_starts.len() - 1;
    if row >= total {
        let last = entries.checked_sub(1)?;
        let end = pane.entry_caches.get(last)?.projection.len();
        return Some(at(last, end..end));
    }
    let idx = transcript::entries_in(&geometry.entry_starts, row..row + 1).start;
    let cache = pane.entry_caches.get(idx)?;
    let line = row - geometry.entry_starts[idx];
    let profile = crate::render::active_profile();
    if let Some(range) = cache
        .meta
        .get(line)
        .and_then(|meta| offset_at(&meta.segments, &cache.projection, column, profile))
    {
        return Some(at(idx, range));
    }
    let next = cache
        .meta
        .iter()
        .skip(line + 1)
        .find_map(|meta| meta.segments.first())
        .map_or(cache.projection.len(), |segment| segment.text.start);
    Some(at(idx, next..next))
}

/// The text transcript row `row` shows, as last laid out: from its first
/// segment to its last. A row of only chrome snaps to the entry's next
/// content, or to its end, as `transcript_end_at` does.
pub(crate) fn row_text(
    pane: &ChatPaneRenderState,
    row: crate::app::TranscriptRow,
) -> Option<crate::app::SelectionEnd> {
    use crate::render::Anchor;

    let cache = pane.entry_caches.get(row.entry)?;
    let segments = cache
        .meta
        .get(row.line)
        .map(|meta| meta.segments.as_slice());
    let range = match segments {
        Some([first, .., last]) => first.text.start..last.text.end,
        Some([only]) => only.text.clone(),
        _ => {
            let next = cache
                .meta
                .iter()
                .skip(row.line + 1)
                .find_map(|meta| meta.segments.first())
                .map_or(cache.projection.len(), |segment| segment.text.start);
            next..next
        }
    };
    let at = |offset| Anchor {
        block: row.entry,
        offset,
    };
    Some(crate::app::SelectionEnd {
        start: at(range.start),
        end: at(range.end),
    })
}

/// The code a copy button under `position` copies, in the last frame's
/// transcript.
pub(crate) fn copy_button_at(
    pane: &ChatPaneRenderState,
    position: ratatui::layout::Position,
) -> Option<String> {
    let (_, cache, meta) = copy_button_under(pane, position)?;
    let button = meta.copy.as_ref()?;
    cache
        .projection
        .get(button.text.clone())
        .map(str::to_string)
}

/// Which copy button sits under `position` in the last frame, as its
/// transcript row and first column, so a hover can tell buttons apart.
pub(crate) fn copy_button_hit(
    pane: &ChatPaneRenderState,
    position: ratatui::layout::Position,
) -> Option<(usize, u16)> {
    let (row, _, meta) = copy_button_under(pane, position)?;
    Some((row, meta.copy.as_ref()?.columns.start))
}

fn copy_button_under(
    pane: &ChatPaneRenderState,
    position: ratatui::layout::Position,
) -> Option<(usize, &ChatEntryRenderCache, &crate::render::LineMeta)> {
    let geometry = &pane.transcript;
    if !geometry.area.contains(position) {
        return None;
    }
    let row = geometry.scroll + usize::from(position.y - geometry.area.y);
    let column = position.x - geometry.area.x;
    let idx = transcript::entries_in(&geometry.entry_starts, row..row + 1).start;
    let cache = pane.entry_caches.get(idx)?;
    let meta = cache
        .meta
        .get(row.checked_sub(*geometry.entry_starts.get(idx)?)?)?;
    meta.copy
        .as_ref()?
        .columns
        .contains(&column)
        .then_some((row, cache, meta))
}

/// The text a pane's selection shows, laying out any entry in it that is
/// not laid out at the transcript's width (an estimated answer).
pub(crate) fn selection_text(
    chat: &ChatModel,
    pane: &mut ChatPaneRenderState,
    thinking_wave_phase: f64,
) -> Option<String> {
    let (from, to) = pane.selection.as_ref()?.range();
    let count = chat.entries.len().min(pane.entry_caches.len());
    let last = to.block.min(count.checked_sub(1)?);
    let inputs = entry_render_inputs(chat, thinking_wave_phase);
    let (avail, width) = (pane.transcript.avail, pane.transcript.width);
    let in_selection = chat
        .entries
        .iter()
        .zip(&inputs)
        .zip(pane.entry_caches.iter_mut())
        .take(last + 1)
        .skip(from.block);
    for ((entry, input), cache) in in_selection {
        if cache.key != Some(input.key) || cache.width != width {
            render_entry(entry, cache, *input, avail, width, Instant::now());
        }
    }
    let blocks: Vec<(&str, &[crate::render::LineMeta])> = pane.entry_caches[..count]
        .iter()
        .map(|cache| (cache.projection.as_str(), cache.meta.as_slice()))
        .collect();
    let text = crate::render::copy_shown(&blocks, from, to);
    (!text.is_empty()).then_some(text)
}

fn scrollbar_thumb_geometry(
    viewport_lines: usize,
    max_scroll: usize,
    track_height: usize,
    scroll_position: usize,
) -> (usize, usize) {
    if track_height == 0 {
        return (0, 0);
    }

    let total_lines = viewport_lines.saturating_add(max_scroll);
    let thumb_height = if total_lines == 0 {
        track_height
    } else {
        viewport_lines
            .saturating_mul(track_height)
            .checked_div(total_lines)
            .unwrap_or(0)
            .max(1)
            .min(track_height)
    };
    let thumb_travel = track_height.saturating_sub(thumb_height);
    let thumb_position = scroll_position
        .min(max_scroll)
        .saturating_mul(thumb_travel)
        .checked_div(max_scroll)
        .unwrap_or(0);

    (thumb_height, thumb_position)
}

fn wrap_line(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, true)
}

fn wrap_line_raw(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, false)
}

fn wrap_line_skip(
    line: &Line<'static>,
    max_width: usize,
    skip_leading_ws: bool,
) -> Vec<Line<'static>> {
    let max_width = max_width.max(1);
    // WHY: most lines fit. Checked before the per-grapheme vector below, which
    // made restoring a session wrap every line of every tool output, collapsed
    // ones too, grapheme by grapheme. A `\n` is always its own grapheme (or the
    // tail of `\r\n`), so this matches the check on the vector.
    if line.width() <= max_width && !line.spans.iter().any(|span| span.content.contains('\n')) {
        return vec![line.clone()];
    }
    // WHY: measured per grapheme cluster, the unit ratatui places on screen.
    // Per-`char` widths count `⚠️`/`1️⃣` as one cell while they occupy two,
    // so rows overflowed the pane and ratatui clipped their tail.
    // INVARIANT: `\r\n` splits into its two chars, so rows keep every char
    // but `\n` — input cursor mapping (`visual_position`) counts on that.
    let cells: Vec<(&str, Style)> = line
        .spans
        .iter()
        .flat_map(|s| {
            s.content.graphemes(true).flat_map(move |g| match g {
                "\r\n" => vec![("\r", s.style), ("\n", s.style)],
                g => vec![(g, s.style)],
            })
        })
        .collect();
    let is_newline = |grapheme: &str| grapheme == "\n";
    let is_space = |grapheme: &str| grapheme.chars().all(char::is_whitespace);

    if line.width() <= max_width && !cells.iter().any(|(g, _)| is_newline(g)) {
        return vec![line.clone()];
    }

    let mut out = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let mut raw_end = start;
        let mut width = 0;
        let mut nl_at = None;
        while raw_end < cells.len() {
            let grapheme = cells[raw_end].0;
            if is_newline(grapheme) {
                nl_at = Some(raw_end);
                break;
            }
            let cell_width = markdown::str_display_width(grapheme);
            if raw_end > start && width + cell_width > max_width {
                break;
            }
            width += cell_width;
            raw_end += 1;
        }
        let end = nl_at.unwrap_or(raw_end);

        let break_at = if nl_at.is_some() || end >= cells.len() {
            end
        } else {
            let mut pos = end;
            while pos > start && !is_space(cells[pos - 1].0) {
                pos -= 1;
            }
            if pos > start { pos } else { end }
        };

        let mut spans: Vec<(String, Style)> = Vec::new();
        for &(grapheme, style) in &cells[start..break_at] {
            match spans.last_mut() {
                Some((t, s)) if *s == style => t.push_str(grapheme),
                _ => spans.push((grapheme.to_string(), style)),
            }
        }
        out.push(Line::from(
            spans
                .into_iter()
                .map(|(t, s)| Span::styled(t, s))
                .collect::<Vec<_>>(),
        ));

        start = break_at;
        if start < cells.len() && is_newline(cells[start].0) {
            start += 1;
        }
        if skip_leading_ws {
            while start < cells.len() && is_space(cells[start].0) && !is_newline(cells[start].0) {
                start += 1;
            }
        }
    }
    if cells.last().is_some_and(|(g, _)| is_newline(g)) {
        out.push(Line::from(Vec::<Span<'static>>::new()));
    }
    out
}

/// A dashed rule ending in its label, exactly `avail` cells wide.
///
/// WHY: sized by display width, not bytes: a non-ASCII label otherwise
/// shortens the rule, and a label wider than the pane overflows it.
fn render_separator(text: &str, avail: usize) -> Line<'static> {
    let separator_style = Style::default().fg(theme().muted).bg(theme().background);
    let background = Style::default().bg(theme().background);
    if text.is_empty() {
        return Line::from(Span::styled("─".repeat(avail), separator_style)).style(background);
    }
    let label = truncate_to_width(text, avail.saturating_sub(1));
    let dashes = avail.saturating_sub(display_width(&label) + 1);
    Line::from(vec![
        Span::styled("─".repeat(dashes), separator_style),
        Span::styled(" ", background),
        Span::styled(label, separator_style),
    ])
    .style(background)
}

fn pad_line_to_width(line: &mut Line<'static>, width: usize, style: Style) {
    let pad = width.saturating_sub(line.width());
    if pad > 0 {
        line.spans.push(Span::styled(" ".repeat(pad), style));
    }
}

fn should_show_new_session_page(chat: &ChatModel) -> bool {
    should_show_new_session_page_for_state(
        chat.entries.is_empty(),
        chat.agent_busy,
        chat.pending_confirmation.is_some(),
    )
}

fn should_show_new_session_page_for_state(
    entries_empty: bool,
    agent_busy: bool,
    pending_confirmation: bool,
) -> bool {
    entries_empty && !agent_busy && !pending_confirmation
}

fn new_session_input_height(input: &str, input_width: u16, max_height: u16) -> u16 {
    if max_height == 0 {
        return 0;
    }

    let input_inner = input_width.saturating_sub(2).max(1) as usize;
    let input_wrapped = if input.is_empty() {
        1
    } else {
        wrap_line_raw(&Line::from(Span::raw(input.to_string())), input_inner).len()
    };
    (input_wrapped as u16 + 2).max(3).min(max_height)
}

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let sessions = SessionCatalogView::with_daemon(
        &app.picker_sessions(),
        &app.picker_awaiting(),
        app.session.store.current_id,
    );
    let Some(workspace) = app.chat.workspace.as_mut() else {
        app.render.chat_workspace.clear();
        return;
    };

    if area.height == 0 || area.width == 0 {
        app.render.chat_workspace.clear();
        return;
    }

    let workspace_render = &mut app.render.chat_workspace;
    let show_tab_bar = !tab_bar_tab_ids(workspace).is_empty();
    let pane_area = if show_tab_bar {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(area);
        render_tab_bar(f, chunks[0], workspace, workspace_render, &sessions);
        chunks[1]
    } else {
        workspace_render.hovered_tab = None;
        workspace_render.tab_hit_areas.clear();
        area
    };

    // WHY clone: the layout is read while panes borrow the workspace mutably.
    let ide = workspace.ide.clone();
    let ide_areas = ide.areas(pane_area);
    // A sidebar too wide for the window is not drawn and cannot hold focus.
    let focus = match ide.focus() {
        ChatRegion::Sidebar if ide_areas.sidebar.is_none() => ChatRegion::Panes,
        focus => focus,
    };
    workspace_render.ide_area = pane_area;
    workspace_render.ide_areas = ide_areas;
    let hovered_separator = workspace_render.hovered_separator;
    let dragging_separator = workspace_render.dragging_separator;
    let panes_area = ide_areas.panes;

    let layout = workspace.layout(panes_area);
    let collapsed = matches!(layout, PaneLayout::Collapsed { .. });
    let panes = match layout {
        PaneLayout::Expanded(panes) => panes,
        PaneLayout::Collapsed { tab_id, area } => vec![(tab_id, area)],
    };
    let pane_separators = workspace.pane_separators(panes_area);
    workspace_render.pane_hit_areas = panes
        .iter()
        .filter(|(_, area)| area.width > 0 && area.height > 0)
        .map(|(id, area)| HitArea {
            id: *id,
            area: *area,
        })
        .collect();

    let thinking_wave_phase = app.render.thinking_wave_phase;
    app.render
        .chat_panes
        .retain(|tab_id, _| workspace.tab(*tab_id).is_some());
    let pane_render_states = &mut app.render.chat_panes;
    let shell_sessions = &mut app.shell.sessions;

    for (tab_id, pane_rect) in panes {
        if pane_rect.width == 0 || pane_rect.height == 0 {
            continue;
        }
        let is_focused = workspace.focused_pane_tab_id() == tab_id;
        let Some(tab) = workspace.tab_mut(tab_id) else {
            continue;
        };
        let pane_render = pane_render_states.entry(tab_id).or_default();
        draw_chat_pane(
            f,
            &mut tab.chat,
            pane_render,
            ChatPaneRenderInput {
                area: pane_rect,
                thinking_wave_phase,
                sessions: &sessions,
                is_focused,
                composer_focused: is_focused && focus == ChatRegion::Panes,
            },
        );
    }
    separators::render_pane_separators(f, &pane_separators);

    if collapsed {
        render_collapsed_split_badge(f, panes_area);
    }

    let look = |separator: RegionSeparator, region: ChatRegion| SeparatorLook {
        active: focus == region,
        highlighted: hovered_separator == Some(separator) || dragging_separator == Some(separator),
    };
    if let Some(terminal_area) = ide_areas.terminal {
        let focused_tab = workspace.focused_tab();
        let session = focused_tab
            .and_then(|tab| tab.shell_session_id)
            .filter(|session_id| shell_sessions.contains_key(session_id));
        let muted = focused_tab.is_some_and(|tab| tab.chat.pending_confirmation.is_some());
        let mut prepare_shell = |session_id, cols, rows| {
            crate::shell::prepare_render_snapshot(shell_sessions, session_id, cols, rows)
        };
        let state = render_terminal_pane(
            f,
            session,
            &mut prepare_shell,
            terminal_area,
            focus == ChatRegion::Terminal,
            muted,
        );
        if let Some(separator_area) = ide_areas.terminal_separator {
            let (label, hint) = terminal_separator_text(state, focus == ChatRegion::Terminal);
            render_labelled_line(
                f,
                separator_area,
                label,
                hint,
                look(RegionSeparator::Terminal, ChatRegion::Terminal),
            );
        }
    }
    if let Some(sidebar_area) = ide_areas.sidebar {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok();
        let root_label =
            crate::view::status_bar::display_dir(&app.session.terminal_dir, home.as_deref());
        sidebar::render_sidebar(
            f,
            sidebar_area,
            &mut app.sidebar.model,
            &root_label,
            focus == ChatRegion::Sidebar,
            app.render.ui.file_icons,
            workspace_render,
        );
    }
    if let Some(separator_area) = ide_areas.sidebar_separator {
        let sidebar_look = look(RegionSeparator::Sidebar, ChatRegion::Sidebar);
        render_line(f, separator_area, sidebar_look);
        if let Some(terminal_separator) = ide_areas.terminal_separator {
            render_junction(f, separator_area.x, terminal_separator.y, sidebar_look);
        }
    }
}

/// The terminal separator's label and key hint for what the pane shows.
fn terminal_separator_text(state: TerminalState, focused: bool) -> (&'static str, &'static str) {
    match (state, focused) {
        (TerminalState::Exited, true) => ("Terminal · exited", "Enter restarts · Ctrl+X hide"),
        (TerminalState::Exited, false) => ("Terminal · exited", "! restarts"),
        (_, true) => ("Terminal", "Ctrl+X hide · Ctrl+K chat"),
        (_, false) => ("Terminal", "Ctrl+J focus"),
    }
}

fn render_tab_bar(
    f: &mut Frame,
    area: Rect,
    workspace: &ChatWorkspace,
    workspace_render: &mut ChatWorkspaceRenderState,
    sessions: &SessionCatalogView,
) {
    let mut spans = Vec::new();
    let mut hit_areas = Vec::new();
    let mut close_hit_areas = Vec::new();
    let mut x = area.x;
    let tab_groups = tab_bar_tab_groups(workspace);
    let mut idx = 0;

    for group in tab_groups {
        if idx > 0 {
            push_tab_bar_gap(&mut spans, &mut x);
        }
        for tab_id in group {
            push_tab_bar_tab(
                &mut spans,
                &mut hit_areas,
                &mut close_hit_areas,
                &mut x,
                TabBarTabInput {
                    area,
                    workspace,
                    sessions,
                    index: idx,
                    tab_id,
                    hovered: workspace_render.hovered_tab == Some(tab_id),
                },
            );
            idx += 1;
        }
    }

    workspace_render.tab_hit_areas = hit_areas;
    workspace_render.tab_close_hit_areas = close_hit_areas;
    if spans.is_empty() {
        spans.push(Span::styled(
            " New ",
            Style::default().fg(theme().muted).bg(theme().surface),
        ));
    }
    let line = Line::from(spans).style(Style::default().bg(theme().surface));
    f.render_widget(Paragraph::new(Text::from(vec![line])), area);

    if let Some(tab_id) = workspace_render.hovered_tab
        && let Some(tab) = workspace.tab(tab_id)
        && !tab.chat.agent_busy
        && tab.chat.pending_confirmation.is_none()
        && let Some(hit) = workspace_render
            .tab_close_hit_areas
            .iter()
            .find(|hit| hit.id == tab_id)
    {
        f.buffer_mut().set_line(
            hit.area.x,
            hit.area.y,
            &Line::from(Span::styled(
                "×",
                Style::default()
                    .fg(theme().error)
                    .bg(hover_bg(theme().surface))
                    .add_modifier(Modifier::BOLD),
            )),
            1,
        );
    }
}

fn push_tab_bar_gap(spans: &mut Vec<Span<'static>>, x: &mut u16) {
    spans.push(Span::styled(" ", Style::default().bg(theme().background)));
    *x = (*x).saturating_add(1);
}

struct TabBarTabInput<'a> {
    area: Rect,
    workspace: &'a ChatWorkspace,
    sessions: &'a SessionCatalogView,
    index: usize,
    tab_id: ChatTabId,
    /// Whether the pointer rests on this tab, which lifts its background.
    hovered: bool,
}

fn push_tab_bar_tab(
    spans: &mut Vec<Span<'static>>,
    hit_areas: &mut Vec<HitArea>,
    close_hit_areas: &mut Vec<HitArea>,
    x: &mut u16,
    input: TabBarTabInput<'_>,
) {
    let TabBarTabInput {
        area,
        workspace,
        sessions,
        index,
        tab_id,
        hovered,
    } = input;
    let Some(tab) = workspace.tab(tab_id) else {
        return;
    };
    let title = tab
        .session_id
        .and_then(|id| sessions.sessions.iter().find(|info| info.id == id))
        .map(|info| {
            let title = info.title.trim();
            if title.is_empty() { "Untitled" } else { title }
        })
        .unwrap_or("Untitled");
    let pending_confirmation = tab.chat.pending_confirmation.is_some();
    let status = if pending_confirmation {
        Some(" ?".to_string())
    } else if tab.chat.agent_busy {
        tab.chat
            .thinking_anim
            .as_ref()
            .map(|anim| format!(" {}", anim.current()))
    } else {
        None
    };
    let number = format!(" {}", index + 1);
    let mut label = format!(" {}", truncate_to_width(title, 18));
    if !tab.chat.input.is_empty() {
        label.push_str(" D");
    }
    label.push(' ');

    let width = display_width(&number)
        .saturating_add(status.as_deref().map_or(0, display_width))
        .saturating_add(display_width(&label)) as u16;
    if *x < area.x.saturating_add(area.width) {
        let available = area.x.saturating_add(area.width).saturating_sub(*x);
        let visible_width = width.min(available);
        hit_areas.push(HitArea {
            id: tab.id,
            area: Rect {
                x: *x,
                y: area.y,
                width: visible_width,
                height: area.height,
            },
        });
        if visible_width == width && width > 0 {
            close_hit_areas.push(HitArea {
                id: tab.id,
                area: Rect {
                    x: (*x).saturating_add(width).saturating_sub(1),
                    y: area.y,
                    width: 1,
                    height: area.height,
                },
            });
        }
    }
    *x = (*x).saturating_add(width);

    // A hovered tab lifts its background the same way the sticky prompt row
    // does, so every clickable surface answers the pointer the same way.
    let bg = if hovered {
        hover_bg(theme().surface)
    } else {
        theme().surface
    };
    let style = if tab.id == workspace.focused_tab_id() {
        Style::default()
            .fg(theme().accent)
            .bg(bg)
            .add_modifier(Modifier::BOLD)
    } else if workspace.is_tab_visible(tab.id) {
        Style::default().fg(theme().text).bg(bg)
    } else {
        Style::default().fg(theme().muted).bg(bg)
    };
    spans.push(Span::styled(number, style));
    if let Some(status) = status {
        let status_style = if pending_confirmation {
            Style::default()
                .fg(theme().warn)
                .bg(bg)
                .add_modifier(Modifier::BOLD | Modifier::SLOW_BLINK)
        } else {
            style
        };
        spans.push(Span::styled(status, status_style));
    }
    spans.push(Span::styled(label, style));
}

fn tab_bar_tab_ids(workspace: &ChatWorkspace) -> Vec<ChatTabId> {
    workspace.session_tab_ids()
}

fn tab_bar_tab_groups(workspace: &ChatWorkspace) -> Vec<Vec<ChatTabId>> {
    workspace.session_tab_groups()
}

fn render_collapsed_split_badge(f: &mut Frame, area: Rect) {
    let text = " splits hidden ";
    let width = text.len() as u16;
    if area.width < width || area.height == 0 {
        return;
    }
    let badge = Rect {
        x: area.x + area.width - width,
        y: area.y,
        width,
        height: 1,
    };
    f.render_widget(
        Paragraph::new(Text::from(Line::from(Span::styled(
            text,
            Style::default()
                .fg(theme().warn)
                .bg(theme().surface)
                .add_modifier(Modifier::BOLD),
        )))),
        badge,
    );
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncates `text` to `max_width` display columns, appending an ellipsis when
/// it does not fit. Grapheme-aware, so wide and combining characters never
/// overshoot the budget.
pub(super) fn truncate_to_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }

    let content_width = max_width.saturating_sub(display_width("…"));
    let mut out = String::new();
    let mut used = 0usize;
    for grapheme in text.graphemes(true) {
        let width = display_width(grapheme);
        if used.saturating_add(width) > content_width {
            break;
        }
        out.push_str(grapheme);
        used = used.saturating_add(width);
    }
    out.push('…');
    out
}

/// Line range a user message occupies in the transcript — the same basis as
/// [`ChatModel::scroll`].
#[derive(Clone, Copy)]
struct UserMessageRange {
    entry_idx: usize,
    line_start: usize,
    line_end: usize,
}

/// Syntect time one chat pane may spend per frame before code shows plain.
///
/// WHY: half a 60 fps frame; the rest of a cold answer highlights over the
/// following frames instead of stalling the first.
const HIGHLIGHT_FRAME_BUDGET: Duration = Duration::from_millis(8);

/// What decides how an entry renders this frame.
#[derive(Clone, Copy)]
struct EntryRenderInput {
    key: u64,
    markdown_mode: markdown::MarkdownRenderMode,
    live_thought: Option<LiveThought>,
    /// The agent whose answer rail this entry draws with.
    agent: AgentType,
    /// Blank rows setting the entry apart from the one before.
    lead_rows: usize,
    /// Columns the entry's rows are indented by.
    indent: usize,
}

/// The agent each entry belongs to.
///
/// A turn's footer names the agent that answered it, and the entries of that
/// turn sit above it. Walking backwards lets every entry see its own footer;
/// a prompt starts the next turn, whose answer has no footer yet and so runs
/// as `current`. Entries before the first prompt or without a footer also
/// fall back to `current`.
fn entry_agents(entries: &[crate::model::chat::ChatEntry], current: AgentType) -> Vec<AgentType> {
    let mut agents = vec![current; entries.len()];
    let mut agent = current;
    for (idx, entry) in entries.iter().enumerate().rev() {
        match entry.kind {
            ChatEntryKind::ResponseFooter => {
                agent = entry
                    .text
                    .split('|')
                    .next()
                    .map(str::trim)
                    .and_then(AgentType::from_name)
                    .unwrap_or(current);
                agents[idx] = agent;
            }
            ChatEntryKind::UserMessage => {
                agents[idx] = agent;
                agent = current;
            }
            _ => agents[idx] = agent,
        }
    }
    agents
}

/// Columns a run of two or more adjacent tool calls (such as one response's
/// parallel calls) is indented by, which sets the run in from lone entries.
const TOOL_RUN_INDENT: usize = 1;

/// Indent of every entry: `TOOL_RUN_INDENT` for a tool call next to another.
fn entry_indents(entries: &[crate::model::chat::ChatEntry]) -> Vec<usize> {
    let is_call = |idx: Option<usize>| {
        idx.and_then(|idx| entries.get(idx))
            .is_some_and(|entry| entry.kind == ChatEntryKind::ToolCall)
    };
    (0..entries.len())
        .map(|idx| {
            let in_run =
                is_call(Some(idx)) && (is_call(idx.checked_sub(1)) || is_call(Some(idx + 1)));
            if in_run { TOOL_RUN_INDENT } else { 0 }
        })
        .collect()
}

fn is_tool_entry(kind: &ChatEntryKind) -> bool {
    matches!(
        kind,
        ChatEntryKind::ToolCall | ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError
    )
}

/// Blank rows before an entry: one between unlike neighbours, such as a
/// thought and the tool calls after it, and none inside a run of tool calls,
/// between segments of one answer, or before the footer and separator that
/// close a turn.
fn lead_rows(previous: Option<&ChatEntryKind>, kind: &ChatEntryKind) -> usize {
    match (previous, kind) {
        (None, _) | (_, ChatEntryKind::ResponseFooter | ChatEntryKind::Separator) => 0,
        (Some(ChatEntryKind::Separator), _) => 0,
        (Some(ChatEntryKind::AssistantToken), ChatEntryKind::AssistantToken) => 0,
        (Some(previous), kind) if is_tool_entry(previous) && is_tool_entry(kind) => 0,
        _ => 1,
    }
}

/// The answer still streaming: the newest one while the agent is busy.
fn streaming_answer_idx(chat: &ChatModel) -> Option<usize> {
    chat.agent_busy
        .then(|| {
            chat.entries
                .iter()
                .rposition(|entry| entry.kind == ChatEntryKind::AssistantToken)
        })
        .flatten()
}

fn entry_render_inputs(chat: &ChatModel, thinking_wave_phase: f64) -> Vec<EntryRenderInput> {
    let agent_busy = chat.agent_busy;
    let streaming_idx = streaming_answer_idx(chat);
    // Thought deltas only ever extend the newest entry, so only it can still be streaming.
    let last_entry_idx = chat.entries.len().checked_sub(1);
    let thought_elapsed = chat
        .thought_started_at
        .or(chat.thinking_started_at)
        .map(|started| started.elapsed())
        .unwrap_or_default();
    let indents = entry_indents(&chat.entries);
    let agents = entry_agents(&chat.entries, chat.current_agent);
    chat.entries
        .iter()
        .enumerate()
        .map(|(entry_idx, entry)| {
            let indent = indents[entry_idx];
            let agent = agents[entry_idx];
            let lead_rows = lead_rows(
                entry_idx
                    .checked_sub(1)
                    .map(|previous| &chat.entries[previous].kind),
                &entry.kind,
            );
            let markdown_mode = if Some(entry_idx) == streaming_idx {
                markdown::MarkdownRenderMode::Streaming
            } else {
                markdown::MarkdownRenderMode::Final
            };
            let live_thought = match entry.kind {
                ChatEntryKind::Thought { duration: None, .. }
                    if agent_busy && Some(entry_idx) == last_entry_idx =>
                {
                    Some(LiveThought {
                        phase: thinking_wave_phase,
                        elapsed: thought_elapsed,
                    })
                }
                _ => None,
            };
            let mut hasher = RenderKeyHasher::default();
            render_cache_key(entry, markdown_mode, live_thought.is_some()).hash(&mut hasher);
            (lead_rows, indent, agent.name()).hash(&mut hasher);
            EntryRenderInput {
                key: hasher.finish(),
                markdown_mode,
                live_thought,
                agent,
                lead_rows,
                indent,
            }
        })
        .collect()
}

fn render_entry(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
    width: u16,
    deadline: Instant,
) {
    let deferred_before = markdown::deferred_highlight_lines();
    let layout =
        markdown::with_highlight_deadline(deadline, || entry_layout(entry, cache, input, avail));
    cache.highlight_pending = markdown::deferred_highlight_lines() != deferred_before;
    // Only a streaming (or still highlighting) answer re-renders often enough
    // to keep its blocks; a finished one would hold its rows twice.
    if input.markdown_mode == markdown::MarkdownRenderMode::Final && !cache.highlight_pending {
        {
            cache.render_parts = crate::render::MarkdownLayoutCache::default();
        }
    }
    store_layout(cache, layout);
    cache.key = Some(input.key);
    cache.width = width;
}

/// Every entry kind as Render Blocks (ADR-0011); tool calls still draw their
/// old lines as chrome until they move (P1b).
fn entry_layout(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
) -> crate::render::BlockLayout {
    use crate::render::BlockLayout;
    cache.lead_rows = input.lead_rows;
    cache.indent = input.indent.min(avail.saturating_sub(1));
    let mut layout = BlockLayout::chrome(vec![Line::default(); input.lead_rows]);
    let body = entry_body_layout(entry, cache, input, avail - cache.indent);
    layout.append(match cache.indent {
        0 => body,
        indent => body.prefixed(|_| Span::raw(" ".repeat(indent))),
    });
    layout
}

fn entry_body_layout(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
) -> crate::render::BlockLayout {
    use crate::render::BlockLayout;
    match &entry.kind {
        ChatEntryKind::UserMessage => messages::render_user_block(&entry.text, avail),
        ChatEntryKind::AssistantToken => messages::render_assistant_blocks(
            &entry.text,
            avail,
            input.markdown_mode,
            input.agent.color(),
            &mut cache.render_parts,
        ),
        ChatEntryKind::Thought { duration, expanded } => messages::render_thought_block(
            &entry.text,
            avail,
            *duration,
            *expanded,
            input.live_thought,
            &mut cache.render_parts,
        ),
        ChatEntryKind::ToolCall => {
            tool_calls::render_tool_call_block(&entry.text, avail, entry.action.as_ref(), cache)
        }
        kind @ (ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError) => {
            messages::render_tool_output_block(
                *kind == ChatEntryKind::ToolSuccess,
                &entry.text,
                avail,
            )
        }
        ChatEntryKind::ResponseFooter => messages::render_footer_block(&entry.text, avail),
        ChatEntryKind::Separator => BlockLayout::chrome(vec![render_separator(&entry.text, avail)]),
    }
}

/// Keep the drawable lines where the view reads them and the text map and
/// projection beside them.
fn store_layout(cache: &mut ChatEntryRenderCache, layout: crate::render::BlockLayout) {
    let (lines, meta) = layout.lines.into_iter().map(|line| line.split()).unzip();
    cache.lines = lines;
    cache.meta = meta;
    cache.projection = layout.text;
}

/// Rows of an answer not rendered at this width, estimated from its text.
fn estimated_rows(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    key: u64,
    width: u16,
    avail: usize,
) -> usize {
    match cache.estimate {
        Some((estimate_key, estimate_width, rows))
            if estimate_key == key && estimate_width == width =>
        {
            rows
        }
        _ => {
            let rows = estimate_assistant_rows(&entry.text, avail);
            cache.estimate = Some((key, width, rows));
            rows
        }
    }
}

/// Rows of every prompt, without the blank rows that set it apart.
fn user_message_ranges(
    entries: &[crate::model::chat::ChatEntry],
    starts: &[usize],
    inputs: &[EntryRenderInput],
) -> Vec<UserMessageRange> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(entry_idx, entry)| {
            let line_start = starts[entry_idx] + inputs[entry_idx].lead_rows;
            let line_end = starts[entry_idx + 1];
            (entry.kind == ChatEntryKind::UserMessage && line_end > line_start).then_some(
                UserMessageRange {
                    entry_idx,
                    line_start,
                    line_end,
                },
            )
        })
        .collect()
}

/// Clamp the scroll (`None` follows the end) and decide the sticky header.
fn resolve_scroll(
    total_lines: usize,
    track_lines: usize,
    requested: Option<usize>,
    user_msg_ranges: &[UserMessageRange],
) -> (usize, usize, Option<UserMessageRange>) {
    // The header names the prompt the *top visible line* belongs to, and only
    // when that prompt has itself scrolled out of sight. Taking the prompt
    // governing the top line (rather than any prompt above it) is what stops a
    // stale header hanging over the next prompt once that one reaches the top.
    let pinned_at = |scroll: usize| -> Option<UserMessageRange> {
        user_msg_ranges
            .iter()
            .rev()
            .find(|range| range.line_start <= scroll)
            .filter(|range| range.line_end <= scroll)
            .copied()
    };
    // WHY: The header costs a transcript row, so the scroll clamp depends on
    // whether it is shown — while whether it is shown depends on the resulting
    // scroll position. Lay out both ways and keep the one that agrees with
    // itself, preferring the header when both do.
    let layout = |reserve_header: bool| {
        let viewport = track_lines - usize::from(reserve_header);
        let max_scroll = total_lines.saturating_sub(viewport);
        let scroll = requested.map_or(max_scroll, |scroll| scroll.min(max_scroll));
        (max_scroll, scroll, pinned_at(scroll))
    };

    // A one-row transcript has no row to give up, so it never pins a header.
    match (track_lines > 1).then(|| layout(true)) {
        Some(resolved @ (_, _, Some(_))) => resolved,
        // Reserving the row scrolled us onto the next prompt, which needs no
        // header after all — fall back to the full-height layout.
        _ => {
            let (max_scroll, scroll, _) = layout(false);
            (max_scroll, scroll, None)
        }
    }
}

struct ChatPaneRenderInput<'a> {
    area: Rect,
    thinking_wave_phase: f64,
    sessions: &'a SessionCatalogView,
    /// The pane is the workspace's focused pane (overlays, confirmations).
    is_focused: bool,
    /// Keys reach this pane's composer: it is focused and the chat region,
    /// not the terminal pane or sidebar, has focus.
    composer_focused: bool,
}

fn draw_chat_pane(
    f: &mut Frame,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    input: ChatPaneRenderInput<'_>,
) {
    let ChatPaneRenderInput {
        area,
        thinking_wave_phase,
        sessions,
        is_focused,
        composer_focused,
    } = input;
    pane_render.detail_toggle_areas.clear();
    pane_render.version_area = None;

    if should_show_new_session_page(chat) {
        let show_slash = composer_focused && should_show_slash_pane(chat);
        let show_mention = composer_focused && should_show_mention_pane(chat);
        let input_area = render_new_session_page(
            f,
            area,
            chat,
            pane_render,
            thinking_wave_phase,
            composer_focused,
        );
        if is_focused && show_slash && input_area.width > 0 && input_area.height > 0 {
            render_slash_pane(f, chat, thinking_wave_phase, input_area);
        }
        if is_focused && show_mention && input_area.width > 0 && input_area.height > 0 {
            render_mention_pane(f, chat, thinking_wave_phase, input_area);
        }
        if is_focused && composer_focused && input_area.width > 0 && input_area.height > 0 {
            render_history_search_pane(f, chat, input_area);
        }
        if is_focused {
            render_chat_overlays(f, chat, pane_render, sessions, area);
        }
        return;
    }

    let input_inner = (area.width.saturating_sub(2) as usize).max(1);
    pane_render.input_width = input_inner;
    // While the user answers an interactive `bash` prompt, the composer shows
    // the ephemeral input buffer instead of the chat draft (kept underneath).
    let input_text = if chat.interactive_call_id.is_some() {
        &chat.interactive_buffer
    } else {
        &chat.input
    };
    let input_wrapped = if input_text.is_empty() {
        1
    } else {
        wrap_line_raw(&Line::from(Span::raw(input_text.clone())), input_inner).len()
    };
    let searching = pane_render
        .search
        .as_ref()
        .is_some_and(|search| !search.parked);
    // The Find bar and the transcript mode bar each take the composer's place.
    let composer_hidden = searching || pane_render.transcript_mode.is_some();
    let input_height = if composer_hidden {
        3
    } else {
        (input_wrapped + 2)
            .min(area.height.saturating_sub(3) as usize)
            .max(3) as u16
    };
    let show_slash = composer_focused && !composer_hidden && should_show_slash_pane(chat);
    let show_mention = composer_focused && !composer_hidden && should_show_mention_pane(chat);
    let confirmation_height = if is_focused {
        confirmation_pane_height(chat, area, input_height)
    } else {
        0
    };

    let layout_constraints = if confirmation_height > 0 {
        vec![
            Constraint::Min(1),
            Constraint::Length(confirmation_height),
            Constraint::Length(input_height),
        ]
    } else {
        vec![Constraint::Min(1), Constraint::Length(input_height)]
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(layout_constraints)
        .split(area);
    let chat_area = chunks[0];
    let confirmation_area = if confirmation_height > 0 {
        Some(chunks[1])
    } else {
        None
    };
    let input_area = chunks[chunks.len().saturating_sub(1)];

    // WHY: Two gutter columns, the gap before the scrollbar, and the scrollbar
    // column; wrap width must match `content_area` or lines clip.
    let avail = (chat_area.width.saturating_sub(4) as usize).max(1);
    let width = chat_area.width;

    // WHY: A blank one-cell gutter replaces the frame so the transcript keeps
    // its spacing (and geometry) without drawing border lines; with no title
    // row, the transcript starts at the pane's top.
    let msg_block = Block::default().padding(Padding::new(1, 1, 0, 1));

    f.render_widget(&msg_block, chat_area);

    let inner = msg_block.inner(chat_area);
    let transcript_outer_area = inner;

    let (transcript_track_area, status_area) = if chat.agent_busy {
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(transcript_outer_area);
        (parts[0], Some(parts[1]))
    } else {
        (transcript_outer_area, None)
    };
    let track_lines = transcript_track_area.height as usize;

    let entry_count = chat.entries.len();
    pane_render
        .entry_caches
        .resize_with(entry_count, ChatEntryRenderCache::default);
    pane_render.entry_caches.truncate(entry_count);
    // Search runs before the layout, since revealing a match can expand its
    // block. A new query starts from the entry at the last frame's top row.
    let top_entry = pane_render
        .transcript
        .entry_starts
        .partition_point(|&start| start <= pane_render.transcript.scroll)
        .saturating_sub(1);
    let reveal = pane_render.search.as_mut().and_then(|search| {
        search::refresh(
            search,
            chat,
            avail,
            top_entry,
            Instant::now() + HIGHLIGHT_FRAME_BUDGET,
        );
        let entry = search::prepare_reveal(search, chat)?;
        Some((entry, search.matches[search.current?].range.clone()))
    });
    let inputs = entry_render_inputs(chat, thinking_wave_phase);
    let deadline = Instant::now() + HIGHLIGHT_FRAME_BUDGET;
    let is_fresh =
        |cache: &ChatEntryRenderCache, key: u64| cache.key == Some(key) && cache.width == width;

    // Every entry gets a height: exact once rendered at this width, estimated
    // for an answer out of view. Other kinds render now: they never reach
    // syntect, so they are cheap, and their heights stay exact.
    let mut rendered = vec![false; entry_count];
    let mut heights = Vec::with_capacity(entry_count);
    for (idx, entry) in chat.entries.iter().enumerate() {
        let cache = &mut pane_render.entry_caches[idx];
        let input = inputs[idx];
        let lines_before = cache.lines.len();
        if is_fresh(cache, input.key)
            && entry.kind == ChatEntryKind::ToolCall
            && !refresh_running_tool_heading(
                &mut cache.lines,
                cache.lead_rows,
                cache.indent,
                entry.action.as_ref(),
                &mut cache.tool_heading,
                avail,
            )
        {
            cache.key = None;
        }
        realign_heading_meta(cache, lines_before);
        if !is_fresh(cache, input.key) && entry.kind != ChatEntryKind::AssistantToken {
            render_entry(entry, cache, input, avail, width, deadline);
            rendered[idx] = true;
        }
        // The streaming heading's colour wave and elapsed count move every frame;
        // the body stays cached.
        if let (Some(live), ChatEntryKind::Thought { duration, expanded }) =
            (input.live_thought, &entry.kind)
            && let Some(heading) = cache.lines.get_mut(cache.lead_rows)
        {
            *heading = render_thought_heading(*duration, *expanded, Some(live));
        }
        heights.push(if is_fresh(cache, input.key) {
            cache.lines.len()
        } else {
            input.lead_rows + estimated_rows(entry, cache, input.key, width, avail)
        });
    }

    // Render what the viewport shows, then lay out again: the real heights
    // move rows below them, and may pull more entries into view. Each pass
    // renders at least one entry, and an entry renders once a frame.
    let mut starts = transcript::entry_starts(&heights);
    let mut requested = (!chat.auto_scroll).then(|| match pane_render.scroll_anchor {
        Some(anchor) if anchor.scroll == chat.scroll && anchor.entry_idx < entry_count => {
            transcript::anchored_scroll(&starts, anchor)
        }
        _ => chat.scroll,
    });
    // The current match's row sits a third of the way down the viewport.
    if let Some((idx, range)) = reveal.filter(|(idx, _)| *idx < entry_count) {
        let cache = &mut pane_render.entry_caches[idx];
        if !is_fresh(cache, inputs[idx].key) {
            render_entry(
                &chat.entries[idx],
                cache,
                inputs[idx],
                avail,
                width,
                deadline,
            );
            rendered[idx] = true;
            heights[idx] = cache.lines.len();
            starts = transcript::entry_starts(&heights);
        }
        let row = starts[idx] + search::match_row(cache, &range);
        requested = Some(row.saturating_sub(track_lines / 3));
        chat.auto_scroll = false;
        // In transcript mode the cursor lands on the match.
        if let Some(mode) = pane_render.transcript_mode.as_mut() {
            mode.cursor = crate::app::TranscriptRow {
                entry: idx,
                line: row - starts[idx],
            };
            mode.reveal = false;
        }
    }
    // A moved transcript cursor is laid out and scrolled just into view.
    if let Some(mode) = pane_render
        .transcript_mode
        .as_mut()
        .filter(|mode| mode.reveal && entry_count > 0)
    {
        mode.reveal = false;
        let idx = mode.cursor.entry.min(entry_count - 1);
        let cache = &mut pane_render.entry_caches[idx];
        if !is_fresh(cache, inputs[idx].key) {
            render_entry(
                &chat.entries[idx],
                cache,
                inputs[idx],
                avail,
                width,
                deadline,
            );
            rendered[idx] = true;
            heights[idx] = cache.lines.len();
            starts = transcript::entry_starts(&heights);
        }
        let line = if idx == mode.cursor.entry {
            mode.cursor.line
        } else {
            usize::MAX
        };
        mode.cursor = crate::app::TranscriptRow {
            entry: idx,
            line: line.min(cache.lines.len().saturating_sub(1)),
        };
        let row = starts[idx] + mode.cursor.line;
        // WHY: one row short of the track, so a pinned prompt header cannot
        // cover the cursor's row.
        let viewport = track_lines.saturating_sub(1).max(1);
        let current = requested.unwrap_or_else(|| starts[entry_count].saturating_sub(track_lines));
        let target = if row < current {
            Some(row)
        } else if row >= current + viewport {
            Some(row + 1 - viewport)
        } else {
            None
        };
        if let Some(target) = target {
            requested = Some(target);
            chat.auto_scroll = false;
        }
    }
    let (max_scroll, scroll_pos, pinned) = loop {
        let user_msg_ranges = user_message_ranges(&chat.entries, &starts, &inputs);
        let (max_scroll, scroll, pinned) = resolve_scroll(
            starts[entry_count],
            track_lines,
            requested,
            &user_msg_ranges,
        );
        let caches = &pane_render.entry_caches;
        let stale: Vec<usize> = transcript::entries_in(&starts, scroll..scroll + track_lines)
            .filter(|&idx| {
                !rendered[idx]
                    && (!is_fresh(&caches[idx], inputs[idx].key) || caches[idx].highlight_pending)
            })
            .collect();
        if stale.is_empty() {
            break (max_scroll, scroll, pinned);
        }
        let anchor = requested.map(|_| {
            transcript::anchor_at(&starts, scroll, track_lines, |idx| {
                is_fresh(&caches[idx], inputs[idx].key)
            })
        });
        for idx in stale {
            let cache = &mut pane_render.entry_caches[idx];
            render_entry(
                &chat.entries[idx],
                cache,
                inputs[idx],
                avail,
                width,
                deadline,
            );
            rendered[idx] = true;
            heights[idx] = cache.lines.len();
        }
        starts = transcript::entry_starts(&heights);
        if let Some(anchor) = anchor {
            requested = Some(transcript::anchored_scroll(&starts, anchor));
        }
    };

    chat.scroll = scroll_pos;
    if chat.scroll >= max_scroll {
        chat.auto_scroll = true;
    }
    chat.max_scroll = max_scroll;
    chat.viewport_rows = track_lines.saturating_sub(usize::from(pinned.is_some()));
    pane_render.pending_detail_viewport_adjustment = None;
    pane_render.scroll_anchor = Some(transcript::anchor_at(
        &starts,
        scroll_pos,
        track_lines,
        |_| true,
    ));
    let in_view = transcript::entries_in(&starts, scroll_pos..scroll_pos + track_lines);
    // A search still building texts needs frames too, as pending highlights do.
    pane_render.highlight_pending = in_view
        .clone()
        .any(|idx| pane_render.entry_caches[idx].highlight_pending)
        || pane_render
            .search
            .as_ref()
            .is_some_and(|search| !search.complete);
    retain_selection(pane_render, entry_count);
    // Entries can shrink or leave under the cursor (compaction, `/clear`).
    if entry_count == 0 {
        pane_render.transcript_mode = None;
    } else if let Some(mode) = pane_render.transcript_mode.as_mut() {
        mode.cursor.entry = mode.cursor.entry.min(entry_count - 1);
        let lines = pane_render.entry_caches[mode.cursor.entry].lines.len();
        mode.cursor.line = mode.cursor.line.min(lines.saturating_sub(1));
    }

    // The heading row toggles the entry; an expanded tool call also keeps its
    // trailing "show less" row clickable.
    let mut detail_toggle_lines = Vec::new();
    for idx in in_view {
        let entry = &chat.entries[idx];
        let cache = &pane_render.entry_caches[idx];
        let lines = &cache.lines;
        let heading_toggles = match &entry.kind {
            ChatEntryKind::Thought { .. } => !entry.text.trim().is_empty(),
            ChatEntryKind::ToolCall => tool_call_is_expandable(entry),
            _ => false,
        };
        if heading_toggles {
            detail_toggle_lines.push((idx, starts[idx] + cache.lead_rows));
        }
        if entry.kind == ChatEntryKind::ToolCall && lines.last().is_some_and(is_tool_toggle_line) {
            detail_toggle_lines.push((idx, starts[idx + 1] - 1));
        }
    }
    let has_scrollbar = max_scroll > 0;
    // A blank column keeps the transcript off the scrollbar.
    let scrollbar_columns = if has_scrollbar { 1 } else { 0 };
    let inner_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(scrollbar_columns),
            Constraint::Length(scrollbar_columns),
        ])
        .split(transcript_track_area);

    let content_area = inner_chunks[0];
    let scrollbar_area = if has_scrollbar {
        inner_chunks[2]
    } else {
        Rect::default()
    };

    pane_render.scrollbar_area = scrollbar_area;

    let sticky_line = pinned.map(|range| {
        render_sticky_user_line(
            &chat.entries[range.entry_idx].text,
            content_area.width as usize,
        )
    });
    // The header takes the top row of the content area; the transcript gets the
    // rest. `pinned` is only ever set when there is a row to spare.
    let (sticky_area, transcript_content_area) = if pinned.is_some() {
        let sticky = Rect {
            height: 1,
            ..content_area
        };
        let transcript = Rect {
            y: content_area.y + 1,
            height: content_area.height.saturating_sub(1),
            ..content_area
        };
        (Some(sticky), transcript)
    } else {
        (None, content_area)
    };
    // Hit area + scroll target for click-to-jump in the update layer.
    pane_render.sticky_user_msg_area = sticky_area;
    pane_render.sticky_user_msg_scroll_target = pinned.map(|range| range.line_start);

    pane_render.detail_toggle_areas = detail_toggle_lines
        .into_iter()
        .filter_map(|(entry_idx, line_idx)| {
            let visible_row = line_idx.checked_sub(scroll_pos)?;
            (visible_row < transcript_content_area.height as usize).then_some(DetailToggleHitArea {
                entry_idx,
                area: Rect {
                    x: transcript_content_area.x,
                    y: transcript_content_area.y + visible_row as u16,
                    width: transcript_content_area.width,
                    height: 1,
                },
            })
        })
        .collect();

    // A hovered tool toggle row is underlined so it reads as clickable; thought
    // headings stay plain.
    let hovered_toggle_row = pane_render.hovered_position.and_then(|position| {
        pane_render
            .detail_toggle_areas
            .iter()
            .find(|hit| hit.area.contains(position))
            .filter(|hit| {
                !matches!(
                    chat.entries.get(hit.entry_idx).map(|entry| &entry.kind),
                    Some(ChatEntryKind::Thought { .. })
                )
            })
            .map(|hit| hit.area.y)
    });

    // The pinned prompt is clickable, so hovering lifts its background a shade
    // to read as a hoverable row without the noise of an underline.
    if let Some(line) = &sticky_line {
        let hovered = pane_render
            .hovered_position
            .zip(sticky_area)
            .is_some_and(|(position, area)| area.contains(position));
        let line = if hovered {
            // WHY: every span carries the prompt background, so a line-level
            // patch alone would be painted over — each span needs the tint too.
            let hover = Style::default().bg(sticky_hover_bg());
            &Line::from(
                line.spans
                    .iter()
                    .map(|span| span.clone().patch_style(hover))
                    .collect::<Vec<_>>(),
            )
            .style(line.style.patch(hover))
        } else {
            line
        };
        f.buffer_mut()
            .set_line(content_area.x, content_area.y, line, content_area.width);
    }

    render_transcript(
        f,
        transcript_content_area,
        &pane_render.entry_caches,
        &starts,
        scroll_pos,
        TranscriptHover {
            toggle_row: hovered_toggle_row,
            cell: pane_render.hovered_position,
        },
        TranscriptMarks {
            selection: pane_render
                .selection
                .as_ref()
                .map(|selection| selection.range()),
            search: pane_render.search.as_ref(),
            cursor: pane_render.transcript_mode.map(|mode| mode.cursor),
        },
    );
    pane_render.transcript = crate::app::TranscriptGeometry {
        area: transcript_content_area,
        scroll: scroll_pos,
        entry_starts: starts,
        avail,
        width,
    };

    if let Some(status_rect) = status_area {
        let elapsed = chat
            .elapsed_while_thinking()
            .map(ChatModel::format_elapsed_short)
            .unwrap_or_default();
        let left_text = if chat.is_interrupt_armed() {
            let remaining = chat
                .interrupt_arm_at
                .map(|t| {
                    let rem = 2.0 - t.elapsed().as_secs_f64();
                    if rem > 0.0 { rem } else { 0.0 }
                })
                .unwrap_or(0.0);
            format!("■ esc to confirm {remaining:.1}s")
        } else {
            "■ esc to interrupt".to_string()
        };
        let right_text = elapsed;
        let pad = status_rect
            .width
            .saturating_sub(left_text.len() as u16 + right_text.len() as u16 + 1);
        let status_line = Line::from(vec![
            Span::styled(left_text, Style::default().fg(theme().warn)),
            Span::raw(" ".repeat(pad as usize)),
            Span::styled(right_text, Style::default().fg(theme().muted)),
        ]);
        f.render_widget(Paragraph::new(Text::from(vec![status_line])), status_rect);
    }

    if has_scrollbar {
        let track_h = scrollbar_area.height as usize;
        let (thumb_h, thumb_pos) = scrollbar_thumb_geometry(
            transcript_content_area.height as usize,
            max_scroll,
            track_h,
            scroll_pos,
        );

        let mut scroll_lines: Vec<Line> = Vec::with_capacity(track_h);
        for i in 0..track_h {
            let ch = if i >= thumb_pos && i < thumb_pos + thumb_h {
                Span::styled(
                    "█",
                    Style::default()
                        .fg(theme().accent)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("█", Style::default().fg(theme().border))
            };
            scroll_lines.push(Line::from(ch));
        }
        f.render_widget(Paragraph::new(Text::from(scroll_lines)), scrollbar_area);
    }

    render_notification_pane(f, &chat.notifications, transcript_content_area);

    if let Some(confirmation_area) = confirmation_area {
        render_confirmation_pane(f, chat, confirmation_area);
    }

    if let Some(search) = pane_render.search.as_ref().filter(|search| !search.parked) {
        render_search_bar(f, search, input_area, composer_focused);
    } else if let Some(mode) = pane_render.transcript_mode {
        render_transcript_mode_bar(
            f,
            mode,
            pane_render.search.as_ref(),
            input_area,
            composer_focused,
        );
    } else {
        render_input_with_focus(f, chat, thinking_wave_phase, input_area, composer_focused);
        if show_slash {
            render_slash_pane(f, chat, thinking_wave_phase, input_area);
        }
        if show_mention {
            render_mention_pane(f, chat, thinking_wave_phase, input_area);
        }
        if is_focused && composer_focused {
            render_history_search_pane(f, chat, input_area);
        }
    }

    if is_focused {
        render_chat_overlays(f, chat, pane_render, sessions, area);
    }
}

fn render_new_session_page(
    f: &mut Frame,
    area: Rect,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    thinking_wave_phase: f64,
    focused: bool,
) -> Rect {
    use ratatui::widgets::Wrap;

    let input_width = new_session::input_width(area);
    let input_height = new_session_input_height(&chat.input, input_width, area.height);
    let layout = new_session::layout(area, input_height);
    pane_render.input_width = layout.input_area.width.saturating_sub(2).max(1) as usize;
    pane_render.scrollbar_area = Rect::default();
    chat.max_scroll = 0;

    if let (Some(logo_area), Some(logo)) = (layout.logo_area, layout.logo) {
        let logo_lines = new_session::logo_lines(logo)
            .iter()
            .map(|line| new_session::logo_line(logo, line))
            .collect::<Vec<_>>();
        f.render_widget(Paragraph::new(Text::from(logo_lines)).centered(), logo_area);
    }

    if layout.input_area.width > 0 && layout.input_area.height > 0 {
        render_input_with_focus(f, chat, thinking_wave_phase, layout.input_area, focused);
    }

    if let Some(tips_area) = layout.tips_area {
        let mut lines = vec![Line::from(Span::styled(
            "Tips",
            Style::default()
                .fg(theme().muted_light)
                .add_modifier(Modifier::BOLD),
        ))];
        lines.extend(new_session::TIPS.iter().map(|tip| {
            Line::from(vec![
                Span::styled("- ", Style::default().fg(theme().muted)),
                Span::styled((*tip).to_string(), Style::default().fg(theme().muted)),
            ])
        }));
        f.render_widget(
            Paragraph::new(Text::from(lines))
                .centered()
                .wrap(Wrap { trim: false }),
            tips_area,
        );
    }

    pane_render.version_area = new_session::version_area(area, &layout);
    if let Some(version_area) = pane_render.version_area {
        // Muted at rest, brightened under the pointer, since a click opens
        // the About pane.
        let hovered = pane_render
            .hovered_position
            .is_some_and(|pos| version_area.contains(pos));
        let style = if hovered {
            Style::default()
                .fg(theme().text)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme().muted)
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(new_session::VERSION_LABEL, style))),
            version_area,
        );
    }

    render_notification_pane(f, &chat.notifications, area);
    layout.input_area
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};
    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use koteli_core::tool::{ChatMessage, ToolDef};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    use crate::model::chat::{ChatEntry, ToolActionState};

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    pub(super) fn chat() -> ChatModel {
        ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
    }

    fn row_texts(rows: &[Line<'static>]) -> Vec<String> {
        rows.iter()
            .map(|row| row.spans.iter().map(|span| span.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn a_line_that_fits_wraps_to_itself() {
        let red = Style::default().fg(ratatui::style::Color::Red);
        let line = Line::from(vec![Span::styled("ab ", red), Span::raw("日本")]);

        for rows in [wrap_line(&line, 7), wrap_line_raw(&line, 7)] {
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].spans, line.spans,
                "spans and styles are kept as they are"
            );
        }
    }

    #[test]
    fn a_line_with_a_newline_splits_even_when_it_fits() {
        let line = Line::from(vec![Span::raw("ab\ncd"), Span::raw("\r\nef\n")]);

        assert_eq!(
            row_texts(&wrap_line_raw(&line, 40)),
            ["ab", "cd\r", "ef", ""]
        );
        assert_eq!(
            row_texts(&wrap_line(&Line::from("one two three"), 7)),
            ["one ", "two ", "three"]
        );
        assert_eq!(
            row_texts(&wrap_line(&Line::from("日本語"), 4)),
            ["日本", "語"]
        );
    }

    fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    fn session_info(id: Uuid, title: &str) -> crate::app::SessionListItem {
        let now = chrono::Utc::now();
        crate::app::SessionListItem {
            id,
            title: title.to_string(),
            updated_at: now,
            token_usage: 0,
            message_count: 1,
            agent: "Ask".to_string(),
            model: "unit-model".to_string(),
            awaiting: None,
        }
    }

    fn terminal_text(
        terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
        width: u16,
        height: u16,
    ) -> String {
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..height {
            for x in 0..width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn render_key_hasher_tells_close_inputs_apart() {
        let hash = |bytes: &[u8]| {
            let mut hasher = RenderKeyHasher::default();
            hasher.write(bytes);
            hasher.finish()
        };
        assert_eq!(hash(b"same text"), hash(b"same text"));
        assert_ne!(hash(b"ab"), hash(b"ab\0"), "zero padding is not a byte");
        assert_ne!(hash(b""), hash(b"\0"));
        // 78 bytes: two 32-byte lane blocks, one whole word, a 6-byte tail.
        let base = (0..78_u8).collect::<Vec<_>>();
        for index in 0..base.len() {
            let mut changed = base.clone();
            changed[index] ^= 1;
            assert_ne!(hash(&base), hash(&changed), "byte {index} changed");
        }
    }

    #[test]
    fn render_cache_key_tracks_every_rendered_input() {
        use markdown::MarkdownRenderMode::{Final, Streaming};
        let key = |entry: &ChatEntry| render_cache_key(entry, Final, false);
        let finished = |output: &str, expanded: bool| ToolActionState::Finished {
            duration: Some(Duration::from_millis(5)),
            succeeded: true,
            output: output.into(),
            expanded,
        };
        let base = entry(ChatEntryKind::AssistantToken, "abcd");
        let mut tool = entry(ChatEntryKind::ToolCall, "bash");
        tool.action = Some(finished("out-1", false));
        let thought = |duration: Option<u64>, expanded: bool| ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: duration.map(Duration::from_secs),
                expanded,
            },
            text: "abcd".into(),
            action: None,
        };

        assert_eq!(
            key(&base),
            key(&entry(ChatEntryKind::AssistantToken, "abcd"))
        );
        assert_ne!(
            key(&base),
            key(&entry(ChatEntryKind::AssistantToken, "abce")),
            "same length"
        );
        assert_ne!(key(&base), key(&entry(ChatEntryKind::UserMessage, "abcd")));
        assert_ne!(key(&base), render_cache_key(&base, Streaming, false));
        assert_ne!(key(&base), render_cache_key(&base, Final, true));
        assert_ne!(key(&thought(None, false)), key(&thought(Some(1), false)));
        assert_ne!(key(&thought(Some(1), false)), key(&thought(Some(2), false)));
        assert_ne!(key(&thought(Some(1), false)), key(&thought(Some(1), true)));
        let mut changed = entry(ChatEntryKind::ToolCall, "bash");
        changed.action = Some(finished("out-2", false));
        assert_ne!(key(&tool), key(&changed), "tool output");
        changed.action = Some(finished("out-1", true));
        assert_ne!(key(&tool), key(&changed), "expanded");
    }

    #[test]
    fn render_cache_key_tracks_theme_changes() {
        let original = (active_theme_name(), theme());
        let entry = ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "cache key".into(),
            action: None,
        };
        let before = render_cache_key(&entry, markdown::MarkdownRenderMode::Final, false);

        set_theme_preview("cache-test", original.1);
        let after = render_cache_key(&entry, markdown::MarkdownRenderMode::Final, false);
        set_theme_preview(&original.0, original.1);

        assert_ne!(before, after);
    }

    #[test]
    fn each_answer_takes_its_own_turns_agent() {
        let entries = [
            entry(ChatEntryKind::UserMessage, "first"),
            entry(ChatEntryKind::AssistantToken, "planned"),
            entry(ChatEntryKind::ResponseFooter, "Plan|mock|1s"),
            entry(ChatEntryKind::UserMessage, "second"),
            entry(ChatEntryKind::AssistantToken, "asking"),
        ];

        let agents = entry_agents(&entries, AgentType::Ask);

        assert_eq!(
            agents[1],
            AgentType::Plan,
            "a finished answer keeps the agent its footer names"
        );
        assert_eq!(
            agents[4],
            AgentType::Ask,
            "the answer still streaming has no footer and runs as the current agent"
        );
    }

    #[test]
    fn an_answer_without_a_known_footer_agent_falls_back_to_the_current_agent() {
        let entries = [
            entry(ChatEntryKind::AssistantToken, "legacy answer"),
            entry(ChatEntryKind::ResponseFooter, "Custom|mock|1s"),
        ];

        let agents = entry_agents(&entries, AgentType::Refactor);

        assert_eq!(agents, [AgentType::Refactor, AgentType::Refactor]);
    }

    #[test]
    fn a_drawn_answer_rail_takes_its_turns_agent_color() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut chat = chat();
        chat.current_agent = AgentType::Ask;
        chat.entries = vec![
            entry(ChatEntryKind::UserMessage, "first"),
            entry(ChatEntryKind::AssistantToken, "planned answer"),
            entry(ChatEntryKind::ResponseFooter, "Plan|mock|1s"),
            entry(ChatEntryKind::UserMessage, "second"),
            entry(ChatEntryKind::AssistantToken, "asked answer"),
        ];
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 40)).unwrap();

        let buffer = draw_pane(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            Rect::new(0, 0, 60, 40),
        );

        // Only the transcript draws answer rails; the composer's border uses
        // the current agent's colour too, so scanning the whole pane would let
        // it stand in for the streaming answer.
        let transcript = pane_render.transcript.area;
        let rails = |color| {
            (transcript.y..transcript.bottom())
                .filter(|&y| {
                    (transcript.x..transcript.right()).any(|x| {
                        let cell = &buffer[(x, y)];
                        cell.symbol() == "│" && cell.fg == color
                    })
                })
                .count()
        };
        assert!(
            rails(AgentType::Plan.color()) > 0,
            "the finished Plan answer keeps the Plan rail"
        );
        assert!(
            rails(AgentType::Ask.color()) > 0,
            "the streaming answer uses the Ask rail"
        );
    }

    #[test]
    fn switching_agents_rekeys_a_streaming_answer() {
        let mut chat = chat();
        chat.current_agent = AgentType::Plan;
        chat.entries = vec![
            entry(ChatEntryKind::UserMessage, "question"),
            entry(ChatEntryKind::AssistantToken, "answer"),
        ];
        let plan_key = entry_render_inputs(&chat, 0.0)[1].key;

        chat.current_agent = AgentType::Ask;
        let ask_key = entry_render_inputs(&chat, 0.0)[1].key;

        assert_ne!(plan_key, ask_key);
    }

    #[test]
    fn truncation_uses_display_width_and_preserves_emoji_graphemes() {
        assert_eq!(truncate_to_width("日本語abc", 5), "日本…");

        let family = "👨‍👩‍👧‍👦";
        let truncated = truncate_to_width(&format!("{family}abc"), 3);
        assert_eq!(truncated, format!("{family}…"));
        assert_eq!(display_width(&truncated), 3);
    }

    #[test]
    fn scrollbar_thumb_reaches_both_track_ends() {
        let (thumb_height, top) = scrollbar_thumb_geometry(10, 90, 10, 0);
        let (_, middle) = scrollbar_thumb_geometry(10, 90, 10, 45);
        let (_, bottom) = scrollbar_thumb_geometry(10, 90, 10, 90);

        assert_eq!(thumb_height, 1);
        assert_eq!(top, 0);
        assert_eq!(middle, 4);
        assert_eq!(bottom + thumb_height, 10);
    }

    #[test]
    fn busy_chat_scrollbar_stops_above_status_row() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.agent_busy = true;
        chat.entries = (0..30)
            .map(|index| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!("reply {index}"),
                action: None,
            })
            .collect();
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();

        assert_eq!(pane_render.scrollbar_area, Rect::new(58, 0, 1, 7));
        assert_eq!(
            terminal.backend().buffer()[(58, 7)].symbol(),
            " ",
            "the status row must not be part of the scrollbar track"
        );
    }

    #[test]
    fn full_width_lines_leave_a_blank_column_before_the_scrollbar() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries = (0..30)
            .map(|_| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: "x".repeat(200),
                action: None,
            })
            .collect();
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

        let buffer = terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap()
            .buffer
            .clone();

        assert_eq!(pane_render.scrollbar_area.x, 58);
        let rows = pane_render.scrollbar_area.height;
        assert_eq!(buffer[(56, 0)].symbol(), "x", "text runs to the gap");
        assert!(
            (0..rows).all(|y| buffer[(57, y)].symbol() == " "),
            "a blank column must separate the transcript from the scrollbar"
        );
    }

    #[test]
    fn chat_transcript_draws_blank_gutter_instead_of_border() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries = vec![ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "reply".to_string(),
            action: None,
        }];
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();

        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 40, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        // Transcript pane is rows 0..9; the 3-row input box sits below it.
        let text = terminal_text(&terminal, 40, 9);
        assert!(!text.contains("Chat"), "no title row: {text:?}");
        assert!(
            text.lines().next().is_some_and(|row| row.contains("reply")),
            "the transcript starts at the top row: {text:?}"
        );
        assert!(text.contains("reply"), "content still renders: {text:?}");
        for y in 0..9u16 {
            for x in [0, 39] {
                assert_eq!(buffer[(x, y)].symbol(), " ", "side gutter at ({x},{y})");
            }
        }
        for x in 0..40 {
            assert_eq!(buffer[(x, 8)].symbol(), " ", "bottom gutter at ({x},8)");
        }
        // The transcript draws its own `│` message markers in the content area, so
        // only the title row is scanned for a top frame edge.
        for x in 0..40 {
            let symbol = buffer[(x, 0)].symbol();
            assert!(
                !matches!(symbol, "┌" | "┐" | "─"),
                "no top frame glyph at ({x},0): {symbol:?}"
            );
        }
    }

    #[test]
    fn chat_without_overflow_has_no_scrollbar_hit_area() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "short reply".into(),
            action: None,
        });
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();

        assert_eq!(pane_render.scrollbar_area, Rect::default());
    }

    /// Answers whose estimate misses their real height: the paragraph's two
    /// source lines render as one row.
    fn misestimated_answers(count: usize) -> ChatModel {
        let mut chat = chat();
        chat.entries = (0..count)
            .map(|index| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!(
                    "answer {index} begins\nand continues\n\n```rust\nfn f{index}() {{}}\n```\n"
                ),
                action: None,
            })
            .collect();
        chat.notifications.clear();
        chat
    }

    fn draw_pane(
        terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>,
        chat: &mut ChatModel,
        pane_render: &mut ChatPaneRenderState,
        area: Rect,
    ) -> ratatui::buffer::Buffer {
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        // WHY: return the frame as rendered, the base the real `Terminal`
        // diffs against; `TestBackend` keeps stale symbols in cells hidden
        // under wide glyphs, which a diff against it never resends.
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area,
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap()
            .buffer
            .clone()
    }

    /// Transcript rows on screen, without the scrollbar column.
    fn transcript_rows(
        terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
        chat: &ChatModel,
        width: u16,
    ) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        // The transcript starts at the pane's top row.
        (0..chat.viewport_rows as u16)
            .map(|y| {
                (0..width.saturating_sub(3))
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn scrolling_up_into_estimated_answers_moves_the_view_by_the_scrolled_rows() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut chat = misestimated_answers(30);
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
        let area = Rect::new(0, 0, 60, 20);
        draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        assert!(
            pane_render.entry_caches[0].key.is_none(),
            "head starts estimated"
        );

        for _ in 0..100 {
            let before = transcript_rows(&terminal, &chat, 60);
            chat.scroll_up();
            draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
            // At the top the view moves by what was left above it.
            if chat.scroll == 0 {
                break;
            }
            // `chat.scroll` itself may move by more: an estimated answer that
            // rendered above the view changed the rows before it.
            let after = transcript_rows(&terminal, &chat, 60);
            assert_eq!(
                after[2..],
                before[..before.len() - 2],
                "rows already on screen must shift by the two scrolled rows alone"
            );
        }
        assert_eq!(chat.scroll, 0);
        assert!(transcript_rows(&terminal, &chat, 60)[0].contains("answer 0"));
    }

    #[test]
    fn an_answer_rendered_past_the_budget_finishes_highlighting_on_the_next_frame() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut chat = misestimated_answers(1);
        chat.entries[0].text = "```rust\nfn pending_highlight_probe() {}\n```\n".into();
        let mut pane_render = ChatPaneRenderState::default();
        let input = entry_render_inputs(&chat, 0.0)[0];
        let mut cache = ChatEntryRenderCache::default();
        let expired = Instant::now() - Duration::from_secs(1);
        render_entry(&chat.entries[0], &mut cache, input, 57, 60, expired);
        assert!(cache.highlight_pending);
        pane_render.entry_caches.push(cache);

        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        draw_pane(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            Rect::new(0, 0, 60, 12),
        );

        let cache = &pane_render.entry_caches[0];
        assert!(!cache.highlight_pending);
        assert!(!pane_render.highlight_pending);
        let colors = cache
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| span.style.bg == Some(theme().code_bg))
            .filter_map(|span| span.style.fg)
            .collect::<std::collections::HashSet<_>>();
        assert!(colors.len() > 1, "the code is highlighted now");
    }

    #[test]
    fn a_resize_keeps_the_entry_at_the_top_of_the_view() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut chat = misestimated_answers(30);
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        draw_pane(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            Rect::new(0, 0, 80, 20),
        );
        chat.auto_scroll = false;
        chat.scroll = chat.max_scroll / 2;
        draw_pane(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            Rect::new(0, 0, 80, 20),
        );
        let top = transcript_rows(&terminal, &chat, 80)
            .into_iter()
            .find_map(|row| {
                row.split_whitespace()
                    .skip_while(|word| *word != "answer")
                    .nth(1)
                    .map(str::to_string)
            })
            .expect("an answer heading in view");

        // Narrower: every entry above re-estimates at the new width.
        draw_pane(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            Rect::new(0, 0, 50, 20),
        );
        let rows = transcript_rows(&terminal, &chat, 50);
        assert!(
            rows.iter()
                .any(|row| row.contains(&format!("answer {top} "))),
            "answer {top} left the view: {rows:#?}"
        );
    }

    #[test]
    fn scrolling_past_emoji_keeps_every_row_on_both_kinds_of_terminal() {
        use crate::runtime::terminal_model::{Replay, TerminalWidths};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let answer = |index: usize| {
            format!(
                "Palette {index} ▶️ entries:\n\n```toml\n[palette.entries]\nhelp = {{ name = \"Help\", icon = \"🔎\" }}\nclear = {{ name = \"Clear\", icon = \"⌫\" }}\necho  = {{ name = \"Echo\", icon = \"▶️\", category = \"Text\" }}\npwd   = {{ name = \"Dir\", icon = \"📁\" }}\nstep  = \"1️⃣ then #️⃣\"\n```\n\n- ▶️ run\n- ⚠️ warn\n\n| icon | key |\n|---|---|\n| ▶️ | echo |\n"
            )
        };
        let mut chat = chat();
        chat.notifications.clear();
        for index in 0..4 {
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: format!("show palette {index}"),
                action: None,
            });
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: answer(index),
                action: None,
            });
        }
        let (width, height) = (64, 18);
        let area = Rect::new(0, 0, width, height);
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
            .map(|widths| (widths, Replay::new(area, widths)));
        let mut check = |frame: &ratatui::buffer::Buffer, step: &str| {
            for (widths, replay) in &mut replays {
                let shown = replay.draw(frame);
                assert_eq!(
                    shown.rows(),
                    shown.expected_rows(frame),
                    "{widths:?} {step}"
                );
            }
        };

        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, "at the end");
        chat.auto_scroll = false;
        while chat.scroll > 0 {
            chat.scroll -= 1;
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
            check(&frame, &format!("scrolled up to {}", chat.scroll));
        }
        while !chat.auto_scroll {
            chat.scroll += 3;
            let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
            check(&frame, &format!("scrolled down to {}", chat.scroll));
        }
    }

    /// Frame times of the chat pane on a 450-entry, ~880 KB transcript at
    /// 140x45, the size of the 2026-10-19 probe session. Compare a change
    /// against its base commit:
    /// `cargo test --release -p koteli --bin koteli render_probe -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing probe; run by hand in release"]
    fn render_probe() {
        use std::time::{Duration, Instant};

        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        fn answer(index: usize) -> String {
            (0..7)
                .map(|section| {
                    format!(
                        "## Part {index}.{section}\n\nThe **adapter** keeps `Vec<String>` buffers and links to [docs](https://example.com). {}\n\n- first point ▶️\n- second point with 日本語\n\n```rust\nfn handle_{index}(input: &[u8]) -> Result<usize, Error> {{\n    let parsed = parse(input)?;\n    Ok(parsed.len())\n}}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n\n",
                        "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(4)
                    )
                })
                .collect()
        }
        fn percentile(samples: &mut [Duration], p: usize) -> Duration {
            samples.sort();
            samples[(samples.len() - 1) * p / 100]
        }

        crate::markdown::prewarm_highlighting();
        std::thread::sleep(Duration::from_millis(200));
        let mut chat = chat();
        chat.notifications.clear();
        for index in 0..225 {
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: format!("question {index}"),
                action: None,
            });
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: answer(index),
                action: None,
            });
        }
        let bytes: usize = chat.entries.iter().map(|entry| entry.text.len()).sum();
        let area = Rect::new(0, 0, 140, 45);
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(140, 45)).unwrap();
        let mut timed = |chat: &mut ChatModel, pane: &mut ChatPaneRenderState, area: Rect| {
            let started = Instant::now();
            draw_pane(&mut terminal, chat, pane, area);
            started.elapsed()
        };

        let first = timed(&mut chat, &mut pane_render, area);
        let settle: Vec<Duration> = (0..10)
            .map(|_| timed(&mut chat, &mut pane_render, area))
            .collect();
        let mut warm: Vec<Duration> = (0..50)
            .map(|_| timed(&mut chat, &mut pane_render, area))
            .collect();

        // The whole transcript selected: every drawn row repaints its text.
        let end = |block: usize, offset: usize| crate::app::SelectionEnd {
            start: crate::render::Anchor { block, offset },
            end: crate::render::Anchor { block, offset },
        };
        let last = chat.entries.len() - 1;
        pane_render.selection = Some(crate::app::TranscriptSelection {
            anchor: end(0, 0),
            head: end(last, usize::MAX),
            dragging: false,
            extended: true,
            keys: [
                pane_render.entry_caches[0].key,
                pane_render.entry_caches[last].key,
            ],
        });
        let mut selected: Vec<Duration> = (0..50)
            .map(|_| timed(&mut chat, &mut pane_render, area))
            .collect();
        assert!(pane_render.selection.take().is_some(), "selection kept");

        chat.auto_scroll = false;
        let mut scroll = Vec::new();
        while chat.scroll >= 3 && scroll.len() < 300 {
            chat.scroll -= 3;
            scroll.push(timed(&mut chat, &mut pane_render, area));
        }

        let narrower = Rect::new(0, 0, 139, 45);
        let resize = timed(&mut chat, &mut pane_render, narrower);

        chat.auto_scroll = true;
        chat.agent_busy = true;
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: String::new(),
            action: None,
        });
        let streamed = answer(999);
        let mut stream = Vec::new();
        let mut end = 0;
        while end < streamed.len() {
            end = (end + 60).min(streamed.len());
            while !streamed.is_char_boundary(end) {
                end += 1;
            }
            if let Some(last) = chat.entries.last_mut() {
                last.text = streamed[..end].to_string();
            }
            stream.push(timed(&mut chat, &mut pane_render, narrower));
        }

        eprintln!(
            "render_probe entries={} bytes={bytes}\n  first draw {:?}, settle max {:?}\n  warm p50 {:?} p99 {:?}\n  selected p50 {:?} p99 {:?}\n  scroll n={} p50 {:?} max {:?}\n  resize {:?}\n  stream n={} p50 {:?} max {:?}",
            chat.entries.len(),
            first,
            settle.iter().max().copied().unwrap_or_default(),
            percentile(&mut warm, 50),
            percentile(&mut warm, 99),
            percentile(&mut selected, 50),
            percentile(&mut selected, 99),
            scroll.len(),
            percentile(&mut scroll, 50),
            scroll.iter().max().copied().unwrap_or_default(),
            resize,
            stream.len(),
            percentile(&mut stream, 50),
            stream.iter().max().copied().unwrap_or_default(),
        );
    }

    #[test]
    fn a_long_transcript_renders_only_entries_near_the_viewport() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-lazy-transcript-{}", Uuid::now_v7()));
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.entries = (0..40)
            .map(|index| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!("reply {index}"),
                action: None,
            })
            .collect();
        // The "type a message" notice would overlay the transcript head.
        chat.notifications.clear();
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        draw(&mut terminal, &mut chat, &mut pane_render);

        // The tail is rendered; the head is only estimated, yet the scrollbar
        // spans every entry (one row each).
        let screen = terminal_text(&terminal, 60, 12);
        assert!(screen.contains("reply 39"), "{screen:?}");
        assert!(!screen.contains("older"), "{screen:?}");
        assert!(pane_render.entry_caches[0].key.is_none());
        assert!(pane_render.entry_caches[39].key.is_some());
        assert_eq!(chat.max_scroll, 40 - chat.viewport_rows);

        // Scrolling to the top renders the head.
        chat.auto_scroll = false;
        chat.scroll = 0;
        draw(&mut terminal, &mut chat, &mut pane_render);

        let screen = terminal_text(&terminal, 60, 12);
        assert!(screen.contains("reply 0"), "{screen:?}");
        assert!(pane_render.entry_caches[0].key.is_some());
        assert_eq!(chat.scroll, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn restored_transcript_with_footers_shows_head_intact_at_the_top() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        // Mirrors a reopened session of repeated interrupted turns plus one
        // completed turn: prompts h/e/l/l/o with an interrupted marker after
        // each of the first four and a success marker at the end.
        let timestamp = chrono::Utc::now();
        let stored = ["h", "e", "l", "l", "o", "done"]
            .into_iter()
            .map(|content| crate::session::StoredMessage {
                timestamp,
                message: if content == "done" {
                    ChatMessage::assistant(content)
                } else {
                    ChatMessage::user(content)
                },
                agent: "Plan".into(),
                model: "qwen".into(),
                token_usage: 0,
            })
            .collect::<Vec<_>>();
        let footers = [
            (1, Some("interrupted".to_string())),
            (2, Some("interrupted".to_string())),
            (3, Some("interrupted".to_string())),
            (4, Some("interrupted".to_string())),
            (6, None),
        ]
        .into_iter()
        .map(
            |(after_message_count, status)| crate::session::StoredTurnFooter {
                after_message_count,
                agent: "Plan".into(),
                model: "qwen".into(),
                elapsed: "0s".into(),
                status,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
        )
        .collect::<Vec<_>>();
        let mut chat = chat();
        chat.restore_session(stored, 0, None, None, footers, 0);
        // The "type a message" notice would overlay the transcript head.
        chat.notifications.clear();

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        // The restore follows the end.
        draw(&mut terminal, &mut chat, &mut pane_render);
        let first_screen = terminal_text(&terminal, 60, 12);
        assert!(first_screen.contains("done"));

        // Scrolling to the top shows the head prompts with every marker.
        chat.auto_scroll = false;
        chat.scroll = 0;
        draw(&mut terminal, &mut chat, &mut pane_render);
        let top_screen = terminal_text(&terminal, 60, 12);
        assert!(
            top_screen.contains("> h"),
            "head prompt renders: {top_screen:?}"
        );
        assert!(
            top_screen.contains("interrupted"),
            "head marker renders: {top_screen:?}"
        );
    }

    #[test]
    fn adjacent_tool_calls_sit_flush_set_apart_by_blank_rows() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        let finished = |millis, succeeded: bool, output: &str| ToolActionState::Finished {
            duration: Some(Duration::from_millis(millis)),
            succeeded,
            output: output.into(),
            expanded: false,
        };
        let call = |text: &str, action| ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: text.into(),
            action: Some(action),
        };
        chat.entries = vec![
            ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: "fix the parser".into(),
                action: None,
            },
            ChatEntry {
                kind: ChatEntryKind::Thought {
                    duration: Some(Duration::from_secs(4)),
                    expanded: false,
                },
                text: "Read the parser first.".into(),
                action: None,
            },
            call(
                "[read_file] {\"path\":\"src/parser.rs\"}",
                finished(12, true, "fn parse() {}\n"),
            ),
            call(
                "[read_file] {\"path\":\"src/lexer.rs\"}",
                finished(9, true, "fn lex() {}\n"),
            ),
            call(
                "[run_command] {\"command\":\"cargo test parser\"}",
                finished(2_300, false, ""),
            ),
            ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: "The parser test fails.".into(),
                action: None,
            },
            call(
                "[run_command] {\"command\":\"cargo fmt\"}",
                finished(400, true, ""),
            ),
        ];
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(70, 20)).unwrap();
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 70, 20),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();
        let rows: Vec<String> = terminal_text(&terminal, 70, 20)
            .lines()
            .map(|row| row.trim_end().to_string())
            .collect();
        let row_of = |needle: &str| {
            rows.iter()
                .position(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("{needle:?} not in {rows:#?}"))
        };

        let thought = row_of("Thought");
        let first = row_of("Read src/parser.rs");
        let answer = row_of("The parser test fails.");
        let lone = row_of("Ran cargo fmt");
        // One blank row between unlike entries, none inside the run.
        assert_eq!(rows[thought - 1], "", "{rows:#?}");
        assert_eq!(first, thought + 2, "{rows:#?}");
        assert_eq!(rows[first - 1], "", "{rows:#?}");
        assert_eq!(answer, first + 4, "{rows:#?}");
        assert_eq!(lone, answer + 2, "{rows:#?}");
        // Calls in a run sit flush and one column in from a lone call.
        // Only spaces precede the icon, so its byte offset is its column.
        let column = |row: &str, icon: &str| row.find(icon);
        let lone_column = column(&rows[lone], "✓ Ran cargo fmt").expect("lone call");
        for (row, icon) in [
            (first, "✓ Read"),
            (first + 1, "✓ Read"),
            (first + 2, "✗ Ran"),
        ] {
            assert_eq!(
                column(&rows[row], icon),
                Some(lone_column + TOOL_RUN_INDENT),
                "{rows:#?}"
            );
        }
        assert_eq!(column(&rows[thought], "▶"), Some(lone_column), "{rows:#?}");
        // Instant calls drop their `0s`; a slower one keeps its time.
        assert!(!rows[first].contains("0s"), "{rows:#?}");
        assert!(!rows[lone].contains("0s"), "{rows:#?}");
        assert!(rows[first + 2].contains("· 2s"), "{rows:#?}");
        // The heading below a blank lead row is still the toggle target.
        let toggle_rows: Vec<u16> = pane_render
            .detail_toggle_areas
            .iter()
            .map(|area| area.area.y)
            .collect();
        assert!(toggle_rows.contains(&(first as u16)), "{toggle_rows:?}");
        assert!(toggle_rows.contains(&(thought as u16)), "{toggle_rows:?}");
    }

    #[test]
    fn running_tool_headings_keep_line_metadata_aligned() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut chat = chat();
        chat.notifications.clear();
        let narrow = "[run_command] {\"command\":\"a very long command line that wraps the heading across rows\"}";
        chat.entries = vec![
            ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: narrow.into(),
                action: Some(ToolActionState::Running {
                    id: "run".into(),
                    started_at: Instant::now() - Duration::from_secs(3),
                    animation: ThinkingAnimation::new(ThinkingPattern::Spinner),
                    output: String::new(),
                    total_lines: 0,
                    expanded: false,
                    interactive: false,
                    waited: std::time::Duration::ZERO,
                    waiting_since: None,
                }),
            },
            ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: "after".into(),
                action: None,
            },
        ];
        let mut pane_render = ChatPaneRenderState::default();
        for width in [100, 40, 100, 30] {
            let area = Rect::new(0, 0, width, 20);
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            for _ in 0..3 {
                draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
                for cache in &pane_render.entry_caches {
                    assert_eq!(cache.meta.len(), cache.lines.len(), "width {width}");
                }
            }
        }
    }

    #[test]
    fn transcript_refreshes_animated_generic_and_write_file_actions() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-action-row-{}", Uuid::now_v7()));
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        let running = |id: &str, seconds| ToolActionState::Running {
            id: id.into(),
            started_at: Instant::now() - Duration::from_secs(seconds),
            animation: ThinkingAnimation::new(ThinkingPattern::Spinner),
            output: String::new(),
            total_lines: 0,
            expanded: false,
            interactive: false,
            waited: std::time::Duration::ZERO,
            waiting_since: None,
        };
        let write_args = serde_json::json!({
            "path": "src/action.rs",
            "old_content": "fn main() {}\n",
            "content": "fn main() {}\n"
        });
        chat.entries = vec![
            ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: "[run_command] {\"command\":\"ls\"}".into(),
                action: Some(running("generic", 3)),
            },
            ChatEntry {
                kind: ChatEntryKind::ToolCall,
                text: format!("[write_file] {write_args}"),
                action: Some(running("write", 4)),
            },
        ];
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 100, 24),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();
        let first = terminal_text(&terminal, 100, 24);
        assert!(first.contains("⠋ Running ls · 3s"));
        // The duration stays with the title; the `+1` status sits at the right.
        assert!(first.contains("⠋ Writing src/action.rs · 4s"));
        // (A notice covers the frame's right side, so read the heading.)
        let write_heading: String = pane_render.entry_caches[1].lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            write_heading.trim_end().ends_with("+1"),
            "{write_heading:?}"
        );
        assert!(
            pane_render
                .entry_caches
                .iter()
                .all(|cache| cache.key.is_some())
        );
        let first_heading = pane_render.entry_caches[0].lines[0].clone();
        let write_cache = &pane_render.entry_caches[1];
        let heading_lines = write_cache
            .tool_heading
            .as_ref()
            .expect("running write action should cache its heading")
            .line_count;
        let write_body = write_cache.lines[heading_lines..].to_vec();

        chat.advance_thinking(Duration::from_millis(100));
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 100, 24),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();
        let animated = terminal_text(&terminal, 100, 24);
        assert!(animated.contains("⠙ Running ls · 3s"));
        assert_ne!(pane_render.entry_caches[0].lines[0], first_heading);
        let write_cache = &pane_render.entry_caches[1];
        let heading_lines = write_cache
            .tool_heading
            .as_ref()
            .expect("running write action should retain its heading cache")
            .line_count;
        assert_eq!(&write_cache.lines[heading_lines..], write_body);

        chat.entries[0].action = Some(ToolActionState::Finished {
            duration: Some(Duration::from_secs(3)),
            succeeded: true,
            output: String::new(),
            expanded: false,
        });
        chat.entries[1].action = Some(ToolActionState::Finished {
            duration: Some(Duration::from_secs(4)),
            succeeded: false,
            output: String::new(),
            expanded: false,
        });
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 100, 24),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        composer_focused: true,
                        is_focused: true,
                    },
                );
            })
            .unwrap();
        let finished = terminal_text(&terminal, 100, 24);
        assert!(finished.contains("✓ Ran ls · 3s"));
        assert!(finished.contains("✗ Wrote src/action.rs · 4s"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tool_detail_hit_area_tracks_scroll_and_preserves_its_viewport_row() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-tool-toggle-{}", Uuid::now_v7()));
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[bash] {"command":"ls"}"#.into(),
            action: Some(ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output: (1..=12)
                    .map(|line| format!("src/file_{line}.rs"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                expanded: false,
            }),
        });
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        draw(&mut terminal, &mut chat, &mut pane_render);
        let hit_y = pane_render.detail_toggle_areas[0].area.y;
        let old_scroll = chat.scroll;
        chat.auto_scroll = false;
        assert!(chat.toggle_details(0));
        pane_render.pending_detail_viewport_adjustment = Some(0);
        draw(&mut terminal, &mut chat, &mut pane_render);

        assert_eq!(pane_render.detail_toggle_areas[0].area.y, hit_y);
        assert_eq!(chat.scroll, old_scroll);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hovering_a_toggle_row_highlights_it() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::layout::Position;
        use ratatui::style::Modifier;

        let root = std::env::temp_dir().join(format!("koteli-toggle-hover-{}", Uuid::now_v7()));
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        // The welcome notice would cover the transcript's top row.
        chat.notifications.clear();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[search_files] {"pattern":"**/*.rs"}"#.into(),
            action: Some(ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output: "src/lib.rs\nsrc/main.rs".into(),
                expanded: false,
            }),
        });
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        draw(&mut terminal, &mut chat, &mut pane_render);
        let hit = pane_render.detail_toggle_areas[0].area;
        // The dim status at the row's right end brightens toward the text
        // color; no cell's background changes.
        let last_char = |terminal: &Terminal<TestBackend>| {
            let buffer = terminal.backend().buffer();
            (hit.x..hit.x + hit.width)
                .rev()
                .map(|x| buffer[(x, hit.y)].clone())
                .find(|cell| !cell.symbol().trim().is_empty())
                .unwrap()
        };
        let resting = last_char(&terminal);
        assert_eq!(resting.fg, theme().muted, "the status rests dim");
        let highlighted = |terminal: &Terminal<TestBackend>, _y: u16| {
            let cell = last_char(terminal);
            assert_eq!(cell.bg, resting.bg, "the background stays");
            cell.fg == mix_colors(theme().muted, theme().text, 50)
        };
        assert!(
            !highlighted(&terminal, hit.y),
            "resting row is not highlighted"
        );

        pane_render.hovered_position = Some(Position::new(hit.x + 2, hit.y));
        draw(&mut terminal, &mut chat, &mut pane_render);
        assert!(
            highlighted(&terminal, hit.y),
            "a hovered row's dim text brightens"
        );
        assert!(
            !terminal.backend().buffer()[(hit.x, hit.y)]
                .modifier
                .contains(Modifier::UNDERLINED),
            "and not underlined"
        );

        pane_render.hovered_position = Some(Position::new(hit.x + 2, hit.y + 1));
        draw(&mut terminal, &mut chat, &mut pane_render);
        assert!(
            !highlighted(&terminal, hit.y),
            "hovering another row clears the highlight"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn thought_renders_collapsed_and_expands_in_place() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-thought-toggle-{}", Uuid::now_v7()));
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: Some(Duration::from_secs(3)),
                expanded: false,
            },
            text: "**Inspecting repository**\n\n- first\n- second".into(),
            action: None,
        });
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        draw(&mut terminal, &mut chat, &mut pane_render);
        let collapsed = terminal_text(&terminal, 60, 12);
        assert!(collapsed.contains("▶ Thought · 3s"), "{collapsed}");
        assert_eq!(pane_render.entry_caches[0].lines.len(), 1);
        let hit_y = pane_render.detail_toggle_areas[0].area.y;
        let old_scroll = chat.scroll;
        chat.auto_scroll = false;

        assert!(chat.toggle_details(0));
        pane_render.pending_detail_viewport_adjustment = Some(0);
        draw(&mut terminal, &mut chat, &mut pane_render);

        let expanded = terminal_text(&terminal, 60, 12);
        assert!(expanded.contains("▼ Thought · 3s"));
        assert!(expanded.contains("Inspecting repository"));
        assert!(expanded.contains("second"));
        assert_eq!(pane_render.detail_toggle_areas[0].area.y, hit_y);
        assert_eq!(chat.scroll, old_scroll);

        let hit = pane_render.detail_toggle_areas[0].area;
        let resting = terminal.backend().buffer()[(hit.x, hit.y)].clone();
        pane_render.hovered_position = Some(ratatui::layout::Position::new(hit.x + 2, hit.y));
        draw(&mut terminal, &mut chat, &mut pane_render);
        assert_eq!(
            terminal.backend().buffer()[(hit.x, hit.y)],
            resting,
            "a hovered thought heading is not highlighted"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn streaming_thought_reads_thinking_on_a_moving_wave_until_it_completes() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        chat.agent_busy = true;
        chat.thought_started_at = Some(Instant::now() - Duration::from_secs(4));
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: None,
                expanded: true,
            },
            text: "Inspecting repository".into(),
            action: None,
        });
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState,
                    phase: f64| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: phase,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        draw(&mut terminal, &mut chat, &mut pane_render, 0.0);
        let text = terminal_text(&terminal, 60, 12);
        assert!(text.contains("▼ Thinking · 4s"), "{text}");
        assert!(!text.contains("Thought"), "{text}");
        let hit = pane_render.detail_toggle_areas[0].area;
        let label_color = |terminal: &Terminal<TestBackend>| {
            terminal.backend().buffer()[(hit.x + 2, hit.y)].style().fg
        };
        let resting = label_color(&terminal);

        draw(
            &mut terminal,
            &mut chat,
            &mut pane_render,
            std::f64::consts::FRAC_PI_2,
        );
        assert_ne!(
            label_color(&terminal),
            resting,
            "the wave moves between frames"
        );

        chat.entries[0].kind = ChatEntryKind::Thought {
            duration: Some(Duration::from_secs(2)),
            expanded: false,
        };
        draw(&mut terminal, &mut chat, &mut pane_render, 0.0);
        let text = terminal_text(&terminal, 60, 12);
        assert!(text.contains("▶ Thought · 2s"), "{text}");
    }

    #[test]
    fn new_session_page_only_shows_for_idle_blank_chat() {
        assert!(should_show_new_session_page_for_state(true, false, false));
        assert!(!should_show_new_session_page_for_state(false, false, false));
        assert!(!should_show_new_session_page_for_state(true, true, false));
        assert!(!should_show_new_session_page_for_state(true, false, true));
    }

    #[test]
    fn tab_bar_tabs_omits_unsaved_tabs() {
        let saved_id = Uuid::now_v7();
        let mut workspace = ChatWorkspace::new(chat());
        let saved_tab_id = workspace.add_tab(Some(saved_id), chat());
        let blank_tab_id = workspace.add_and_focus_tab(None, chat());

        let visible = tab_bar_tab_ids(&workspace);

        assert_eq!(visible, vec![saved_tab_id]);
        assert_eq!(workspace.focused_tab_id(), blank_tab_id);
        assert!(should_show_new_session_page(
            &workspace.focused_tab().unwrap().chat
        ));
    }

    #[test]
    fn tab_bar_renders_animated_and_confirmation_statuses() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-tab-status-{}", Uuid::now_v7()));
        let sessions: Vec<_> = (0..3).map(|_| Uuid::now_v7()).collect();
        let catalog = SessionCatalogView {
            sessions: ["Busy", "Confirm", "Ask"]
                .into_iter()
                .zip(sessions.iter().copied())
                .map(|(title, id)| session_info(id, title))
                .collect(),
            current_id: None,
        };
        let pending_confirmation = |ask_mode| {
            let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
            crate::model::chat::PendingConfirmation {
                id: "c1".to_string(),
                details: "rm -rf target".to_string(),
                name: "run_command".to_string(),
                response_tx,
                selection: 0,
                ask_text: String::new(),
                ask_mode,
            }
        };

        let mut busy = chat();
        busy.agent_busy = true;
        busy.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        busy.input = "draft".to_string();
        let mut confirm = chat();
        confirm.agent_busy = true;
        confirm.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        confirm.pending_confirmation = Some(pending_confirmation(false));
        let mut ask = chat();
        ask.pending_confirmation = Some(pending_confirmation(true));

        let mut workspace = ChatWorkspace::new(chat());
        let mut workspace_render = ChatWorkspaceRenderState::default();
        let busy_tab = workspace.add_tab(Some(sessions[0]), busy);
        let confirm_tab = workspace.add_tab(Some(sessions[1]), confirm);
        let ask_tab = workspace.add_tab(Some(sessions[2]), ask);
        assert!(workspace.focus_tab(busy_tab));
        assert!(workspace.split_focused_with_tab(confirm_tab, Rect::new(0, 0, 120, 30)));
        assert!(workspace.split_focused_with_tab(ask_tab, Rect::new(0, 0, 120, 30)));
        workspace_render.hovered_tab = Some(busy_tab);

        let backend = TestBackend::new(80, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 80, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();

        assert_eq!(
            workspace_render.tab_hit_areas,
            vec![
                HitArea {
                    id: busy_tab,
                    area: Rect::new(0, 0, 13, 1),
                },
                HitArea {
                    id: confirm_tab,
                    area: Rect::new(13, 0, 13, 1),
                },
                HitArea {
                    id: ask_tab,
                    area: Rect::new(26, 0, 9, 1),
                },
            ]
        );
        let buffer = terminal.backend().buffer();
        let rendered = (0..35).fold(String::new(), |mut text, x| {
            text.push_str(buffer[(x, 0)].symbol());
            text
        });
        assert_eq!(rendered, " 1 ⠸⠉ Busy D  2 ? Confirm  3 ? Ask ");
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(12, 0)),
            None
        );
        assert!(!rendered.contains("Busy B"));
        assert!(!rendered.contains("Confirm ?"));
        assert!(!rendered.contains("Ask ?"));
        for x in [16, 29] {
            assert_eq!(buffer[(x, 0)].symbol(), "?");
            assert_eq!(buffer[(x, 0)].fg, theme().warn);
            assert!(buffer[(x, 0)].modifier.contains(Modifier::BOLD));
            assert!(buffer[(x, 0)].modifier.contains(Modifier::SLOW_BLINK));
        }

        workspace
            .tab_mut(busy_tab)
            .unwrap()
            .chat
            .advance_thinking(Duration::from_millis(100));
        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 80, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(3, 0)].symbol(), "⠘");
        assert_eq!(buffer[(4, 0)].symbol(), "⠙");
        assert_eq!(buffer[(16, 0)].symbol(), "?");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_bar_combines_split_tabs_and_separates_saved_tabs() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-tab-bar-{}", Uuid::now_v7()));
        let first_session = Uuid::now_v7();
        let hidden_session = Uuid::now_v7();
        let third_session = Uuid::now_v7();
        let catalog = SessionCatalogView {
            sessions: vec![
                session_info(first_session, "One"),
                session_info(hidden_session, "Two"),
                session_info(third_session, "Three"),
            ],
            current_id: None,
        };

        let mut workspace = ChatWorkspace::new(chat());
        let mut workspace_render = ChatWorkspaceRenderState::default();
        let first_tab = workspace.add_tab(Some(first_session), chat());
        let hidden_tab = workspace.add_tab(Some(hidden_session), chat());
        let third_tab = workspace.add_tab(Some(third_session), chat());
        workspace.focus_tab(first_tab);
        assert!(workspace.split_focused_with_tab(third_tab, Rect::new(0, 0, 120, 30)));
        assert!(workspace.focus_tab(hidden_tab));
        workspace_render.hovered_tab = Some(first_tab);
        assert_eq!(workspace.visible_pane_count(), 1);
        assert_eq!(
            workspace.split_tab_groups(),
            vec![vec![first_tab, third_tab]]
        );

        assert_eq!(
            tab_bar_tab_ids(&workspace),
            vec![first_tab, third_tab, hidden_tab]
        );

        let backend = TestBackend::new(80, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 80, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();

        assert_eq!(workspace_render.tab_hit_areas.len(), 3);
        assert_eq!(workspace_render.tab_hit_areas[0].id, first_tab);
        assert_eq!(
            workspace_render.tab_hit_areas[0].area,
            Rect::new(0, 0, 7, 1)
        );
        assert_eq!(workspace_render.tab_hit_areas[1].id, third_tab);
        assert_eq!(
            workspace_render.tab_hit_areas[1].area,
            Rect::new(7, 0, 9, 1)
        );
        assert_eq!(workspace_render.tab_hit_areas[2].id, hidden_tab);
        assert_eq!(
            workspace_render.tab_hit_areas[2].area,
            Rect::new(17, 0, 7, 1)
        );
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(7, 0)].bg, theme().surface);
        assert_eq!(buffer[(16, 0)].symbol(), " ");
        assert_eq!(buffer[(16, 0)].bg, theme().background);
        assert_eq!(buffer[(6, 0)].symbol(), "×");
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
            Some(first_tab)
        );
        // The hovered tab lifts its whole background, close button included;
        // its neighbours keep the resting surface.
        assert_eq!(buffer[(6, 0)].bg, hover_bg(theme().surface));
        assert_eq!(buffer[(0, 0)].bg, hover_bg(theme().surface));
        assert_eq!(buffer[(17, 0)].bg, theme().surface);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_bar_keeps_group_order_and_gaps_only_between_clusters() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let root = std::env::temp_dir().join(format!("koteli-tab-groups-{}", Uuid::now_v7()));
        let sessions: Vec<_> = (0..5).map(|_| Uuid::now_v7()).collect();
        let catalog = SessionCatalogView {
            sessions: ["One", "Two", "Three", "Four", "Five"]
                .into_iter()
                .zip(sessions.iter().copied())
                .map(|(title, id)| session_info(id, title))
                .collect(),
            current_id: None,
        };

        let mut workspace = ChatWorkspace::new(chat());
        let mut workspace_render = ChatWorkspaceRenderState::default();
        let first = workspace.add_tab(Some(sessions[0]), chat());
        let second = workspace.add_tab(Some(sessions[1]), chat());
        let third = workspace.add_tab(Some(sessions[2]), chat());
        let fourth = workspace.add_tab(Some(sessions[3]), chat());
        let standalone = workspace.add_tab(Some(sessions[4]), chat());
        assert!(workspace.focus_tab(first));
        assert!(workspace.split_focused_with_tab(third, Rect::new(0, 0, 120, 30)));
        assert!(workspace.focus_tab(second));
        assert!(workspace.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30)));
        assert!(workspace.focus_tab(first));
        assert!(workspace.focus_tab(standalone));

        assert_eq!(
            workspace.split_tab_groups(),
            vec![vec![first, third], vec![second, fourth]]
        );
        assert_eq!(
            tab_bar_tab_ids(&workspace),
            vec![first, third, second, fourth, standalone]
        );

        let backend = TestBackend::new(80, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 80, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();

        assert_eq!(
            workspace_render.tab_hit_areas,
            vec![
                HitArea {
                    id: first,
                    area: Rect::new(0, 0, 7, 1),
                },
                HitArea {
                    id: third,
                    area: Rect::new(7, 0, 9, 1),
                },
                HitArea {
                    id: second,
                    area: Rect::new(17, 0, 7, 1),
                },
                HitArea {
                    id: fourth,
                    area: Rect::new(24, 0, 8, 1),
                },
                HitArea {
                    id: standalone,
                    area: Rect::new(33, 0, 8, 1),
                },
            ]
        );
        assert_eq!(
            workspace_render.tab_at(ratatui::layout::Position::new(7, 0)),
            Some(third)
        );
        assert_eq!(
            workspace_render.tab_at(ratatui::layout::Position::new(24, 0)),
            Some(fourth)
        );
        assert_eq!(
            workspace_render.tab_at(ratatui::layout::Position::new(16, 0)),
            None
        );
        assert_eq!(
            workspace_render.tab_at(ratatui::layout::Position::new(32, 0)),
            None
        );

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(7, 0)].bg, theme().surface);
        assert_eq!(buffer[(16, 0)].bg, theme().background);
        assert_eq!(buffer[(24, 0)].bg, theme().surface);
        assert_eq!(buffer[(32, 0)].bg, theme().background);
        assert_eq!(buffer[(33, 0)].bg, theme().surface);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tab_bar_cjk_and_emoji_titles_align_hitboxes_and_close_buttons() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let first_session = Uuid::now_v7();
        let second_session = Uuid::now_v7();
        let catalog = SessionCatalogView {
            sessions: vec![
                session_info(first_session, "日本"),
                session_info(second_session, "🙂 Go"),
            ],
            current_id: None,
        };
        let mut workspace = ChatWorkspace::new(chat());
        let first_tab = workspace.add_tab(Some(first_session), chat());
        let second_tab = workspace.add_tab(Some(second_session), chat());
        workspace.focus_tab(first_tab);
        let mut workspace_render = ChatWorkspaceRenderState {
            hovered_tab: Some(first_tab),
            ..ChatWorkspaceRenderState::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();

        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 40, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();

        assert_eq!(
            workspace_render.tab_hit_areas,
            vec![
                HitArea {
                    id: first_tab,
                    area: Rect::new(0, 0, 8, 1),
                },
                HitArea {
                    id: second_tab,
                    area: Rect::new(9, 0, 9, 1),
                },
            ]
        );
        assert_eq!(
            workspace_render.tab_close_hit_areas,
            vec![
                HitArea {
                    id: first_tab,
                    area: Rect::new(7, 0, 1, 1),
                },
                HitArea {
                    id: second_tab,
                    area: Rect::new(17, 0, 1, 1),
                },
            ]
        );
        assert_eq!(terminal.backend().buffer()[(7, 0)].symbol(), "×");
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(7, 0)),
            Some(first_tab)
        );
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
            None
        );
        workspace_render.hovered_tab = None;
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(17, 0)),
            Some(second_tab),
            "the close hitbox must work even when a terminal omits a prior mouse-move event"
        );
    }

    #[test]
    fn clipped_unicode_tab_does_not_expose_a_false_close_button() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let session_id = Uuid::now_v7();
        let catalog = SessionCatalogView {
            sessions: vec![session_info(session_id, "日本")],
            current_id: None,
        };
        let mut workspace = ChatWorkspace::new(chat());
        let tab_id = workspace.add_tab(Some(session_id), chat());
        workspace.focus_tab(tab_id);
        let mut workspace_render = ChatWorkspaceRenderState {
            hovered_tab: Some(tab_id),
            ..ChatWorkspaceRenderState::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(7, 1)).unwrap();

        terminal
            .draw(|frame| {
                render_tab_bar(
                    frame,
                    Rect::new(0, 0, 7, 1),
                    &workspace,
                    &mut workspace_render,
                    &catalog,
                );
            })
            .unwrap();

        assert_eq!(
            workspace_render.tab_hit_areas,
            vec![HitArea {
                id: tab_id,
                area: Rect::new(0, 0, 7, 1),
            }]
        );
        assert!(workspace_render.tab_close_hit_areas.is_empty());
        assert_ne!(terminal.backend().buffer()[(6, 0)].symbol(), "×");
        assert_eq!(
            workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
            None
        );
    }

    #[test]
    fn tab_bar_tabs_can_be_empty_for_blank_new_session() {
        let workspace = ChatWorkspace::new(chat());

        assert!(tab_bar_tab_ids(&workspace).is_empty());
    }

    #[test]
    fn sticky_user_message_row_supports_multiple_prompts() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let mut chat = chat();
        chat.notifications.clear();
        // Two user messages interleaved with assistant replies.
        // Line layout (each user msg = 3 lines, each assistant = 1 line, and a
        // blank row between a prompt and a reply):
        //   lines 0-2:  user "first prompt"
        //   line 4:   assistant "reply 0" (blank row 3 above)
        //   lines 6-8:  user "second prompt" (blank row 5 above)
        //   lines 10-29: assistant "reply 1".."reply 20" (blank row 9) → 30 lines
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "first prompt".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "reply 0".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "second prompt".into(),
            action: None,
        });
        chat.entries.extend((1..=20).map(|index| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: format!("reply {index}"),
            action: None,
        }));

        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

        let draw = |terminal: &mut Terminal<TestBackend>,
                    chat: &mut ChatModel,
                    pane_render: &mut ChatPaneRenderState| {
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, 12),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();
        };

        // Pinned to the bottom while a long reply streams in is exactly when the
        // prompt is out of sight, so the sticky row shows there too.
        draw(&mut terminal, &mut chat, &mut pane_render);
        let following = terminal_text(&terminal, 60, 12);
        assert!(
            following.contains("> second prompt"),
            "sticky row should pin the latest prompt while auto-scrolling: {following:?}"
        );
        assert!(
            chat.auto_scroll,
            "pinning a prompt must not knock the transcript out of auto-scroll"
        );
        assert!(
            following.contains("reply 20"),
            "the newest line stays visible once the header takes a row: {following:?}"
        );

        // Scroll past the latest user message (ends at line 9): sticky shows
        // the most recently scrolled-past prompt ("second prompt").
        chat.auto_scroll = false;
        chat.scroll = 9;
        draw(&mut terminal, &mut chat, &mut pane_render);
        let second_sticky = terminal_text(&terminal, 60, 12);
        assert!(
            second_sticky.contains("> second prompt"),
            "sticky row should show the most recently scrolled-past prompt: {second_sticky:?}"
        );
        assert_eq!(terminal.backend().buffer()[(1, 0)].symbol(), ">");
        assert_eq!(
            pane_render.sticky_user_msg_scroll_target,
            Some(6),
            "clicking sticky row should jump to the second prompt's line offset"
        );

        // Keep scrolling up into the second prompt (lines 6-8): it now governs
        // the top of the viewport without having scrolled past, so the older
        // prompt must let go of the header instead of hanging over it.
        for scroll in [8, 7, 6] {
            chat.scroll = scroll;
            draw(&mut terminal, &mut chat, &mut pane_render);
            let rendered = terminal_text(&terminal, 60, 12);
            assert!(
                pane_render.sticky_user_msg_area.is_none(),
                "scroll {scroll}: header pinned to a prompt the viewport moved past: {rendered:?}"
            );
            assert!(
                !rendered.contains("> first prompt"),
                "scroll {scroll}: stale prompt rendered over the newer one: {rendered:?}"
            );
        }

        // Scroll further past the older user message (reply 0 at line 4):
        // sticky row switches to "first prompt".
        chat.scroll = 4;
        draw(&mut terminal, &mut chat, &mut pane_render);
        let first_sticky = terminal_text(&terminal, 60, 12);
        assert!(
            first_sticky.contains("> first prompt"),
            "sticky row should switch to the older prompt: {first_sticky:?}"
        );
        assert_eq!(terminal.backend().buffer()[(1, 0)].symbol(), ">");
        assert_eq!(
            pane_render.sticky_user_msg_scroll_target,
            Some(0),
            "clicking sticky row should jump to the first prompt's line offset"
        );

        // Hovering lifts the row background, so the jump is discoverable
        // rather than a hidden hotspot — and without an underline.
        let sticky_row = pane_render.sticky_user_msg_area.unwrap();
        assert_ne!(
            sticky_hover_bg(),
            theme().user_bg,
            "the hover tint must differ from the resting prompt background"
        );
        let row_style = |terminal: &Terminal<TestBackend>, x: u16| {
            terminal.backend().buffer()[(x, sticky_row.y)].style()
        };
        assert_eq!(
            row_style(&terminal, sticky_row.x + 1).bg,
            Some(theme().user_bg),
            "unhovered sticky row keeps the plain prompt background"
        );

        pane_render.hovered_position = Some(ratatui::layout::Position::new(
            sticky_row.x + 1,
            sticky_row.y,
        ));
        draw(&mut terminal, &mut chat, &mut pane_render);
        // Both the prefix cell and the padding past the text pick up the tint,
        // so the whole row reads as one hovered surface.
        for x in [sticky_row.x, sticky_row.x + sticky_row.width - 1] {
            assert_eq!(
                row_style(&terminal, x).bg,
                Some(sticky_hover_bg()),
                "hovered sticky row highlights its background at x={x}"
            );
            assert!(
                !row_style(&terminal, x)
                    .add_modifier
                    .contains(Modifier::UNDERLINED),
                "hovered sticky row is not underlined at x={x}"
            );
        }
        pane_render.hovered_position = None;

        // Partial scroll: only part of the most recent fully-scrolled-past
        // prompt is off-screen — no sticky row yet.
        chat.scroll = 2;
        draw(&mut terminal, &mut chat, &mut pane_render);
        assert_eq!(
            terminal.backend().buffer()[(1, 0)].symbol(),
            " ",
            "no sticky row when the most recent prompt is only partially scrolled off"
        );
        assert!(pane_render.sticky_user_msg_area.is_none());

        // A transcript short enough to fit has nothing scrolled past to pin.
        chat.entries.truncate(1);
        chat.auto_scroll = true;
        draw(&mut terminal, &mut chat, &mut pane_render);
        assert!(pane_render.sticky_user_msg_area.is_none());
    }

    #[test]
    fn sticky_user_message_row_never_starves_the_transcript_on_short_panes() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };

        // Squeeze the pane down a row at a time. However little room is left,
        // pinning a prompt must never cost the transcript its last row — the
        // newest line has to stay on screen.
        let mut pinned_at_some_height = false;
        for height in 4..=14u16 {
            let mut chat = chat();
            chat.notifications.clear();
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: "prompt".into(),
                action: None,
            });
            chat.entries.extend((1..=20).map(|index| ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!("reply {index}"),
                action: None,
            }));

            let mut pane_render = ChatPaneRenderState::default();
            let mut terminal = Terminal::new(TestBackend::new(60, height)).unwrap();
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        &mut chat,
                        &mut pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, 60, height),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            composer_focused: true,
                            is_focused: true,
                        },
                    );
                })
                .unwrap();

            if pane_render.sticky_user_msg_area.is_none() {
                continue;
            }
            pinned_at_some_height = true;
            let rendered = terminal_text(&terminal, 60, height);
            assert!(
                rendered.contains("reply 20"),
                "height {height}: newest line pushed off by the sticky header: {rendered:?}"
            );
        }

        assert!(
            pinned_at_some_height,
            "sweep never pinned a header, so it proved nothing"
        );
    }

    #[test]
    fn separator_fills_exact_width_for_any_label() {
        let text = |line: &Line<'static>| -> String {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        };
        for label in [
            "",
            "14:23",
            "2026年10月13日",
            "a-label-much-wider-than-the-pane",
        ] {
            for avail in [1usize, 12, 40] {
                let line = render_separator(label, avail);
                assert_eq!(
                    line.width(),
                    avail,
                    "{label:?} at {avail}: {:?}",
                    text(&line)
                );
            }
        }
        assert_eq!(text(&render_separator("14:23", 10)), "──── 14:23");
        assert_eq!(text(&render_separator("a-long-label", 8)), " a-long…");
    }
}
