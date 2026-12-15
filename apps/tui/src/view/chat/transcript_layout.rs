//! One frame's transcript layout for a chat pane: every entry's height
//! (exact once laid out at this width, estimated for an answer out of view),
//! the scroll a search match or the transcript cursor asks for, and the
//! entries in view laid out until their real heights stop moving the scroll.

use std::time::Instant;

use crate::app::{ChatEntryRenderCache, ChatPaneRenderState, Motion, TranscriptRow, motion};
use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel};

use super::HIGHLIGHT_FRAME_BUDGET;
use super::entry_cache::{
    EntryRenderInput, entry_render_inputs, estimated_rows, realign_heading_meta, render_entry,
};
use super::messages::render_thought_heading;
use super::selection::retain_selection;
use super::tool_calls::refresh_running_tool_heading;
use super::{search, transcript};

/// Where a pane's transcript settled this frame.
pub(super) struct TranscriptLayout {
    /// Start row of every entry, plus the total row count at the end.
    pub(super) starts: Vec<usize>,
    pub(super) scroll: usize,
    pub(super) max_scroll: usize,
    /// The prompt pinned above the transcript, when it scrolled out of view.
    pub(super) pinned: Option<UserMessageRange>,
}

/// Lay out a pane's transcript for a `track_lines`-row track whose rows wrap
/// at `avail` columns, and settle its scroll, selection, and cursor.
///
/// INVARIANT: every entry with a row in view is laid out at `width` when this
/// returns, so `starts` is exact over the rows in view.
pub(super) fn lay_out_transcript(
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    thinking_wave_phase: f64,
    avail: usize,
    width: u16,
    track_lines: usize,
    turn_motions: bool,
) -> TranscriptLayout {
    let entry_count = chat.entries.len();
    if turn_motions {
        retain_turn_motions(chat, &mut pane_render.motion);
    }
    // A folding thought keeps the body rows it still shows in its height.
    let fold_rows = pane_render
        .motion
        .thought_fold
        .as_ref()
        .filter(|_| turn_motions)
        .map(|fold| (fold.entry, fold.shown_rows()));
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
    let found_nothing = pane_render
        .search
        .as_ref()
        .is_some_and(search::finds_nothing);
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
    // WHY: each motion marks a change the eye would otherwise hunt for: the
    // match a jump landed on, and a query that has just stopped matching.
    if reveal.is_some() {
        pane_render.motion.match_pulse = Some(Motion::new(motion::MATCH_PULSE));
    }
    if !found_nothing
        && pane_render
            .search
            .as_ref()
            .is_some_and(search::finds_nothing)
    {
        pane_render.motion.no_match = Some(Motion::new(motion::NO_MATCH_FLASH));
    }
    let mut pass = LayoutPass {
        inputs: entry_render_inputs(chat, thinking_wave_phase),
        avail,
        width,
        track_lines,
        deadline: Instant::now() + HIGHLIGHT_FRAME_BUDGET,
        rendered: vec![false; entry_count],
        heights: Vec::with_capacity(entry_count),
        starts: Vec::new(),
        requested: None,
        fold_rows,
    };
    pass.measure(chat, pane_render);

    // Render what the viewport shows, then lay out again: the real heights
    // move rows below them, and may pull more entries into view. Each pass
    // renders at least one entry, and an entry renders once a frame.
    pass.starts = transcript::entry_starts(&pass.heights);
    pass.requested = (!chat.auto_scroll).then(|| match pane_render.scroll_anchor {
        Some(anchor) if anchor.scroll == chat.scroll && anchor.entry_idx < entry_count => {
            transcript::anchored_scroll(&pass.starts, anchor)
        }
        _ => chat.scroll,
    });
    if let Some((idx, range)) = reveal.filter(|(idx, _)| *idx < entry_count) {
        pass.reveal_match(chat, pane_render, idx, &range);
    }
    pass.reveal_cursor(chat, pane_render);
    let (max_scroll, scroll_pos, pinned) = pass.settle(chat, pane_render);

    chat.scroll = scroll_pos;
    if chat.scroll >= max_scroll {
        chat.auto_scroll = true;
    }
    chat.max_scroll = max_scroll;
    chat.viewport_rows = track_lines.saturating_sub(usize::from(pinned.is_some()));
    pane_render.pending_detail_viewport_adjustment = None;
    pane_render.scroll_anchor = Some(transcript::anchor_at(
        &pass.starts,
        scroll_pos,
        track_lines,
        |_| true,
    ));
    // A search still building texts needs frames too, as pending highlights do.
    pane_render.highlight_pending =
        transcript::entries_in(&pass.starts, scroll_pos..scroll_pos + track_lines)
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
    TranscriptLayout {
        starts: pass.starts,
        scroll: scroll_pos,
        max_scroll,
        pinned,
    }
}

/// The state one frame's transcript layout builds up.
struct LayoutPass {
    inputs: Vec<EntryRenderInput>,
    avail: usize,
    width: u16,
    track_lines: usize,
    /// When syntect stops highlighting this frame and code shows plain.
    deadline: Instant,
    /// Entries laid out this frame; an entry lays out at most once.
    rendered: Vec<bool>,
    heights: Vec<usize>,
    /// Start row of every entry, from `heights`.
    starts: Vec<usize>,
    /// The scroll asked for; `None` follows the end.
    requested: Option<usize>,
    /// A folding thought's entry and the body rows it still shows below
    /// its heading, past its own lines.
    fold_rows: Option<(usize, usize)>,
}

impl LayoutPass {
    /// Whether `cache` holds entry `idx` as it renders this frame.
    fn is_fresh(&self, cache: &ChatEntryRenderCache, idx: usize) -> bool {
        cache.key == Some(self.inputs[idx].key) && cache.width == self.width
    }

    /// Lay out entry `idx` now and record its exact height; `starts` is the
    /// caller's to recompute.
    fn render(&mut self, entry: &ChatEntry, cache: &mut ChatEntryRenderCache, idx: usize) {
        render_entry(
            entry,
            cache,
            self.inputs[idx],
            self.avail,
            self.width,
            self.deadline,
        );
        self.rendered[idx] = true;
        self.heights[idx] = cache.lines.len() + self.fold_rows_of(idx);
    }

    /// Rows entry `idx` shows past its own lines while it folds.
    fn fold_rows_of(&self, idx: usize) -> usize {
        self.fold_rows
            .filter(|(entry, _)| *entry == idx)
            .map_or(0, |(_, rows)| rows)
    }

    /// Lay out entry `idx` if its rows are stale, so the rows a reveal
    /// lands on are exact.
    fn ensure_rendered(&mut self, entry: &ChatEntry, cache: &mut ChatEntryRenderCache, idx: usize) {
        if !self.is_fresh(cache, idx) {
            self.render(entry, cache, idx);
            self.starts = transcript::entry_starts(&self.heights);
        }
    }

    /// Give every entry a height: exact once rendered at this width,
    /// estimated for an answer out of view. Other kinds render now: they
    /// never reach syntect, so they are cheap, and their heights stay exact.
    fn measure(&mut self, chat: &ChatModel, pane_render: &mut ChatPaneRenderState) {
        for (idx, entry) in chat.entries.iter().enumerate() {
            let cache = &mut pane_render.entry_caches[idx];
            let input = self.inputs[idx];
            let lines_before = cache.lines.len();
            if self.is_fresh(cache, idx)
                && entry.kind == ChatEntryKind::ToolCall
                && !refresh_running_tool_heading(
                    &mut cache.lines,
                    cache.lead_rows,
                    cache.indent,
                    entry.action.as_ref(),
                    &mut cache.tool_heading,
                    self.avail,
                )
            {
                cache.key = None;
            }
            realign_heading_meta(cache, lines_before);
            if !self.is_fresh(cache, idx) && entry.kind != ChatEntryKind::AssistantToken {
                render_entry(entry, cache, input, self.avail, self.width, self.deadline);
                self.rendered[idx] = true;
            }
            // The streaming heading's colour wave and elapsed count move every frame;
            // the body stays cached.
            if let (Some(live), ChatEntryKind::Thought { duration, expanded }) =
                (input.live_thought, &entry.kind)
                && let Some(heading) = cache.lines.get_mut(cache.lead_rows)
            {
                *heading = render_thought_heading(*duration, *expanded, Some(live));
            }
            self.heights.push(if self.is_fresh(cache, idx) {
                cache.lines.len() + self.fold_rows_of(idx)
            } else {
                input.lead_rows + estimated_rows(entry, cache, input.key, self.width, self.avail)
            });
        }
    }

    /// Scroll the current search match's row a third of the way down the
    /// viewport.
    fn reveal_match(
        &mut self,
        chat: &mut ChatModel,
        pane_render: &mut ChatPaneRenderState,
        idx: usize,
        range: &std::ops::Range<usize>,
    ) {
        let cache = &mut pane_render.entry_caches[idx];
        self.ensure_rendered(&chat.entries[idx], cache, idx);
        let row = self.starts[idx] + search::match_row(cache, range);
        self.requested = Some(row.saturating_sub(self.track_lines / 3));
        chat.auto_scroll = false;
        // In transcript mode the cursor lands on the match.
        if let Some(mode) = pane_render.transcript_mode.as_mut() {
            mode.cursor = TranscriptRow {
                entry: idx,
                line: row - self.starts[idx],
            };
            mode.reveal = false;
        }
    }

    /// Lay out a moved transcript cursor and scroll it just into view.
    fn reveal_cursor(&mut self, chat: &mut ChatModel, pane_render: &mut ChatPaneRenderState) {
        let entry_count = chat.entries.len();
        let Some(mode) = pane_render
            .transcript_mode
            .as_mut()
            .filter(|mode| mode.reveal && entry_count > 0)
        else {
            return;
        };
        mode.reveal = false;
        let idx = mode.cursor.entry.min(entry_count - 1);
        let cache = &mut pane_render.entry_caches[idx];
        self.ensure_rendered(&chat.entries[idx], cache, idx);
        let line = if idx == mode.cursor.entry {
            mode.cursor.line
        } else {
            usize::MAX
        };
        mode.cursor = TranscriptRow {
            entry: idx,
            line: line.min(cache.lines.len().saturating_sub(1)),
        };
        let row = self.starts[idx] + mode.cursor.line;
        // WHY: one row short of the track, so a pinned prompt header cannot
        // cover the cursor's row.
        let viewport = self.track_lines.saturating_sub(1).max(1);
        let current = self
            .requested
            .unwrap_or_else(|| self.starts[entry_count].saturating_sub(self.track_lines));
        let target = if row < current {
            Some(row)
        } else if row >= current + viewport {
            Some(row + 1 - viewport)
        } else {
            None
        };
        if let Some(target) = target {
            self.requested = Some(target);
            chat.auto_scroll = false;
        }
    }

    /// Resolve the scroll, lay out the stale entries it shows, and repeat
    /// until none is stale: `(max_scroll, scroll, pinned prompt)`.
    fn settle(
        &mut self,
        chat: &ChatModel,
        pane_render: &mut ChatPaneRenderState,
    ) -> (usize, usize, Option<UserMessageRange>) {
        let entry_count = chat.entries.len();
        let track_lines = self.track_lines;
        loop {
            let user_msg_ranges = user_message_ranges(&chat.entries, &self.starts, &self.inputs);
            let (max_scroll, scroll, pinned) = resolve_scroll(
                self.starts[entry_count],
                track_lines,
                self.requested,
                &user_msg_ranges,
            );
            let caches = &pane_render.entry_caches;
            let stale: Vec<usize> =
                transcript::entries_in(&self.starts, scroll..scroll + track_lines)
                    .filter(|&idx| {
                        !self.rendered[idx]
                            && (!self.is_fresh(&caches[idx], idx) || caches[idx].highlight_pending)
                    })
                    .collect();
            if stale.is_empty() {
                return (max_scroll, scroll, pinned);
            }
            let anchor = self.requested.map(|_| {
                transcript::anchor_at(&self.starts, scroll, track_lines, |idx| {
                    self.is_fresh(&caches[idx], idx)
                })
            });
            for idx in stale {
                self.render(&chat.entries[idx], &mut pane_render.entry_caches[idx], idx);
            }
            self.starts = transcript::entry_starts(&self.heights);
            if let Some(anchor) = anchor {
                self.requested = Some(transcript::anchored_scroll(&self.starts, anchor));
            }
        }
    }
}

/// Drop the turn's motions whose entry no longer is what they mark, such as
/// after `/clear` or an undo moved the entries under them.
fn retain_turn_motions(chat: &ChatModel, motion: &mut crate::app::PaneMotion) {
    use crate::model::chat::ToolActionState;
    let entries = &chat.entries;
    motion.landings.retain(|landing| {
        entries
            .get(landing.entry)
            .is_some_and(|entry| matches!(entry.action, Some(ToolActionState::Finished { .. })))
    });
    if motion.turn_settle.is_some_and(|(footer, _)| {
        entries
            .get(footer)
            .is_none_or(|entry| entry.kind != ChatEntryKind::ResponseFooter)
    }) {
        motion.turn_settle = None;
    }
    if motion.thought_fold.as_ref().is_some_and(|fold| {
        !entries.get(fold.entry).is_some_and(|entry| {
            matches!(
                entry.kind,
                ChatEntryKind::Thought {
                    duration: Some(_),
                    expanded: false
                }
            )
        })
    }) {
        motion.thought_fold = None;
    }
    motion.arrivals.retain(|(entry, _)| *entry < entries.len());
}

/// Line range a user message occupies in the transcript — the same basis as
/// [`ChatModel::scroll`].
#[derive(Clone, Copy)]
pub(super) struct UserMessageRange {
    pub(super) entry_idx: usize,
    pub(super) line_start: usize,
    line_end: usize,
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
