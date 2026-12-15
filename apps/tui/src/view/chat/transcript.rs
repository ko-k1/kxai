//! The virtual transcript: row arithmetic (entry offsets and the scroll
//! anchor that keeps the visible rows still while heights change), and
//! drawing the rows in view with hover, selection, and search marks.

use std::ops::Range;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};

use crate::app::{ChatEntryRenderCache, ScrollAnchor};
use crate::theme::*;

use super::motion::{fade, fade_in_cells, fade_line, light_mark, tint_cells};
use super::selection::selected_bytes;
use crate::view::fade::fade_area_in;

/// Start row of every entry, plus the total row count at the end.
pub(super) fn entry_starts(heights: &[usize]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(heights.len() + 1);
    let mut row = 0;
    starts.push(row);
    for height in heights {
        row += height;
        starts.push(row);
    }
    starts
}

/// Entries with at least one row in `rows`.
pub(super) fn entries_in(starts: &[usize], rows: Range<usize>) -> Range<usize> {
    let count = starts.len().saturating_sub(1);
    // The first entry ending after the top row, then up to the first starting
    // at or after the bottom row.
    let first = starts[1..].partition_point(|&end| end <= rows.start);
    let end = first + starts[first..count].partition_point(|&start| start < rows.end);
    first..end.min(count)
}

/// The entry the viewport at `scroll` is pinned to: the first entry in view
/// whose height is exact (`exact`), or else the entry under the top row.
///
/// WHY: anchoring on rows the user has actually seen keeps them still when an
/// estimated entry above or around them renders at its real height.
pub(super) fn anchor_at(
    starts: &[usize],
    scroll: usize,
    rows: usize,
    exact: impl Fn(usize) -> bool,
) -> ScrollAnchor {
    let in_view = entries_in(starts, scroll..scroll + rows.max(1));
    let entry_idx = in_view
        .clone()
        .find(|&idx| exact(idx) && starts[idx + 1] > starts[idx])
        .unwrap_or(in_view.start);
    ScrollAnchor {
        entry_idx,
        entry_row: starts.get(entry_idx).copied().unwrap_or(0) as isize - scroll as isize,
        scroll,
    }
}

/// The scroll that puts the anchor's entry back on its viewport row.
///
/// An entry that shrank keeps at least its last row in view.
pub(super) fn anchored_scroll(starts: &[usize], anchor: ScrollAnchor) -> usize {
    let Some((&start, &end)) = starts
        .get(anchor.entry_idx)
        .zip(starts.get(anchor.entry_idx + 1))
    else {
        return anchor.scroll;
    };
    let last_row = end.saturating_sub(1).max(start);
    let scroll = start as isize - anchor.entry_row;
    let scroll = scroll.min(last_row as isize).max(0);
    scroll as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_in_finds_every_entry_touching_the_rows() {
        let starts = entry_starts(&[3, 0, 2, 5]);
        assert_eq!(starts, [0, 3, 3, 5, 10]);

        assert_eq!(entries_in(&starts, 0..1), 0..1);
        assert_eq!(entries_in(&starts, 2..4), 0..3);
        assert_eq!(
            entries_in(&starts, 3..5),
            2..3,
            "an empty entry touches no row"
        );
        assert_eq!(entries_in(&starts, 9..20), 3..4);
        assert_eq!(entries_in(&starts, 10..12), 4..4);
        assert_eq!(entries_in(&entry_starts(&[]), 0..5), 0..0);
    }

    #[test]
    fn an_anchor_keeps_its_row_when_an_entry_above_changes_height() {
        // Entry 1 is in view from row 8 of 10; entry 0 above is an estimate.
        let before = entry_starts(&[10, 6, 4]);
        let anchor = anchor_at(&before, 8, 5, |idx| idx != 0);
        assert_eq!(anchor.entry_idx, 1);
        assert_eq!(anchor.entry_row, 2);

        // Entry 0 rendered at 25 rows: entry 1 moved down 15 rows, and so
        // does the scroll.
        let after = entry_starts(&[25, 6, 4]);
        assert_eq!(anchored_scroll(&after, anchor), 23);
    }

    #[test]
    fn an_anchor_inside_an_entry_survives_that_entry_shrinking() {
        let before = entry_starts(&[2, 20, 4]);
        let anchor = anchor_at(&before, 15, 5, |_| true);
        assert_eq!((anchor.entry_idx, anchor.entry_row), (1, -13));

        let after = entry_starts(&[2, 6, 4]);
        assert_eq!(anchored_scroll(&after, anchor), 7, "its last row stays");
    }
}

/// Where the pointer rests over the transcript.
#[derive(Clone, Copy)]
pub(super) struct TranscriptHover {
    /// A hovered toggle row, highlighted across.
    pub(super) toggle_row: Option<u16>,
    /// The hovered cell, which lifts a copy button under it.
    pub(super) cell: Option<ratatui::layout::Position>,
}

/// What paints over the transcript text: the transcript mode's cursor row,
/// the selection, search matches, and the motions over them.
#[derive(Clone, Copy)]
pub(super) struct TranscriptMarks<'a> {
    pub(super) selection: Option<(crate::render::Anchor, crate::render::Anchor)>,
    pub(super) search: Option<&'a crate::app::TranscriptSearch>,
    pub(super) cursor: Option<crate::app::TranscriptRow>,
    /// The current match just moved: it lands bright and settles.
    pub(super) match_pulse: Option<crate::app::Motion>,
    /// The text `y` just copied, flashing as it fades.
    pub(super) copy_flash: Option<(
        (crate::render::Anchor, crate::render::Anchor),
        crate::app::Motion,
    )>,
    /// The turn's moments: calls that just settled, the footer of a turn
    /// that just ended, and a thought folding away.
    pub(super) turn: TurnMarks<'a>,
}

/// What a turn's moments paint over the transcript while they play.
#[derive(Clone, Copy, Default)]
pub(super) struct TurnMarks<'a> {
    /// Calls that just settled: each heading lit in its outcome's tint.
    pub(super) landings: &'a [crate::app::motion::Landing],
    /// The footer of the turn that just ended, fading in.
    pub(super) turn_settle: Option<(usize, crate::app::Motion)>,
    /// A thought folding away: its body rows below its heading, which the
    /// layout counted into its height.
    pub(super) fold: Option<&'a crate::app::motion::ThoughtFold>,
    /// Entries just added live, each fading in.
    pub(super) arrivals: &'a [(usize, crate::app::Motion)],
}

/// Draw the rows `scroll..` of the transcript from the entries in view.
///
/// INVARIANT: every entry with a row in view is rendered at this width
/// (`starts` come from its real line count); entries out of view may hold
/// stale lines and are never read.
pub(super) fn render_transcript(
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
        match_pulse,
        copy_flash,
        turn,
    } = marks;
    let cursor_style = Style::default().bg(theme().cursor_line);
    let selection_style = Style::default().bg(theme().selection);
    let match_style = Style::default().bg(theme().search_match);
    // WHY: a jump scrolls the match in; lit at first, it shows the eye where
    // it landed before it settles to the current match's tint.
    let current_bg = match match_pulse {
        Some(pulse) => fade(
            mix_colors(theme().search_current, theme().warn, 70),
            theme().search_current,
            pulse.eased(),
        ),
        None => theme().search_current,
    };
    let current_style = Style::default().bg(current_bg).add_modifier(Modifier::BOLD);
    let copied_tint = mix_colors(theme().diff_add_bg, theme().success, 30);
    let failed_tint = mix_colors(theme().diff_remove_bg, theme().error, 30);
    // WHY: the default theme leaves the background to the terminal, which
    // has no colour to fade from; the surface is the nearest the theme knows.
    let under = match theme().background {
        Color::Reset => theme().surface,
        background => background,
    };
    let current = search.and_then(|search| search.current);

    f.buffer_mut().set_style(area, Style::default());
    let visible_end = scroll.saturating_add(area.height as usize);
    let mut y = area.y;
    for idx in entries_in(starts, scroll..visible_end) {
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
        let landing = turn
            .landings
            .iter()
            .rev()
            .find(|landing| landing.entry == idx);
        let settling = turn
            .turn_settle
            .filter(|(entry, _)| *entry == idx)
            .map(|(_, motion)| motion);
        let arriving = turn
            .arrivals
            .iter()
            .rev()
            .find(|(entry, _)| *entry == idx)
            .map(|(_, motion)| *motion);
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
            // WHY: a call that just settled answers "what just finished?":
            // its heading lands in its outcome's tint and settles, and its
            // mark settles from bright to its own colour.
            if let Some(landing) = landing.filter(|_| index == entries[idx].lead_rows) {
                let tint = if landing.succeeded {
                    copied_tint
                } else {
                    failed_tint
                };
                let progress = landing.motion.eased();
                tint_cells(
                    f.buffer_mut(),
                    (area.x, y),
                    std::slice::from_ref(&(0..area.width)),
                    (under, tint),
                    1.0 - progress,
                );
                light_mark(f.buffer_mut(), (area.x, y), area.width, progress);
            }
            // The footer of a turn that just ended fades in where it closed.
            if let Some(settling) = settling {
                fade_in_cells(
                    f.buffer_mut(),
                    (area.x, y),
                    area.width,
                    under,
                    settling.eased(),
                );
            }
            // A row that just arrived fades in, its panel with it.
            if let Some(arriving) = arriving {
                fade_area_in(
                    f.buffer_mut(),
                    Rect::new(area.x, y, area.width, 1),
                    theme().background,
                    arriving.eased(),
                );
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
            // The copied text shows in the success tint and fades out.
            if let Some(((from, to), flash)) = copy_flash
                && let Some(range) = selected_bytes(idx, &entries[idx], from, to)
                && let Some(meta) = entries[idx].meta.get(index)
            {
                let columns = crate::render::columns(
                    &meta.segments,
                    &entries[idx].projection,
                    &range,
                    crate::render::active_profile(),
                );
                tint_cells(
                    f.buffer_mut(),
                    (area.x, y),
                    &columns,
                    (under, copied_tint),
                    1.0 - flash.eased(),
                );
            }
            y += 1;
        }
        // A folding thought's body: the rows it showed, fewer each frame,
        // fading toward the background, so what follows rises into place.
        if let Some(fold) = turn.fold.filter(|fold| fold.entry == idx) {
            let first = lines.len();
            let rows_end = (visible_end - offset).min(first + fold.shown_rows());
            let rows_start = scroll.saturating_sub(offset).max(first);
            let left = 1.0 - fold.motion.eased();
            for row in rows_start..rows_end {
                let line = fade_line(fold.rows[row - first].clone(), under, left);
                f.buffer_mut().set_line(area.x, y, &line, area.width);
                y += 1;
            }
        }
    }
}

/// Brighten the text of the `width` columns at (`x`, `y`): each colored
/// character moves halfway toward the theme's text color, so dim parts (a
/// duration, a status) brighten most and every color keeps its hue. A named
/// terminal color has no channels to mix, so it turns bold instead.
pub(super) fn brighten_text(buffer: &mut ratatui::buffer::Buffer, x: u16, y: u16, width: u16) {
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

/// The style-only fill painted after an entry's line (ADR-0011 spike).
fn line_fill(entry: &ChatEntryRenderCache, index: usize) -> Option<&(Style, std::ops::Range<u16>)> {
    entry.meta.get(index).and_then(|meta| meta.fill.as_ref())
}
