//! The workspace tab bar: one tab per session, grouped by split, with hit
//! areas for clicks and the close button a hovered idle tab shows.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::Paragraph,
};

use std::collections::HashMap;

use crate::app::{ChatPaneRenderState, ChatWorkspaceRenderState, HitArea, SessionCatalogView};
use crate::model::chat::{ChatTabId, ChatWorkspace, TurnMark};
use crate::theme::*;

use super::motion::fade;

/// What moves on the tab bar: the approval mark breathing, and the mark of
/// a turn that ended out of sight landing.
#[derive(Clone, Copy, Default)]
pub(super) struct TabBarMotion<'a> {
    /// The busy shimmer's phase, which the approval mark breathes on.
    pub(super) phase: f64,
    /// Each tab's pane, whose motions hold its mark's landing.
    pub(super) panes: Option<&'a HashMap<ChatTabId, ChatPaneRenderState>>,
}

use crate::markdown::{ellipsize_title, str_display_width};

pub(super) fn render_tab_bar(
    f: &mut Frame,
    area: Rect,
    workspace: &ChatWorkspace,
    workspace_render: &mut ChatWorkspaceRenderState,
    sessions: &SessionCatalogView,
    motion: TabBarMotion<'_>,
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
                    motion,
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
    motion: TabBarMotion<'a>,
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
        motion,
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
    // WHY: a turn that ended while its tab was out of sight is easy to miss
    // among idle tabs; its mark stays until the tab is shown.
    let unseen = tab
        .chat
        .unseen_turn
        .filter(|_| !workspace.is_tab_visible(tab.id));
    let status = if pending_confirmation {
        Some(" ?".to_string())
    } else if tab.chat.agent_busy {
        tab.chat
            .thinking_anim
            .as_ref()
            .map(|anim| format!(" {}", anim.current()))
    } else if unseen.is_some() {
        Some(" ●".to_string())
    } else {
        None
    };
    let number = format!(" {}", index + 1);
    let mut label = format!(" {}", ellipsize_title(title, 18));
    if !tab.chat.input.is_empty() {
        label.push_str(" D");
    }
    label.push(' ');

    let width = str_display_width(&number)
        .saturating_add(status.as_deref().map_or(0, str_display_width))
        .saturating_add(str_display_width(&label)) as u16;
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
                .fg(approval_mark_color(motion.phase, bg))
                .bg(bg)
                .add_modifier(Modifier::BOLD)
        } else if let Some(mark) = unseen.filter(|_| !tab.chat.agent_busy) {
            let pop = motion
                .panes
                .and_then(|panes| panes.get(&tab.id))
                .and_then(|pane| pane.motion.mark_pop);
            Style::default()
                .fg(unseen_mark_color(mark, pop))
                .bg(bg)
                .add_modifier(Modifier::BOLD)
        } else {
            style
        };
        spans.push(Span::styled(status, status_style));
    }
    spans.push(Span::styled(label, style));
}

/// The approval mark's colour: the warning colour breathing toward its
/// tab's background and back once every shimmer sweep, two seconds.
///
/// WHY not `SLOW_BLINK`: many terminals ignore it and others cut the mark
/// on and off; a breath reads the same everywhere and never disappears. A
/// palette colour cannot blend and stays steady.
fn approval_mark_color(phase: f64, bg: ratatui::style::Color) -> ratatui::style::Color {
    let breath = 0.5 - 0.5 * phase.cos();
    let faint = match (theme().warn, bg) {
        (warn @ ratatui::style::Color::Rgb(..), bg @ ratatui::style::Color::Rgb(..)) => {
            mix_colors(warn, bg, 55)
        }
        _ => theme().warn,
    };
    fade(theme().warn, faint, breath)
}

/// The colour of a turn's mark: success for a completed turn, the error
/// colour for a failed or interrupted one, landing from the text colour.
fn unseen_mark_color(mark: TurnMark, pop: Option<crate::app::Motion>) -> ratatui::style::Color {
    let color = match mark {
        TurnMark::Completed => theme().success,
        TurnMark::Failed => theme().error,
    };
    pop.map_or(color, |pop| fade(theme().text, color, pop.eased()))
}

pub(super) fn tab_bar_tab_ids(workspace: &ChatWorkspace) -> Vec<ChatTabId> {
    workspace.session_tab_ids()
}

fn tab_bar_tab_groups(workspace: &ChatWorkspace) -> Vec<Vec<ChatTabId>> {
    workspace.session_tab_groups()
}

pub(super) fn render_collapsed_split_badge(f: &mut Frame, area: Rect) {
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
