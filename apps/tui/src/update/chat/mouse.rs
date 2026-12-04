//! Mouse input on the chat screen: clicks, drags, and the wheel over tabs
//! and panes (region separators and focus go to `regions`, text selection to
//! `selection`), and the hover targets that decide whether a pointer move
//! needs a new frame.

use crate::app::App;

use super::{regions, selection};

/// Everything a resting pointer changes on the chat screen, read from the
/// last frame's geometry: the hovered tab (and its close button), the
/// hovered or held region separator, and per pane the hovered toggle row,
/// pinned prompt, version label, and copy button.
///
/// WHY: terminals report every pointer move once mouse capture is on, and
/// each report drew a whole frame. A move that leaves these unchanged draws
/// nothing new, so it needs no frame. Add a field here with any new hover
/// look, or it will lag one frame behind the pointer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HoverTargets {
    tab: Option<crate::model::chat::ChatTabId>,
    separator: Option<crate::model::chat::RegionSeparator>,
    dragging: Option<crate::model::chat::RegionSeparator>,
    panes: Vec<(crate::model::chat::ChatTabId, PaneHover)>,
}

#[derive(Debug, PartialEq, Eq)]
struct PaneHover {
    toggle: Option<ratatui::layout::Rect>,
    sticky: bool,
    version: bool,
    copy: Option<(usize, u16)>,
}

pub(crate) fn hover_targets(app: &App) -> HoverTargets {
    let workspace = &app.render.chat_workspace;
    let mut panes: Vec<(crate::model::chat::ChatTabId, PaneHover)> = app
        .render
        .chat_panes
        .iter()
        .map(|(tab_id, pane)| {
            let at = |area: Option<ratatui::layout::Rect>| {
                pane.hovered_position
                    .zip(area)
                    .is_some_and(|(position, area)| area.contains(position))
            };
            let hover = PaneHover {
                toggle: pane.hovered_position.and_then(|position| {
                    pane.detail_toggle_areas
                        .iter()
                        .find(|hit| hit.area.contains(position))
                        .map(|hit| hit.area)
                }),
                sticky: at(pane.sticky_user_msg_area),
                version: at(pane.version_area),
                copy: pane
                    .hovered_position
                    .and_then(|position| crate::view::chat::copy_button_hit(pane, position)),
            };
            (*tab_id, hover)
        })
        .collect();
    panes.sort_by_key(|(tab_id, _)| *tab_id);
    HoverTargets {
        tab: workspace.hovered_tab,
        separator: workspace.hovered_separator,
        dragging: workspace.dragging_separator,
        panes,
    }
}

pub fn on_mouse(app: &mut App, ev: &crossterm::event::MouseEvent) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
    use ratatui::layout::Rect;

    if app.overlay.preferences_open {
        return;
    }

    let pos = ratatui::layout::Position::new(ev.column, ev.row);

    // A held selection follows the pointer anywhere, even off its pane.
    if matches!(
        ev.kind,
        MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
    ) && let Some(tab_id) = selection::dragging_tab(app)
    {
        selection::on_drag_or_release(app, tab_id, ev);
        return;
    }

    // A scrollbar drag keeps hold of its pane until release, so the pointer
    // may leave the one-column track sideways.
    let scrollbar_drag = app
        .render
        .chat_panes
        .iter()
        .find_map(|(tab_id, render)| render.scrollbar_dragging.then_some(*tab_id));
    if matches!(ev.kind, MouseEventKind::Down(_))
        || matches!(ev.kind, MouseEventKind::Up(MouseButton::Left))
    {
        for render in app.render.chat_panes.values_mut() {
            render.scrollbar_dragging = false;
        }
    }
    if let Some(tab_id) = scrollbar_drag {
        match ev.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                scroll_to_scrollbar_row(app, tab_id, ev.row);
                return;
            }
            MouseEventKind::Up(MouseButton::Left) => return,
            _ => {}
        }
    }

    if regions::on_mouse(app, ev) {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Moved) {
        app.render.chat_workspace.hovered_tab = app.render.chat_workspace.tab_at(pos);
        for render in app.render.chat_panes.values_mut() {
            render.hovered_position = Some(pos);
        }
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left)) {
        let close_tab_id = app
            .chat_workspace()
            .and_then(|workspace| app.render.chat_workspace.close_tab_at(workspace, pos));
        if let Some(tab_id) = close_tab_id {
            app.focus_chat_tab(tab_id);
            app.close_focused_chat_tab();
            return;
        }

        let tab_id = app.render.chat_workspace.tab_at(pos);
        if let Some(tab_id) = tab_id {
            if ev.modifiers.contains(KeyModifiers::CONTROL) {
                app.split_chat_tab(tab_id);
            } else if app
                .chat_workspace()
                .is_some_and(|workspace| workspace.is_tab_visible(tab_id))
            {
                app.focus_chat_pane(tab_id);
            } else {
                app.focus_chat_tab(tab_id);
            }
            return;
        }
    }

    let pane_id = app.render.chat_workspace.pane_at(pos);

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && let Some(tab_id) = pane_id
    {
        app.focus_chat_pane(tab_id);
    }

    let focused_tab_id = app
        .chat_workspace()
        .map(|workspace| workspace.focused_tab_id());
    let help_contains = focused_tab_id
        .and_then(|tab_id| app.render.chat_panes.get(&tab_id))
        .is_some_and(|render| render.help_area.contains(pos));
    if let Some(chat) = app.chat_model_mut()
        && matches!(ev.kind, MouseEventKind::Down(_))
        && chat.show_help
        && help_contains
    {
        chat.show_help = false;
        return;
    }

    // Any click closes the About pane, like the help hint says.
    if let Some(chat) = app.chat_model_mut()
        && matches!(ev.kind, MouseEventKind::Down(_))
        && chat.show_about
    {
        chat.show_about = false;
        return;
    }

    let on_version = focused_tab_id
        .and_then(|tab_id| app.render.chat_panes.get(&tab_id))
        .and_then(|render| render.version_area)
        .is_some_and(|area| area.contains(pos));
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && on_version
        && let Some(chat) = app.chat_model_mut()
    {
        chat.show_about = true;
        chat.show_help = false;
        chat.show_session_picker = false;
        chat.show_agent_picker = false;
        chat.model_picker = None;
        chat.login_pane = None;
        chat.show_theme_picker = false;
        chat.theme_picker_items.clear();
        return;
    }

    let target_tab = match ev.kind {
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => pane_id,
        MouseEventKind::Down(_) | MouseEventKind::Drag(_) => app
            .render
            .chat_panes
            .iter()
            .find_map(|(tab_id, render)| render.scrollbar_area.contains(pos).then_some(*tab_id))
            .or(pane_id),
        _ => pane_id,
    };

    let Some(target_tab) = target_tab else {
        return;
    };
    let (detail_entry, scrollbar_area) = app
        .render
        .chat_panes
        .get(&target_tab)
        .map(|render| {
            (
                render
                    .detail_toggle_areas
                    .iter()
                    .find(|hit| hit.area.contains(pos))
                    .map(|hit| hit.entry_idx),
                render.scrollbar_area,
            )
        })
        .unwrap_or((None, Rect::default()));
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && let Some(entry_idx) = detail_entry
    {
        let toggled = app
            .chat_workspace_mut()
            .and_then(|workspace| workspace.tab_mut(target_tab))
            .is_some_and(|tab| tab.chat.toggle_details(entry_idx));
        if toggled {
            app.render
                .chat_panes
                .entry(target_tab)
                .or_default()
                .pending_detail_viewport_adjustment = Some(entry_idx);
        }
        return;
    }

    // WHY: Clicking the sticky user-message header scrolls back to the prompt
    // so the full message (and the assistant reply below it) is in view.
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left)) {
        let sticky_target = app.render.chat_panes.get(&target_tab).and_then(|r| {
            match (r.sticky_user_msg_area, r.sticky_user_msg_scroll_target) {
                (Some(area), Some(target)) if area.contains(pos) => Some(target),
                _ => None,
            }
        });
        if let Some(scroll_target) = sticky_target {
            if let Some(chat) = app
                .chat_workspace_mut()
                .and_then(|workspace| workspace.tab_mut(target_tab))
                .map(|tab| &mut tab.chat)
            {
                chat.scroll = scroll_target;
                chat.auto_scroll = false;
            }
            return;
        }
    }

    // A code block's copy button answers a click in every mouse mode that
    // takes clicks.
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && selection::on_copy_button(app, target_tab, ev)
    {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && app.render.mouse.mode == crate::app::MouseMode::Full
        && !scrollbar_area.contains(pos)
        && selection::on_press(app, target_tab, ev)
    {
        return;
    }

    if matches!(ev.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_))
        && scrollbar_area.contains(pos)
        && scroll_to_scrollbar_row(app, target_tab, ev.row)
    {
        if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(render) = app.render.chat_panes.get_mut(&target_tab)
        {
            render.scrollbar_dragging = true;
        }
        return;
    }

    let Some(chat) = app
        .chat_workspace_mut()
        .and_then(|workspace| workspace.tab_mut(target_tab))
        .map(|tab| &mut tab.chat)
    else {
        return;
    };

    match ev.kind {
        MouseEventKind::ScrollUp => chat.scroll_up(),
        MouseEventKind::ScrollDown => chat.scroll_down(),
        _ => {}
    }
}

/// Scrolls `tab` to where screen `row` falls on its scrollbar track, clamped
/// to the track's ends. False when the pane has nothing to scroll.
fn scroll_to_scrollbar_row(app: &mut App, tab: crate::model::chat::ChatTabId, row: u16) -> bool {
    let track = app
        .render
        .chat_panes
        .get(&tab)
        .map(|render| render.scrollbar_area)
        .unwrap_or_default();
    let Some(chat) = app
        .chat_workspace_mut()
        .and_then(|workspace| workspace.tab_mut(tab))
        .map(|tab| &mut tab.chat)
    else {
        return false;
    };
    if chat.max_scroll == 0 || track.height == 0 {
        return false;
    }
    let row = row.saturating_sub(track.y) as usize;
    let track_end = track.height as usize - 1;
    // A one-row track has nowhere to travel and pins to the bottom.
    let new_scroll = row
        .min(track_end)
        .saturating_mul(chat.max_scroll)
        .checked_div(track_end)
        .unwrap_or(chat.max_scroll);
    chat.scroll = new_scroll.min(chat.max_scroll);
    chat.auto_scroll = chat.scroll >= chat.max_scroll;
    true
}
