//! Mouse input on the chat screen: clicks, drags, and the wheel over tabs
//! and panes (region separators and focus go to `regions`, text selection to
//! `selection`), and the hover targets that decide whether a pointer move
//! needs a new frame.

use crate::app::App;

use super::{regions, selection};

/// Everything a resting pointer changes on the chat screen, read from the
/// last frame's geometry: the hovered tab (and its close button), the
/// hovered or held region separator, and per pane the hovered toggle row,
/// pinned prompt, version label, copy button, and agent tab.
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
    jump: bool,
    version: bool,
    copy: Option<(usize, u16)>,
    agent_tab: Option<ratatui::layout::Rect>,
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
                jump: at(pane.jump_latest_area),
                version: at(pane.version_area),
                copy: pane
                    .hovered_position
                    .and_then(|position| crate::view::chat::copy_button_hit(pane, position)),
                agent_tab: pane.hovered_position.and_then(|position| {
                    pane.agent_tabs
                        .iter()
                        .find(|hit| hit.area.contains(position))
                        .map(|hit| hit.area)
                }),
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
        .find_map(|(tab_id, render)| render.scrollbar_grab.map(|grab| (*tab_id, grab)));
    if matches!(ev.kind, MouseEventKind::Down(_))
        || matches!(ev.kind, MouseEventKind::Up(MouseButton::Left))
    {
        for render in app.render.chat_panes.values_mut() {
            render.scrollbar_grab = None;
        }
    }
    if let Some((tab_id, grab)) = scrollbar_drag {
        match ev.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                drag_scrollbar(app, tab_id, ev.row, grab);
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

    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
        && let Some((tab_id, agent)) = agent_tab_at(app, pos)
    {
        let effects = select_agent_tab(app, tab_id, agent.as_deref());
        crate::update::reducer::run_effects(app, effects);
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

    // WHY before the fold rows and copy buttons: the button is drawn over
    // the transcript's bottom row, so a press on it means the button.
    let on_jump = app
        .render
        .chat_panes
        .get(&target_tab)
        .and_then(|render| render.jump_latest_area)
        .is_some_and(|area| area.contains(pos));
    if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left)) && on_jump {
        if let Some(chat) = super::shown_transcript_mut(app, target_tab) {
            chat.jump_to_latest();
        }
        return;
    }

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
        let toggled = super::shown_transcript_mut(app, target_tab)
            .is_some_and(|chat| chat.toggle_details(entry_idx));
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
            if let Some(chat) = super::shown_transcript_mut(app, target_tab) {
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
        && let Some(grab) = press_scrollbar(app, target_tab, ev.row)
    {
        if matches!(ev.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(render) = app.render.chat_panes.get_mut(&target_tab)
        {
            render.scrollbar_grab = Some(grab);
        }
        return;
    }

    let Some(chat) = super::shown_transcript_mut(app, target_tab) else {
        return;
    };
    match ev.kind {
        MouseEventKind::ScrollUp => chat.scroll_up(),
        MouseEventKind::ScrollDown => chat.scroll_down(),
        _ => {}
    }
}

/// The pane and agent of the agent tab the last frame drew at `pos`; the
/// agent is `None` for the chat's own tab.
fn agent_tab_at(
    app: &App,
    pos: ratatui::layout::Position,
) -> Option<(crate::model::chat::ChatTabId, Option<String>)> {
    app.render.chat_panes.iter().find_map(|(tab_id, render)| {
        render
            .agent_tabs
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| (*tab_id, hit.agent.clone()))
    })
}

/// Shows `agent` in chat tab `tab`'s transcript place, or the chat for
/// `None`; for an agent whose history predates this TUI's graph, returns
/// the request for it, as opening its graph pane does.
fn select_agent_tab(
    app: &mut App,
    tab: crate::model::chat::ChatTabId,
    agent: Option<&str>,
) -> Vec<crate::update::reducer::Effect> {
    app.focus_chat_pane(tab);
    if let Some(chat) = app
        .chat_workspace_mut()
        .and_then(|workspace| workspace.tab_mut(tab))
        .map(|tab| &mut tab.chat)
    {
        chat.view_agent(agent);
    }
    agent.map_or_else(Vec::new, |agent| {
        crate::update::graph::load_history(app, agent)
    })
}

/// A press on `tab`'s scrollbar at screen `row`. On the thumb it holds the
/// place it landed on and moves nothing; on the track it centres the thumb
/// on the pointer. Returns the hold: how many half rows the pressed row's
/// top lies below the thumb's top, -1 when the thumb starts in its lower
/// half. `None` when the pane has nothing to scroll.
fn press_scrollbar(app: &mut App, tab: crate::model::chat::ChatTabId, row: u16) -> Option<i64> {
    let render = app.render.chat_panes.get(&tab)?;
    let (track, thumb) = (render.scrollbar_area, render.scrollbar_thumb);
    let agent_shown = super::agent_shown(app, tab);
    let scrollable = app
        .chat_workspace()
        .and_then(|workspace| workspace.tab(tab))
        .is_some_and(|tab| tab.chat.shown_transcript(agent_shown).max_scroll > 0);
    if !scrollable || track.height == 0 {
        return None;
    }
    // WHY half rows: the thumb can start or end halfway through a row, but
    // a terminal reports the pointer by whole rows.
    let pressed = 2 * i64::from(row.saturating_sub(track.y));
    let (top, len) = (i64::from(thumb.top), i64::from(thumb.len));
    if pressed + 1 >= top && pressed < top + len {
        // WHY nothing moves: the thumb stays where the hand caught it.
        return Some(pressed - top);
    }
    // Centred: the thumb's middle on the middle of the pressed row.
    let grab = len / 2 - 1;
    drag_scrollbar(app, tab, row, grab);
    Some(grab)
}

/// Scrolls `tab` so the thumb's top sits `grab` half rows above the top of
/// screen `row`, clamped to its track. WHY this inverse: the view puts the
/// thumb's top at `scroll × travel / max_scroll` half rows, rounded down,
/// so the smallest scroll that puts it at `top` is `top × max_scroll /
/// travel` rounded up. A drag that leaves the thumb in place keeps the
/// scroll, so the transcript does not creep under a still thumb. False when
/// the pane has nothing to scroll.
fn drag_scrollbar(app: &mut App, tab: crate::model::chat::ChatTabId, row: u16, grab: i64) -> bool {
    let Some(render) = app.render.chat_panes.get(&tab) else {
        return false;
    };
    let (track, thumb) = (render.scrollbar_area, render.scrollbar_thumb);
    let Some(chat) = super::shown_transcript_mut(app, tab) else {
        return false;
    };
    let travel = (2 * u32::from(track.height)).saturating_sub(thumb.len) as usize;
    if chat.max_scroll == 0 || travel == 0 {
        return false;
    }
    let pressed = 2 * i64::from(row.saturating_sub(track.y));
    // WHY the cast holds: clamped into the track's half rows.
    let top = (pressed - grab).clamp(0, travel as i64) as usize;
    let current = chat.scroll.min(chat.max_scroll) * travel / chat.max_scroll;
    if top != current {
        chat.scroll = (top * chat.max_scroll)
            .div_ceil(travel)
            .min(chat.max_scroll);
    }
    chat.auto_scroll = chat.scroll >= chat.max_scroll;
    true
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::buffer::Buffer;
    use ratatui::{Terminal, backend::TestBackend};

    use super::super::test_support::{test_app, test_root};
    use super::on_mouse;
    use koteli_protocol::TaskSummary;
    use koteli_shared::event::AgentMessageRole;
    use koteli_shared::id::{AgentId, TaskId};
    use ratatui::layout::Rect;

    use crate::app::{App, ScrollbarThumb};
    use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel, ChatTabId};
    use crate::update::reducer::Effect;
    use crate::view::chat::drawn_scrollbar_thumb;

    /// An 80x24 app whose pane holds one answer of `items` list rows, drawn
    /// once, scrolled to its end.
    fn scrolled_app(name: &str, items: usize) -> (App, ChatTabId, Terminal<TestBackend>, Buffer) {
        let mut app = test_app(&test_root(name));
        // WHY: the developer's own tui.toml must not change what a test sees.
        app.apply_tui_preferences(crate::app::TuiPreferences::default());
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        let chat = chat_mut(&mut app, tab);
        chat.entries = vec![ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: (0..items)
                .map(|item| format!("- item {item}"))
                .collect::<Vec<_>>()
                .join("\n"),
            action: None,
        }];
        chat.auto_scroll = true;
        chat.notifications.clear();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let buffer = draw(&mut terminal, &mut app);
        (app, tab, terminal, buffer)
    }

    fn chat_mut(app: &mut App, tab: ChatTabId) -> &mut ChatModel {
        &mut app.chat_workspace_mut().unwrap().tab_mut(tab).unwrap().chat
    }

    fn chat(app: &App, tab: ChatTabId) -> &ChatModel {
        &app.chat_workspace().unwrap().tab(tab).unwrap().chat
    }

    fn draw(terminal: &mut Terminal<TestBackend>, app: &mut App) -> Buffer {
        terminal
            .draw(|f| crate::view::draw(f, app))
            .unwrap()
            .buffer
            .clone()
    }

    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
        on_mouse(
            app,
            &MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
        );
    }

    /// The thumb as drawn, in half rows from the track's top.
    fn thumb(app: &App, tab: ChatTabId, buffer: &Buffer) -> ScrollbarThumb {
        let track = app.render.chat_panes[&tab].scrollbar_area;
        let thumb = drawn_scrollbar_thumb(buffer, track);
        assert!(thumb.len > 0, "no thumb drawn in {track:?}");
        thumb
    }

    /// How many half rows the top of screen `row` lies below the thumb's top.
    fn below_top(app: &App, tab: ChatTabId, row: u16, thumb: ScrollbarThumb) -> i64 {
        let track = app.render.chat_panes[&tab].scrollbar_area;
        2 * i64::from(row - track.y) - i64::from(thumb.top)
    }

    /// A row the thumb covers whole, one below the first it covers whole.
    fn inside(app: &App, tab: ChatTabId, thumb: ScrollbarThumb) -> u16 {
        let track = app.render.chat_panes[&tab].scrollbar_area;
        track.y + thumb.top.div_ceil(2) as u16 + 1
    }

    #[test]
    fn a_press_on_the_thumb_holds_it_and_the_drag_keeps_that_row_under_the_pointer() {
        let (mut app, tab, mut terminal, buffer) = scrolled_app("scrollbar-grab", 60);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        let at_rest = thumb(&app, tab, &buffer);
        assert!(
            at_rest.len >= 6 && at_rest.top >= 12,
            "a thumb to grab inside, with room above: {at_rest:?} in {track:?}"
        );
        let grab = inside(&app, tab, at_rest);
        let held = below_top(&app, tab, grab, at_rest);
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            grab,
        );
        let buffer = draw(&mut terminal, &mut app);
        assert_eq!(
            thumb(&app, tab, &buffer),
            at_rest,
            "the press moves nothing"
        );
        for step in 1..=5 {
            let pointer = grab - step;
            // Off the one-column track sideways, as a hand drags.
            mouse(
                &mut app,
                MouseEventKind::Drag(MouseButton::Left),
                track.x - 7,
                pointer,
            );
            let buffer = draw(&mut terminal, &mut app);
            let now = thumb(&app, tab, &buffer);
            assert_eq!(now.len, at_rest.len, "step {step}");
            assert_eq!(
                below_top(&app, tab, pointer, now),
                held,
                "step {step}: the grabbed spot stays under the pointer at {pointer}: {now:?}"
            );
        }
    }

    #[test]
    fn a_press_on_a_row_the_thumb_half_covers_holds_it_too() {
        let (mut app, tab, mut terminal, _) = scrolled_app("scrollbar-half", 60);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        chat_mut(&mut app, tab).auto_scroll = false;
        let max = chat(&app, tab).max_scroll;
        let (buffer, at) = (0..max)
            .find_map(|scroll| {
                chat_mut(&mut app, tab).scroll = scroll;
                let buffer = draw(&mut terminal, &mut app);
                let at = thumb(&app, tab, &buffer);
                (at.top % 2 == 1 && at.top >= 5).then_some((buffer, at))
            })
            .expect("a thumb that starts halfway through a row");
        let row = track.y + (at.top / 2) as u16;
        assert_eq!(buffer[(track.x, row)].symbol(), "▄", "{at:?}");
        let scroll = chat(&app, tab).scroll;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            row,
        );
        assert_eq!(chat(&app, tab).scroll, scroll, "the press moves nothing");
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            track.x,
            row - 1,
        );
        let buffer = draw(&mut terminal, &mut app);
        let now = thumb(&app, tab, &buffer);
        assert_eq!(
            now.top,
            at.top - 2,
            "a row up moves it a row: {now:?} from {at:?}"
        );
        assert_eq!(
            buffer[(track.x, row - 1)].symbol(),
            "▄",
            "its start stays under the pointer"
        );
    }

    #[test]
    fn a_hold_on_the_thumbs_row_keeps_the_transcript_still() {
        let (mut app, tab, mut terminal, buffer) = scrolled_app("scrollbar-still", 60);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        let len = thumb(&app, tab, &buffer).len as usize;
        let travel = 2 * usize::from(track.height) - len;
        let max = chat(&app, tab).max_scroll;
        // WHY this scroll: one of the several a thumb position stands for,
        // but not the first, so re-deriving it from the position would move
        // the text; and mid-track, where no track end hides a drift.
        let held = (max / 2..max)
            .find(|&scroll| (scroll * travel / max * max).div_ceil(travel) != scroll)
            .expect("a thumb position standing for several scrolls");
        let chat_state = chat_mut(&mut app, tab);
        chat_state.auto_scroll = false;
        chat_state.scroll = held;
        let buffer = draw(&mut terminal, &mut app);
        let grabbed = inside(&app, tab, thumb(&app, tab, &buffer));
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            grabbed,
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            track.x - 4,
            grabbed,
        );
        assert_eq!(chat(&app, tab).scroll, held, "a press and a sideways drag");
    }

    #[test]
    fn a_press_on_the_track_centres_the_thumb_on_the_pointer() {
        let (mut app, tab, mut terminal, buffer) = scrolled_app("scrollbar-track", 60);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        let at_rest = thumb(&app, tab, &buffer);
        let pointer = track.y + (at_rest.top / 2) as u16 - 3;
        let middle = 2 * u32::from(pointer - track.y) + 1;
        assert!(
            middle >= at_rest.len / 2,
            "room to centre: {at_rest:?} in {track:?}"
        );
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            pointer,
        );
        let buffer = draw(&mut terminal, &mut app);
        let now = thumb(&app, tab, &buffer);
        assert_eq!(
            now.top + now.len / 2,
            middle,
            "the thumb's middle on the middle of row {pointer}: {now:?}"
        );
        assert!(!chat(&app, tab).auto_scroll);
    }

    #[test]
    fn a_dragged_thumb_stops_at_the_track_ends_and_the_bottom_follows_new_output() {
        let (mut app, tab, mut terminal, buffer) = scrolled_app("scrollbar-ends", 60);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        let grab = inside(&app, tab, thumb(&app, tab, &buffer));
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            grab,
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            track.x,
            0,
        );
        let buffer = draw(&mut terminal, &mut app);
        assert_eq!(thumb(&app, tab, &buffer).top, 0);
        assert_eq!(chat(&app, tab).scroll, 0);
        assert!(!chat(&app, tab).auto_scroll);

        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            track.x,
            200,
        );
        let buffer = draw(&mut terminal, &mut app);
        let end = thumb(&app, tab, &buffer);
        assert_eq!(end.top + end.len, 2 * u32::from(track.height));
        let chat = chat(&app, tab);
        assert_eq!(chat.scroll, chat.max_scroll);
        assert!(chat.auto_scroll, "the bottom follows new output again");
    }

    /// Where the last frame drew the jump-to-latest button.
    fn jump_button(app: &App, tab: ChatTabId) -> Option<Rect> {
        app.render.chat_panes[&tab].jump_latest_area
    }

    fn press(app: &mut App, code: crossterm::event::KeyCode, modifiers: KeyModifiers) {
        crate::update::chat::on_key(app, &crossterm::event::KeyEvent::new(code, modifiers));
    }

    #[test]
    fn a_click_on_the_latest_button_goes_back_to_the_end_and_follows_again() {
        let (mut app, tab, mut terminal, _) = scrolled_app("jump-latest-click", 60);
        assert_eq!(jump_button(&app, tab), None, "at the end");
        let transcript = app.render.chat_panes[&tab].transcript.area;
        mouse(
            &mut app,
            MouseEventKind::ScrollUp,
            transcript.x + 2,
            transcript.y + 2,
        );
        draw(&mut terminal, &mut app);
        let button = jump_button(&app, tab).expect("scrolled back");
        let back = chat(&app, tab).scroll;
        assert!(back < chat(&app, tab).max_scroll);

        // The cell beside it is the transcript's.
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            button.x - 1,
            button.y,
        );
        assert_eq!(chat(&app, tab).scroll, back);
        assert!(!chat(&app, tab).auto_scroll);

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            button.right() - 1,
            button.y,
        );
        let state = chat(&app, tab);
        assert_eq!(state.scroll, state.max_scroll);
        assert!(state.auto_scroll, "the end follows new output again");
        draw(&mut terminal, &mut app);
        assert_eq!(jump_button(&app, tab), None, "the button goes");
    }

    #[test]
    fn ctrl_end_jumps_to_latest_and_a_plain_end_stays_in_the_composer() {
        use crossterm::event::KeyCode;

        let (mut app, tab, mut terminal, _) = scrolled_app("jump-latest-key", 60);
        chat_mut(&mut app, tab).input = "a draft".into();
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        draw(&mut terminal, &mut app);
        let back = chat(&app, tab).scroll;
        assert!(back < chat(&app, tab).max_scroll);

        press(&mut app, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(chat(&app, tab).scroll, back, "End is the draft's");
        assert_eq!(chat(&app, tab).cursor, "a draft".len());
        assert!(!chat(&app, tab).auto_scroll);

        press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        let state = chat(&app, tab);
        assert_eq!(state.scroll, state.max_scroll);
        assert!(state.auto_scroll);
        assert_eq!(state.input, "a draft", "the draft stays");
    }

    #[test]
    fn ctrl_end_jumps_to_latest_with_the_find_bar_open() {
        use crossterm::event::KeyCode;

        let (mut app, tab, mut terminal, _) = scrolled_app("jump-latest-find", 60);
        press(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        press(&mut app, KeyCode::Char('7'), KeyModifiers::NONE);
        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        draw(&mut terminal, &mut app);
        assert!(chat(&app, tab).scroll < chat(&app, tab).max_scroll);
        assert!(
            jump_button(&app, tab).is_some(),
            "the bar leaves the button"
        );

        press(&mut app, KeyCode::Home, KeyModifiers::NONE);
        press(&mut app, KeyCode::End, KeyModifiers::NONE);
        let search = app.render.chat_panes[&tab].search.as_ref().unwrap();
        assert_eq!(search.cursor, 1, "a plain End is the query's");
        assert!(chat(&app, tab).scroll < chat(&app, tab).max_scroll);

        press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        let state = chat(&app, tab);
        assert_eq!(state.scroll, state.max_scroll);
        assert!(state.auto_scroll);
        assert!(
            app.render.chat_panes[&tab].search.is_some(),
            "the bar stays open"
        );
    }

    /// An 80x24 app whose chat's session has one worker with `steps`
    /// thinking steps, drawn once.
    fn agent_app(name: &str, steps: usize) -> (App, ChatTabId, AgentId, Terminal<TestBackend>) {
        let (mut app, tab, mut terminal, _) = scrolled_app(name, 3);
        let session = uuid::Uuid::now_v7();
        chat_mut(&mut app, tab).bind_conversation(Some(session));
        let (task, worker) = (TaskId::new(), AgentId::new());
        let graph = &mut app.task.list.graph;
        graph.set_tasks(&[TaskSummary {
            id: format!("task-{task}"),
            description: "fix the parser".into(),
            state: "Running".into(),
            session: Some(session.to_string()),
            ..TaskSummary::default()
        }]);
        graph.add_node(worker, None, "code", &task.to_string());
        graph.add_message(worker, AgentMessageRole::Task, "task: fix the parser");
        for step in 0..steps {
            graph.add_thinking_step(worker, &format!("step {step}"));
        }
        draw(&mut terminal, &mut app);
        (app, tab, worker, terminal)
    }

    /// Where the last frame drew `agent`'s tab, or the chat's for `None`.
    fn tab_area(app: &App, tab: ChatTabId, agent: Option<AgentId>) -> Rect {
        let agent = agent.map(|agent| agent.to_string());
        app.render.chat_panes[&tab]
            .agent_tabs
            .iter()
            .find(|hit| hit.agent == agent)
            .expect("the tab is drawn")
            .area
    }

    fn viewed(app: &App, tab: ChatTabId) -> Option<String> {
        chat(app, tab)
            .viewed_agent
            .as_ref()
            .map(|view| view.id.clone())
    }

    #[test]
    fn clicking_an_agent_tab_shows_that_agent_and_the_chat_tab_returns() {
        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-click", 1);
        let agent_tab = tab_area(&app, tab, Some(worker));

        // The draft's row, right under the tab, is not the tab.
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            agent_tab.x,
            agent_tab.y + 1,
        );
        assert_eq!(viewed(&app, tab), None);

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            agent_tab.x,
            agent_tab.y,
        );
        assert_eq!(viewed(&app, tab), Some(worker.to_string()));

        draw(&mut terminal, &mut app);
        let chat_tab = tab_area(&app, tab, None);
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            chat_tab.right() - 1,
            chat_tab.y,
        );
        assert_eq!(viewed(&app, tab), None);
    }

    #[test]
    fn choosing_an_agent_known_only_from_a_snapshot_asks_for_its_history() {
        let (mut app, tab, worker, _) = agent_app("agent-tab-history", 1);
        let id = worker.to_string();
        // Its whole history arrived as live events: nothing to ask for.
        assert_eq!(
            super::select_agent_tab(&mut app, tab, Some(&id)),
            Vec::new()
        );

        let snapshot = app.task.list.graph.snapshot(5, true);
        app.task.list.graph = crate::model::graph::GraphData::from_snapshot(&snapshot);
        assert_eq!(
            super::select_agent_tab(&mut app, tab, Some(&id)),
            vec![Effect::LoadAgentHistory(worker)]
        );
        assert_eq!(super::select_agent_tab(&mut app, tab, None), Vec::new());
        assert_eq!(viewed(&app, tab), None);
    }

    #[test]
    fn the_wheel_over_an_agent_scrolls_its_transcript_and_leaves_the_chats_alone() {
        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-wheel", 30);
        chat_mut(&mut app, tab).view_agent(Some(&worker.to_string()));
        draw(&mut terminal, &mut app);
        let area = app.render.chat_panes[&tab]
            .agent_view_area
            .expect("the agent is drawn");
        let scroll = chat(&app, tab).scroll;
        let agent = |app: &App| {
            let transcript = &chat(app, tab).viewed_agent.as_ref().unwrap().transcript;
            (transcript.scroll, transcript.max_scroll)
        };
        let (bottom, max_scroll) = agent(&app);
        assert!(
            max_scroll > 0 && bottom == max_scroll,
            "{bottom} of {max_scroll}"
        );

        mouse(&mut app, MouseEventKind::ScrollUp, area.x + 1, area.y + 1);
        assert!(agent(&app).0 < bottom, "{:?}", agent(&app));
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");
        mouse(&mut app, MouseEventKind::ScrollDown, area.x + 1, area.y + 1);
        assert_eq!(agent(&app).0, bottom);
    }

    #[test]
    fn page_keys_scroll_a_shown_agent_and_leave_the_chats_alone() {
        use crossterm::event::{KeyCode, KeyEvent};

        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-pages", 60);
        chat_mut(&mut app, tab).view_agent(Some(&worker.to_string()));
        draw(&mut terminal, &mut app);
        let scroll = chat(&app, tab).scroll;
        let agent = |app: &App| {
            chat(app, tab)
                .viewed_agent
                .as_ref()
                .unwrap()
                .transcript
                .scroll
        };
        let bottom = agent(&app);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

        crate::update::chat::on_key(&mut app, &key(KeyCode::PageUp));
        assert!(agent(&app) < bottom, "{} of {bottom}", agent(&app));
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");
        crate::update::chat::on_key(&mut app, &key(KeyCode::PageDown));
        assert_eq!(agent(&app), bottom);
    }

    #[test]
    fn the_latest_button_and_ctrl_end_move_a_shown_agent_and_leave_the_chats_alone() {
        use crossterm::event::KeyCode;

        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-jump", 60);
        chat_mut(&mut app, tab).view_agent(Some(&worker.to_string()));
        draw(&mut terminal, &mut app);
        let scroll = chat(&app, tab).scroll;
        let agent = |app: &App| {
            let transcript = &chat(app, tab).viewed_agent.as_ref().unwrap().transcript;
            (
                transcript.scroll,
                transcript.max_scroll,
                transcript.auto_scroll,
            )
        };
        assert_eq!(jump_button(&app, tab), None, "the agent is at its end");

        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        draw(&mut terminal, &mut app);
        let button = jump_button(&app, tab).expect("the agent is scrolled back");
        let area = app.render.chat_panes[&tab].agent_view_area.unwrap();
        assert!(
            area.contains(button.as_position()),
            "{button:?} in {area:?}"
        );
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            button.x,
            button.y,
        );
        let (at, max, follows) = agent(&app);
        assert!(at == max && follows, "{at} of {max}");
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");

        press(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
        assert!(agent(&app).0 < max);
        press(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        let (at, max, follows) = agent(&app);
        assert!(at == max && follows, "{at} of {max}");
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");
    }

    #[test]
    fn the_sticky_prompt_and_the_scrollbar_of_an_agent_move_its_transcript() {
        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-scrollbar", 60);
        chat_mut(&mut app, tab).view_agent(Some(&worker.to_string()));
        draw(&mut terminal, &mut app);
        let scroll = chat(&app, tab).scroll;
        let agent = |app: &App| {
            chat(app, tab)
                .viewed_agent
                .as_ref()
                .unwrap()
                .transcript
                .scroll
        };

        // Its task prompt, scrolled out of view, heads the transcript; a
        // click on it goes back to it.
        let render = &app.render.chat_panes[&tab];
        let sticky = render
            .sticky_user_msg_area
            .expect("the task prompt is pinned");
        let target = render.sticky_user_msg_scroll_target.unwrap();
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            sticky.x + 2,
            sticky.y,
        );
        assert_eq!(agent(&app), target);
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");

        // A press low on its scrollbar takes it back down.
        draw(&mut terminal, &mut app);
        let track = app.render.chat_panes[&tab].scrollbar_area;
        assert!(!track.is_empty(), "the agent's rows overflow");
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            track.x,
            track.bottom() - 1,
        );
        mouse(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            track.x,
            track.bottom() - 1,
        );
        assert!(agent(&app) > target, "{} after {target}", agent(&app));
        assert_eq!(chat(&app, tab).scroll, scroll, "the chat's stays");
    }

    #[test]
    fn clicking_a_fold_in_an_agent_opens_it_there_and_not_in_the_chat() {
        let (mut app, tab, worker, mut terminal) = agent_app("agent-tab-fold", 1);
        app.task.list.graph.add_tool_call(
            worker,
            "read_file",
            r#"{"path":"src/parser.rs"}"#,
            "fn parse() {}",
        );
        chat_mut(&mut app, tab).view_agent(Some(&worker.to_string()));
        draw(&mut terminal, &mut app);
        let open = |app: &App| {
            chat(app, tab)
                .viewed_agent
                .as_ref()
                .unwrap()
                .transcript
                .entries
                .iter()
                .any(|entry| {
                    matches!(
                        entry.action,
                        Some(crate::model::chat::ToolActionState::Finished { expanded: true, .. })
                    )
                })
        };
        assert!(!open(&app));
        let chat_entries = chat(&app, tab).entries.len();
        let fold = app.render.chat_panes[&tab]
            .detail_toggle_areas
            .last()
            .expect("the tool row folds")
            .area;

        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            fold.x + 2,
            fold.y,
        );
        assert!(open(&app), "the agent's tool row opened");
        assert_eq!(chat(&app, tab).entries.len(), chat_entries);
        let buffer = draw(&mut terminal, &mut app);
        let text = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("fn parse() {}"), "{text}");
    }

    #[test]
    fn a_pointer_resting_on_an_agent_tab_is_a_hover_target() {
        let (mut app, tab, worker, _) = agent_app("agent-tab-hover", 1);
        let agent_tab = tab_area(&app, tab, Some(worker));
        mouse(
            &mut app,
            MouseEventKind::Moved,
            agent_tab.x,
            agent_tab.y + 1,
        );
        let off = super::hover_targets(&app);
        mouse(&mut app, MouseEventKind::Moved, agent_tab.x, agent_tab.y);
        assert_ne!(super::hover_targets(&app), off);
    }

    #[test]
    fn a_pointer_resting_on_the_latest_button_is_a_hover_target() {
        let (mut app, tab, mut terminal, _) = scrolled_app("jump-latest-hover", 60);
        chat_mut(&mut app, tab).page_up();
        draw(&mut terminal, &mut app);
        let button = jump_button(&app, tab).expect("scrolled back");
        mouse(&mut app, MouseEventKind::Moved, button.x - 2, button.y);
        let off = super::hover_targets(&app);
        mouse(&mut app, MouseEventKind::Moved, button.x - 1, button.y);
        assert_eq!(super::hover_targets(&app), off, "still the transcript");
        mouse(&mut app, MouseEventKind::Moved, button.x, button.y);
        assert_ne!(super::hover_targets(&app), off);
    }
}
