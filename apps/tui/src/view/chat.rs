mod agent_tabs;
mod confirmation;
mod entry_cache;
mod jump_latest;
mod messages;
mod motion;
mod new_session;
mod overlays;
mod queue;
mod search;
mod selection;
mod separators;
mod shell_surface;
mod shimmer;
mod sidebar;
mod tab_bar;
mod tool_calls;
mod transcript;
mod transcript_layout;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph},
};

use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{
    App, ChatPaneRenderState, DetailToggleHitArea, HitArea, ScrollbarThumb, SessionCatalogView,
};
use crate::markdown;
use crate::model::chat::{ChatEntryKind, ChatModel, ChatRegion, PaneLayout, RegionSeparator};
use crate::model::graph::GraphNode;
use crate::theme::*;
use crate::view::fade::fade_layer;

use confirmation::{PromptMotion, confirmation_pane_height, render_confirmation_pane};
use messages::{
    render_notification_pane, render_side_panel, render_sticky_user_line, sticky_hover_bg,
};
use overlays::{
    BarMotion, render_chat_overlays, render_history_search_pane, render_input_with_focus,
    render_mention_pane, render_search_bar, render_slash_pane, render_transcript_mode_bar,
    should_show_mention_pane, should_show_slash_pane,
};
use separators::{SeparatorLook, render_junction, render_labelled_line, render_line};
use shell_surface::{TerminalState, render_terminal_pane};
use tool_calls::is_tool_toggle_line;

use entry_cache::{EntryRenderInput, entry_body_layout, streaming_answer_idx};
pub(crate) use selection::{
    copy_button_at, copy_button_hit, row_text, selection_text, transcript_end_at,
};
use tab_bar::{TabBarMotion, render_collapsed_split_badge, render_tab_bar, tab_bar_tab_ids};
use transcript::{TranscriptHover, TranscriptMarks, TurnMarks, render_transcript};
use transcript_layout::{TranscriptLayout, lay_out_transcript};

/// A finished tool call with output collapses to its heading, so the heading toggles it.
fn tool_call_is_expandable(entry: &crate::model::chat::ChatEntry) -> bool {
    match &entry.action {
        Some(crate::model::chat::ToolActionState::Running { output, .. })
        | Some(crate::model::chat::ToolActionState::Finished { output, .. }) => !output.is_empty(),
        None => false,
    }
}

/// The scrollbar thumb for a `viewport_lines`-line view `scroll_position`
/// lines into `viewport_lines + max_scroll`, in half rows of a
/// `track_rows`-row track. WHY half rows: the thumb moves twice as finely,
/// drawn with a half block where it starts or ends inside a row. It stays
/// at least a row long, so it shows and can be grabbed.
fn scrollbar_thumb_geometry(
    viewport_lines: usize,
    max_scroll: usize,
    track_rows: usize,
    scroll_position: usize,
) -> ScrollbarThumb {
    let track = track_rows.saturating_mul(2);
    if track == 0 {
        return ScrollbarThumb::default();
    }

    let total_lines = viewport_lines.saturating_add(max_scroll);
    let len = if total_lines == 0 {
        track
    } else {
        viewport_lines
            .saturating_mul(track)
            .checked_div(total_lines)
            .unwrap_or(0)
            .max(2)
            .min(track)
    };
    let travel = track.saturating_sub(len);
    let top = scroll_position
        .min(max_scroll)
        .saturating_mul(travel)
        .checked_div(max_scroll)
        .unwrap_or(0);

    // WHY the casts hold: the track is a pane's rows, twice over.
    ScrollbarThumb {
        top: top as u32,
        len: len as u32,
    }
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
    let label = markdown::ellipsize(text, avail.saturating_sub(1));
    let dashes = avail.saturating_sub(markdown::str_display_width(&label) + 1);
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

pub(super) fn should_show_new_session_page(chat: &ChatModel) -> bool {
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
    let sessions = app.session_catalog();
    // WHY owned: the panes below borrow the app mutably.
    let setup_hint = app.connection.daemon.model_setup_hint().map(str::to_owned);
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
        render_tab_bar(
            f,
            chunks[0],
            workspace,
            workspace_render,
            &sessions,
            TabBarMotion {
                phase: app.render.thinking_wave_phase,
                panes: Some(&app.render.chat_panes),
            },
        );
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
    let frame = app.render.fades.frame();
    app.render
        .chat_panes
        .retain(|tab_id, _| workspace.tab(*tab_id).is_some());
    let pane_render_states = &mut app.render.chat_panes;
    let shell_sessions = &mut app.shell.sessions;
    let graph = &app.task.list.graph;

    for (tab_id, pane_rect) in panes {
        if pane_rect.width == 0 || pane_rect.height == 0 {
            continue;
        }
        let is_focused = workspace.focused_pane_tab_id() == tab_id;
        let Some(tab) = workspace.tab_mut(tab_id) else {
            continue;
        };
        let pane_render = pane_render_states.entry(tab_id).or_default();
        let agents = graph.session_agents(tab.chat.conversation_id());
        draw_chat_pane(
            f,
            &mut tab.chat,
            pane_render,
            ChatPaneRenderInput {
                area: pane_rect,
                thinking_wave_phase,
                sessions: &sessions,
                agents: &agents,
                is_focused,
                composer_focused: is_focused && focus == ChatRegion::Panes,
                setup_hint: setup_hint.as_deref(),
                frame,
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

/// Syntect time one chat pane may spend per frame before code shows plain.
///
/// WHY: half a 60 fps frame; the rest of a cold answer highlights over the
/// following frames instead of stalling the first.
const HIGHLIGHT_FRAME_BUDGET: Duration = Duration::from_millis(8);
/// The busy row's text while a compaction runs.
const COMPACTING: &str = "Compacting the conversation…";

struct ChatPaneRenderInput<'a> {
    area: Rect,
    thinking_wave_phase: f64,
    sessions: &'a SessionCatalogView,
    /// The agents of the chat's session, which get tabs above the composer.
    agents: &'a [&'a GraphNode],
    /// The pane is the workspace's focused pane (overlays, confirmations).
    is_focused: bool,
    /// Keys reach this pane's composer: it is focused and the chat region,
    /// not the terminal pane or sidebar, has focus.
    composer_focused: bool,
    /// The daemon's setup line while it has no model set up (I-088 S2).
    setup_hint: Option<&'a str>,
    /// The frame count fades use, 0 when no frame clock runs.
    frame: u64,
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
        agents,
        is_focused,
        composer_focused,
        setup_hint,
        frame,
    } = input;
    pane_render.detail_toggle_areas.clear();
    pane_render.version_area = None;
    pane_render.agent_tabs.clear();
    pane_render.agent_view_area = None;
    pane_render.jump_latest_area = None;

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
            setup_hint,
        );
        fade_layer(
            f,
            &mut pane_render.fades.notices,
            frame,
            (!chat.notifications.is_empty()).then_some(area),
            true,
            |f| render_notification_pane(f, &chat.notifications, area),
        );
        let has_input = input_area.width > 0 && input_area.height > 0;
        let lists = ShownLists {
            slash: is_focused && show_slash && has_input,
            mention: is_focused && show_mention && has_input,
            history: is_focused && composer_focused && has_input,
        };
        fade_lists(
            f,
            chat,
            pane_render,
            (frame, area, input_area),
            thinking_wave_phase,
            lists,
        );
        fade_overlays(f, chat, pane_render, (frame, area, is_focused), sessions);
        return;
    }

    let PaneRegions {
        chat_area,
        confirmation_area,
        input_area,
        show_slash,
        show_mention,
    } = pane_regions(chat, pane_render, area, is_focused, composer_focused);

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

    // The busy row, then the queued strip, sit at the transcript's foot,
    // right above the composer.
    let busy_height = u16::from(chat.is_working());
    let queue_height = queue::queue_strip_height(chat);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(busy_height),
            Constraint::Length(queue_height),
        ])
        .split(transcript_outer_area);
    let transcript_track_area = parts[0];
    let status_area = (busy_height > 0).then_some(parts[1]);
    let queue_area = (queue_height > 0).then_some(parts[2]);
    let shown = agent_tabs::viewed_agent(chat, agents);
    pane_render.show_transcript_of(shown.map(|node| node.id.as_str()));
    let notice_area = match (shown, chat.viewed_agent.as_mut()) {
        // The agent shows as the chat does, in a transcript of its own
        // between its head and the steering hint.
        (Some(node), Some(view)) => {
            let track = agent_tabs::render_agent_frame(f, transcript_track_area, node);
            view.sync(node);
            pane_render.agent_view_area = Some(track);
            draw_transcript(
                f,
                &mut view.transcript,
                pane_render,
                TranscriptArea {
                    track,
                    thinking_wave_phase,
                    avail,
                    width,
                    turn_motions: false,
                },
            )
        }
        _ => draw_transcript(
            f,
            chat,
            pane_render,
            TranscriptArea {
                track: transcript_track_area,
                thinking_wave_phase,
                avail,
                width,
                turn_motions: true,
            },
        ),
    };

    fade_layer(
        f,
        &mut pane_render.fades.busy,
        frame,
        status_area,
        true,
        |f| {
            if let Some(status_rect) = status_area {
                render_busy_status(f, chat, thinking_wave_phase, status_rect);
            }
        },
    );

    fade_layer(
        f,
        &mut pane_render.fades.queue,
        frame,
        queue_area,
        true,
        |f| {
            if let Some(queue_area) = queue_area {
                queue::render_queue_strip(f, chat, queue_area);
            }
        },
    );

    let has_notices = !chat.notifications.is_empty() || chat.side_panel.is_some();
    fade_layer(
        f,
        &mut pane_render.fades.notices,
        frame,
        has_notices.then_some(notice_area),
        true,
        |f| {
            render_notification_pane(f, &chat.notifications, notice_area);
            render_side_panel(f, chat.side_panel.as_ref(), notice_area);
        },
    );

    // WHY after the toasts: one long enough to reach the transcript's foot
    // must not hide a button a click there still finds. The `/btw` panel,
    // transcript mode (`G` goes to the end), and an overlay leave it out.
    let jump_area = pane_render.jump_latest_area.filter(|_| {
        chat.side_panel.is_none()
            && pane_render.transcript_mode.is_none()
            && !overlay_open(chat, is_focused)
    });
    pane_render.jump_latest_area = jump_area;
    let jump_hovered = pane_render
        .hovered_position
        .zip(jump_area)
        .is_some_and(|(position, area)| area.contains(position));
    fade_layer(
        f,
        &mut pane_render.fades.jump,
        frame,
        jump_area,
        true,
        |f| {
            if let Some(area) = jump_area {
                jump_latest::render_jump_button(f, area, jump_hovered);
            }
        },
    );

    let prompt_motion = PromptMotion {
        intro: pane_render.motion.prompt_intro,
        slide: pane_render.motion.choice_slide,
    };
    // WHY no fade in: the prompt's own intro fades it in.
    fade_layer(
        f,
        &mut pane_render.fades.prompt,
        frame,
        confirmation_area,
        false,
        |f| {
            if let Some(confirmation_area) = confirmation_area {
                render_confirmation_pane(f, chat, confirmation_area, prompt_motion);
            }
        },
    );

    let bar_motion = BarMotion {
        intro: pane_render.motion.bar_intro,
        no_match: pane_render.motion.no_match,
        phase: thinking_wave_phase,
    };
    let bar_shown = pane_render
        .search
        .as_ref()
        .is_some_and(|search| !search.parked)
        || pane_render.transcript_mode.is_some();
    if !bar_shown {
        render_input_with_focus(f, chat, thinking_wave_phase, input_area, composer_focused);
        agent_tabs::render_agent_tabs(
            f,
            chat,
            agents,
            pane_render,
            input_area,
            thinking_wave_phase,
        );
    }
    // WHY after the composer: a closing bar fades into the composer that
    // takes its place; its own intro fades it in.
    let mut bar = std::mem::take(&mut pane_render.fades.bar);
    fade_layer(
        f,
        &mut bar,
        frame,
        bar_shown.then_some(input_area),
        false,
        |f| {
            if let Some(search) = pane_render.search.as_ref().filter(|search| !search.parked) {
                render_search_bar(f, search, input_area, composer_focused, bar_motion);
            } else if let Some(mode) = pane_render.transcript_mode {
                render_transcript_mode_bar(
                    f,
                    mode,
                    pane_render.search.as_ref(),
                    input_area,
                    composer_focused,
                    bar_motion,
                );
            }
        },
    );
    pane_render.fades.bar = bar;

    let lists = ShownLists {
        slash: !bar_shown && show_slash,
        mention: !bar_shown && show_mention,
        history: !bar_shown && is_focused && composer_focused,
    };
    fade_lists(
        f,
        chat,
        pane_render,
        (frame, area, input_area),
        thinking_wave_phase,
        lists,
    );
    fade_overlays(f, chat, pane_render, (frame, area, is_focused), sessions);
}

/// Which lists over the composer may draw this frame.
#[derive(Clone, Copy)]
struct ShownLists {
    slash: bool,
    mention: bool,
    /// The `Ctrl+R` list, which draws only while a history search is open.
    history: bool,
}

/// Draw the lists over the composer, fading as they open and close.
fn fade_lists(
    f: &mut Frame,
    chat: &ChatModel,
    pane_render: &mut ChatPaneRenderState,
    (frame, area, input_area): (u64, Rect, Rect),
    thinking_wave_phase: f64,
    lists: ShownLists,
) {
    let history = lists.history && chat.history_search.is_some();
    let open = lists.slash || lists.mention || history;
    fade_layer(
        f,
        &mut pane_render.fades.lists,
        frame,
        open.then_some(area),
        true,
        |f| {
            if lists.slash {
                render_slash_pane(f, chat, thinking_wave_phase, input_area);
            }
            if lists.mention {
                render_mention_pane(f, chat, thinking_wave_phase, input_area);
            }
            if history {
                render_history_search_pane(f, chat, input_area);
            }
        },
    );
}

/// Draw the focused pane's overlays (help, about, the pickers), fading as
/// they open and close.
fn fade_overlays(
    f: &mut Frame,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    (frame, area, is_focused): (u64, Rect, bool),
    sessions: &SessionCatalogView,
) {
    let open = overlay_open(chat, is_focused);
    let mut overlays = std::mem::take(&mut pane_render.fades.overlays);
    fade_layer(f, &mut overlays, frame, open.then_some(area), true, |f| {
        render_chat_overlays(f, chat, pane_render, sessions, area);
    });
    pane_render.fades.overlays = overlays;
}

/// Whether help, About, or a picker covers the focused pane.
fn overlay_open(chat: &ChatModel, is_focused: bool) -> bool {
    is_focused
        && (chat.show_help
            || chat.show_about
            || chat.show_agent_picker
            || chat.model_picker.is_some()
            || chat.login_pane.is_some()
            || chat.show_theme_picker
            || chat.show_session_picker)
}

/// Where a chat pane's transcript goes, and how wide its entries are laid
/// out.
struct TranscriptArea {
    /// The rows the transcript and its scrollbar share.
    track: Rect,
    thinking_wave_phase: f64,
    /// Columns entries wrap at.
    avail: usize,
    /// The pane's width, which keys the entries' layout.
    width: u16,
    /// Whether the turn's motions play here: on the chat's own transcript,
    /// not on an agent's, whose entries they do not index.
    turn_motions: bool,
}

/// Lays out and draws the transcript with its sticky prompt header and
/// scrollbar, records where they landed, and returns the rows its entries
/// took.
fn draw_transcript(
    f: &mut Frame,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    input: TranscriptArea,
) -> Rect {
    let TranscriptArea {
        track: transcript_track_area,
        thinking_wave_phase,
        avail,
        width,
        turn_motions,
    } = input;
    let track_lines = transcript_track_area.height as usize;

    let TranscriptLayout {
        starts,
        scroll: scroll_pos,
        max_scroll,
        pinned,
    } = lay_out_transcript(
        chat,
        pane_render,
        thinking_wave_phase,
        avail,
        width,
        track_lines,
        turn_motions,
    );
    let in_view = transcript::entries_in(&starts, scroll_pos..scroll_pos + track_lines);

    let detail_toggle_lines = detail_toggle_rows(chat, pane_render, in_view, &starts);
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
    pane_render.scrollbar_thumb = ScrollbarThumb::default();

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

    if let Some(line) = &sticky_line {
        let hovered = pane_render
            .hovered_position
            .zip(sticky_area)
            .is_some_and(|(position, area)| area.contains(position));
        paint_sticky_header(f, line, hovered, content_area);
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
            match_pulse: pane_render.motion.match_pulse,
            copy_flash: pane_render.motion.copy_flash,
            turn: if turn_motions {
                TurnMarks {
                    landings: &pane_render.motion.landings,
                    turn_settle: pane_render.motion.turn_settle,
                    fold: pane_render.motion.thought_fold.as_ref(),
                    arrivals: &pane_render.motion.arrivals,
                }
            } else {
                TurnMarks::default()
            },
        },
    );
    pane_render.transcript = crate::app::TranscriptGeometry {
        area: transcript_content_area,
        scroll: scroll_pos,
        entry_starts: starts,
        avail,
        width,
    };
    pane_render.jump_latest_area =
        jump_latest::button_area(transcript_content_area, scroll_pos < max_scroll);

    if has_scrollbar {
        pane_render.scrollbar_thumb = render_scrollbar(
            f,
            scrollbar_area,
            transcript_content_area.height as usize,
            max_scroll,
            scroll_pos,
        );
    }
    transcript_content_area
}

/// Where a chat pane's transcript, confirmation, and composer go, and which
/// composer popups show.
struct PaneRegions {
    chat_area: Rect,
    confirmation_area: Option<Rect>,
    input_area: Rect,
    show_slash: bool,
    show_mention: bool,
}

/// Split `area` into the transcript, the confirmation pane when one asks,
/// and the composer sized to its wrapped draft.
fn pane_regions(
    chat: &ChatModel,
    pane_render: &mut ChatPaneRenderState,
    area: Rect,
    is_focused: bool,
    composer_focused: bool,
) -> PaneRegions {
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
    PaneRegions {
        chat_area,
        confirmation_area,
        input_area,
        show_slash,
        show_mention,
    }
}

/// Transcript rows in view that toggle their entry, as `(entry, row)`.
fn detail_toggle_rows(
    chat: &ChatModel,
    pane_render: &ChatPaneRenderState,
    in_view: std::ops::Range<usize>,
    starts: &[usize],
) -> Vec<(usize, usize)> {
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
    detail_toggle_lines
}

/// Paint the pinned prompt on the content area's top row. The prompt is
/// clickable, so a hover lifts its background a shade to read as a hoverable
/// row without the noise of an underline.
fn paint_sticky_header(f: &mut Frame, line: &Line<'static>, hovered: bool, content_area: Rect) {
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

/// The busy row under the transcript: how to interrupt, and how long the
/// turn has run; or that the conversation is being compacted, and for how
/// long.
fn render_busy_status(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    status_rect: Rect,
) {
    if let Some(elapsed) = chat.compacting_for() {
        // WHY no way to interrupt: Esc stops a turn, and the daemon would go
        // on with a compaction this window had given up.
        let width = COMPACTING.chars().count();
        let elapsed = ChatModel::format_elapsed_short(elapsed);
        let pad = (status_rect.width as usize).saturating_sub(width + elapsed.len() + 1);
        let mut spans = shimmer::thinking_wave_spans(COMPACTING, thinking_wave_phase, 0, width);
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled(elapsed, Style::default().fg(theme().muted)));
        f.render_widget(Paragraph::new(Line::from(spans)), status_rect);
        return;
    }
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

/// Draws the scrollbar track and thumb for a `viewport_rows`-row view at
/// `scroll`, and returns where the thumb landed, so a press can tell the
/// thumb from the track and a drag can hold its place.
fn render_scrollbar(
    f: &mut Frame,
    scrollbar_area: Rect,
    viewport_rows: usize,
    max_scroll: usize,
    scroll: usize,
) -> ScrollbarThumb {
    let track_rows = scrollbar_area.height as usize;
    let thumb = scrollbar_thumb_geometry(viewport_rows, max_scroll, track_rows, scroll);
    let halves = thumb.top as usize..(thumb.top + thumb.len) as usize;
    let thumb_style = Style::default()
        .fg(theme().accent)
        .add_modifier(Modifier::BOLD);
    let scroll_lines: Vec<Line> = (0..track_rows)
        .map(|row| {
            let span = match (halves.contains(&(2 * row)), halves.contains(&(2 * row + 1))) {
                (true, true) => Span::styled("█", thumb_style),
                // WHY a half block: the thumb ends or starts inside this row,
                // and the row's other half shows the track.
                (true, false) => Span::styled("▀", thumb_style.bg(theme().border)),
                (false, true) => Span::styled("▄", thumb_style.bg(theme().border)),
                (false, false) => Span::styled("█", Style::default().fg(theme().border)),
            };
            Line::from(span)
        })
        .collect();
    f.render_widget(Paragraph::new(Text::from(scroll_lines)), scrollbar_area);
    thumb
}

/// The thumb a frame drew in `track`'s column, in half rows from the
/// track's top: its accent cells, a half block counting for its half.
/// Empty when none is drawn.
#[cfg(test)]
pub(crate) fn drawn_scrollbar_thumb(
    buffer: &ratatui::buffer::Buffer,
    track: Rect,
) -> ScrollbarThumb {
    let halves: Vec<u32> = (track.top()..track.bottom())
        .filter(|&y| buffer[(track.x, y)].fg == theme().accent)
        .flat_map(|y| {
            let upper = 2 * u32::from(y - track.y);
            match buffer[(track.x, y)].symbol() {
                "▀" => vec![upper],
                "▄" => vec![upper + 1],
                _ => vec![upper, upper + 1],
            }
        })
        .collect();
    match (halves.first(), halves.last()) {
        (Some(&top), Some(&last)) => ScrollbarThumb {
            top,
            len: last + 1 - top,
        },
        _ => ScrollbarThumb::default(),
    }
}

fn render_new_session_page(
    f: &mut Frame,
    area: Rect,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    thinking_wave_phase: f64,
    focused: bool,
    setup_hint: Option<&str>,
) -> Rect {
    use ratatui::widgets::Wrap;

    let input_width = new_session::input_width(area);
    let input_height = new_session_input_height(&chat.input, input_width, area.height);
    let layout = new_session::layout(area, input_height);
    pane_render.input_width = layout.input_area.width.saturating_sub(2).max(1) as usize;
    pane_render.scrollbar_area = Rect::default();
    pane_render.scrollbar_thumb = ScrollbarThumb::default();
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

    // WHY in place of the tips: until a model is set up no tip can be
    // followed, and the line says what to do first (I-088 S2); a model
    // picked in this chat answers its turns, so the line goes.
    let setup_hint = setup_hint.filter(|_| chat.model_choice.model.is_none());
    if let Some(tips_area) = layout.tips_area {
        let lines = match setup_hint {
            Some(hint) => vec![Line::from(Span::styled(
                hint.to_string(),
                Style::default().fg(theme().warn),
            ))],
            None => {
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
                lines
            }
        };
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

    layout.input_area
}

#[cfg(test)]
mod fade_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turn_motion_tests;
