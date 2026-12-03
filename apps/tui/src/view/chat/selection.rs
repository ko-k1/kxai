//! Text selection and copy buttons over the last frame's transcript: what a
//! screen position selects, what a selection or button copies, and when a
//! selection no longer points at the text it was made on.

use std::time::Instant;

use crate::app::{ChatEntryRenderCache, ChatPaneRenderState};
use crate::model::chat::ChatModel;

use super::entry_cache::{entry_render_inputs, render_entry};
use super::transcript;

/// The projection bytes of entry `idx` inside the selection `from..to`.
pub(super) fn selected_bytes(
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
pub(super) fn retain_selection(pane: &mut ChatPaneRenderState, entry_count: usize) {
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
