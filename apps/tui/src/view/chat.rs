mod confirmation;
mod entry_cache;
mod messages;
mod new_session;
mod overlays;
mod search;
mod selection;
mod separators;
mod shell_surface;
mod sidebar;
mod tab_bar;
mod tool_calls;
mod transcript;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph},
};

use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{
    App, ChatEntryRenderCache, ChatPaneRenderState, DetailToggleHitArea, HitArea,
    SessionCatalogView,
};
use crate::markdown;
use crate::model::chat::{ChatEntryKind, ChatModel, ChatRegion, PaneLayout, RegionSeparator};
use crate::theme::*;

use confirmation::{confirmation_pane_height, render_confirmation_pane};
use messages::{
    render_notification_pane, render_sticky_user_line, render_thought_heading, sticky_hover_bg,
};
use overlays::{
    render_chat_overlays, render_history_search_pane, render_input_with_focus, render_mention_pane,
    render_search_bar, render_slash_pane, render_transcript_mode_bar, should_show_mention_pane,
    should_show_slash_pane,
};
use separators::{SeparatorLook, render_junction, render_labelled_line, render_line};
use shell_surface::{TerminalState, render_terminal_pane};
use tool_calls::{is_tool_toggle_line, refresh_running_tool_heading};

use entry_cache::{
    EntryRenderInput, entry_body_layout, entry_render_inputs, estimated_rows, realign_heading_meta,
    render_entry, streaming_answer_idx,
};
use selection::retain_selection;
pub(crate) use selection::{
    copy_button_at, copy_button_hit, row_text, selection_text, transcript_end_at,
};
use tab_bar::{render_collapsed_split_badge, render_tab_bar, tab_bar_tab_ids};
use transcript::{TranscriptHover, TranscriptMarks, render_transcript};

/// A finished tool call with output collapses to its heading, so the heading toggles it.
fn tool_call_is_expandable(entry: &crate::model::chat::ChatEntry) -> bool {
    match &entry.action {
        Some(crate::model::chat::ToolActionState::Running { output, .. })
        | Some(crate::model::chat::ToolActionState::Finished { output, .. }) => !output.is_empty(),
        None => false,
    }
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
mod tests;
