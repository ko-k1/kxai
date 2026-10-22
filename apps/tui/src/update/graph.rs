//! Input on the agent canvas and its pane: moving cards and the view with
//! the mouse or keys, opening an agent, and steering it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use koteli_shared::id::AgentId;
use koteli_shared::message::AgentSteer;
use ratatui::layout::{Position, Rect};

use crate::app::App;
use crate::model::Mode;
use crate::model::graph::canvas;
use crate::update::reducer::Effect;

/// Cells one pan key moves the view.
const PAN_COLUMNS: i32 = 6;
const PAN_ROWS: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteerKey {
    Interrupt,
    TakeControl,
    Release,
    Approve,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphAction {
    /// Opens the selected agent's pane and keeps its card in sight.
    Open,
    Pan(i32, i32),
    MoveSelected(i32, i32),
    ToggleCollapse,
    Relayout,
    FocusPane(bool),
    ClosePane,
    DraftInsert(char),
    DraftBackspace,
    Send,
    Steer(SteerKey),
    ScrollPane(i32),
    /// Mouse down, drag, and up on the canvas, in canvas-relative cells.
    Press(u16, u16),
    DragTo(u16, u16),
    Release,
}

fn filter(app: &App) -> Option<String> {
    match app.mode {
        Mode::Graph(Some(task_id)) => Some(task_id.to_string()),
        _ => None,
    }
}

/// Keeps the selected card inside the canvas.
pub fn reveal_selected(app: &mut App) {
    let filter = filter(app);
    let graph = &mut app.task.list.graph;
    let Some(selected) = graph.selected.clone() else {
        return;
    };
    let area = graph.areas.canvas;
    let state = graph.canvas_mut(filter.as_deref()).clone();
    let layout = canvas::arrange(graph, filter.as_deref(), &state);
    if let Some(card) = layout.card(&selected) {
        let card = card.clone();
        graph
            .canvas_mut(filter.as_deref())
            .reveal(&card, area.width, area.height);
    }
}

/// The agent steering acts on: the pane's, or the selected one.
fn steer_target(app: &App) -> Option<String> {
    let graph = &app.task.list.graph;
    graph
        .pane
        .as_ref()
        .map(|pane| pane.node_id.clone())
        .or_else(|| graph.selected.clone())
}

fn steer_effect(id: &str, steer: AgentSteer) -> Option<Effect> {
    let agent_id = id.parse::<AgentId>().ok()?;
    Some(Effect::SteerAgent { agent_id, steer })
}

pub fn reduce(app: &mut App, action: GraphAction) -> Vec<Effect> {
    let filter = filter(app);
    let filter = filter.as_deref();
    match action {
        GraphAction::Open => {
            let graph = &mut app.task.list.graph;
            let Some(node) = graph.selected_node(filter).cloned() else {
                return Vec::new();
            };
            graph.open_pane(&node.id);
            if let Some(pane) = graph.pane.as_mut() {
                // Writing to a worker that can be steered is the next step.
                pane.focused = node.steer_actions().ask;
            }
            reveal_selected(app);
        }
        GraphAction::Pan(columns, rows) => {
            app.task.list.graph.canvas_mut(filter).pan((columns, rows))
        }
        GraphAction::MoveSelected(columns, rows) => {
            let graph = &mut app.task.list.graph;
            let Some(selected) = graph.selected.clone() else {
                return Vec::new();
            };
            let state = graph.canvas_mut(filter).clone();
            let layout = canvas::arrange(graph, filter, &state);
            if let Some(card) = layout.card(&selected).cloned() {
                graph.canvas_mut(filter).move_card(&card, (columns, rows));
            }
        }
        GraphAction::ToggleCollapse => {
            let graph = &mut app.task.list.graph;
            if let Some(selected) = graph.selected.clone() {
                graph.canvas_mut(filter).toggle_collapsed(&selected);
            }
        }
        GraphAction::Relayout => app.task.list.graph.canvas_mut(filter).relayout(),
        GraphAction::FocusPane(focused) => {
            if let Some(pane) = app.task.list.graph.pane.as_mut() {
                pane.focused = focused;
            }
        }
        GraphAction::ClosePane => app.task.list.graph.pane = None,
        GraphAction::DraftInsert(ch) => {
            if let Some(pane) = app.task.list.graph.pane.as_mut() {
                pane.draft.push(ch);
            }
        }
        GraphAction::DraftBackspace => {
            if let Some(pane) = app.task.list.graph.pane.as_mut() {
                pane.draft.pop();
            }
        }
        GraphAction::Send => {
            let Some(pane) = app.task.list.graph.pane.as_mut() else {
                return Vec::new();
            };
            let text = pane.draft.trim().to_string();
            if text.is_empty() {
                return Vec::new();
            }
            let id = pane.node_id.clone();
            let can_ask = app
                .task
                .list
                .graph
                .node(&id)
                .is_some_and(|node| node.steer_actions().ask);
            if !can_ask {
                return Vec::new();
            }
            if let Some(pane) = app.task.list.graph.pane.as_mut() {
                pane.draft.clear();
                pane.scroll_back = 0;
            }
            return steer_effect(&id, AgentSteer::Ask { text })
                .into_iter()
                .collect();
        }
        GraphAction::Steer(key) => return steer(app, key),
        GraphAction::ScrollPane(rows) => {
            if let Some(pane) = app.task.list.graph.pane.as_mut() {
                pane.scroll_back = pane.scroll_back.saturating_add_signed(rows as isize);
            }
        }
        GraphAction::Press(column, row) => {
            let graph = &mut app.task.list.graph;
            let selected = graph.selected.clone();
            let state = graph.canvas_mut(filter).clone();
            let layout = canvas::arrange(graph, filter, &state);
            graph
                .canvas_mut(filter)
                .press(&layout, (column, row), selected.as_deref());
        }
        GraphAction::DragTo(column, row) => {
            let graph = &mut app.task.list.graph;
            if let Some(id) = graph.canvas_mut(filter).drag_to((column, row)) {
                // Dragging a card selects it, which raises it above others.
                graph.selected = Some(id);
            }
        }
        GraphAction::Release => {
            let graph = &mut app.task.list.graph;
            match graph.canvas_mut(filter).release() {
                Some(Some(id)) => {
                    graph.open_pane(&id);
                    if let Some(pane) = graph.pane.as_mut() {
                        pane.focused = false;
                    }
                }
                Some(None) => graph.selected = None,
                None => {}
            }
        }
    }
    Vec::new()
}

fn steer(app: &mut App, key: SteerKey) -> Vec<Effect> {
    let Some(id) = steer_target(app) else {
        return Vec::new();
    };
    let Some(node) = app.task.list.graph.node(&id) else {
        return Vec::new();
    };
    let actions = node.steer_actions();
    let control = node.control;
    let steer = match key {
        SteerKey::Interrupt if actions.interrupt => AgentSteer::Interrupt,
        SteerKey::TakeControl if actions.take_control => AgentSteer::TakeControl,
        SteerKey::Release if actions.release => AgentSteer::Release,
        SteerKey::Approve => match node.pending_approval() {
            Some(call_id) => AgentSteer::Approve {
                call_id: call_id.to_string(),
            },
            None => return Vec::new(),
        },
        SteerKey::Deny => {
            let Some(call_id) = node.pending_approval().map(str::to_string) else {
                return Vec::new();
            };
            // The draft, if any, is the reason the model reads.
            let reason = app
                .task
                .list
                .graph
                .pane
                .as_mut()
                .filter(|pane| pane.node_id == id)
                .map(|pane| std::mem::take(&mut pane.draft))
                .map(|draft| draft.trim().to_string())
                .filter(|draft| !draft.is_empty());
            AgentSteer::Deny { call_id, reason }
        }
        _ => return Vec::new(),
    };
    let sent = match steer {
        AgentSteer::Interrupt => Some("Interrupt sent — it stops after its current step."),
        AgentSteer::TakeControl => Some("Taking control — it waits for you from its next step."),
        AgentSteer::Release => Some("Releasing — it goes on alone from its next step."),
        _ => None,
    };
    if let (Some(text), Some(pane)) = (sent, app.task.list.graph.pane.as_mut())
        && pane.node_id == id
    {
        pane.sent = Some((text, control));
    }
    steer_effect(&id, steer).into_iter().collect()
}

fn alt_steer(key: &KeyEvent) -> Option<SteerKey> {
    if !key.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match key.code {
        KeyCode::Char('i') => Some(SteerKey::Interrupt),
        KeyCode::Char('c') => Some(SteerKey::TakeControl),
        KeyCode::Char('r') => Some(SteerKey::Release),
        KeyCode::Char('a') => Some(SteerKey::Approve),
        KeyCode::Char('d') => Some(SteerKey::Deny),
        _ => None,
    }
}

/// Keys in graph mode. `None` leaves the key to the task-menu handler.
pub fn on_key(app: &mut App, key: &KeyEvent) -> Option<Vec<Effect>> {
    let pane = app.task.list.graph.pane.as_ref();
    let pane_open = pane.is_some();
    let pane_focused = pane.is_some_and(|pane| pane.focused);
    if let Some(steer) = alt_steer(key)
        && pane_open
    {
        return Some(reduce(app, GraphAction::Steer(steer)));
    }
    if pane_focused {
        let action = match key.code {
            KeyCode::Char('c') if key.modifiers == KeyModifiers::CONTROL => return None,
            KeyCode::Esc | KeyCode::Tab => GraphAction::FocusPane(false),
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                GraphAction::DraftInsert('\n')
            }
            KeyCode::Enter => GraphAction::Send,
            KeyCode::Backspace => GraphAction::DraftBackspace,
            KeyCode::PageUp => GraphAction::ScrollPane(5),
            KeyCode::PageDown => GraphAction::ScrollPane(-5),
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                GraphAction::DraftInsert(ch)
            }
            // Typing must not reach the canvas or the task menu.
            _ => return Some(Vec::new()),
        };
        return Some(reduce(app, action));
    }
    let action = match key.code {
        KeyCode::Tab if pane_open => GraphAction::FocusPane(true),
        KeyCode::Esc if pane_open => GraphAction::ClosePane,
        KeyCode::Enter => GraphAction::Open,
        KeyCode::Char('h') | KeyCode::Left => GraphAction::Pan(-PAN_COLUMNS, 0),
        KeyCode::Char('l') | KeyCode::Right => GraphAction::Pan(PAN_COLUMNS, 0),
        KeyCode::PageUp => GraphAction::Pan(0, -PAN_ROWS * 3),
        KeyCode::PageDown => GraphAction::Pan(0, PAN_ROWS * 3),
        KeyCode::Char('H') => GraphAction::MoveSelected(-2, 0),
        KeyCode::Char('L') => GraphAction::MoveSelected(2, 0),
        KeyCode::Char('K') => GraphAction::MoveSelected(0, -1),
        KeyCode::Char('J') => GraphAction::MoveSelected(0, 1),
        KeyCode::Char('z') => GraphAction::ToggleCollapse,
        KeyCode::Char('0') => GraphAction::Relayout,
        _ => return None,
    };
    Some(reduce(app, action))
}

fn relative(area: Rect, event: &MouseEvent) -> Option<(u16, u16)> {
    area.contains(Position::new(event.column, event.row))
        .then(|| (event.column - area.x, event.row - area.y))
}

/// Mouse in graph mode: drag cards, drag empty canvas to pan, click to open,
/// wheel to scroll the canvas or the pane.
pub fn on_mouse(app: &mut App, event: &MouseEvent) -> Vec<Effect> {
    let areas = app.task.list.graph.areas;
    let in_pane = areas
        .pane
        .is_some_and(|pane| pane.contains(Position::new(event.column, event.row)));
    let dragging = app
        .task
        .list
        .graph
        .canvas(filter(app).as_deref())
        .is_some_and(|state| state.drag.is_some());
    let action = match event.kind {
        MouseEventKind::Down(MouseButton::Left) if in_pane => GraphAction::FocusPane(true),
        MouseEventKind::Down(MouseButton::Left) => match relative(areas.canvas, event) {
            Some((column, row)) => {
                reduce(app, GraphAction::FocusPane(false));
                GraphAction::Press(column, row)
            }
            None => return Vec::new(),
        },
        MouseEventKind::Drag(MouseButton::Left) if dragging => {
            // Clamp to the canvas so a drag past its edge still follows.
            let canvas = areas.canvas;
            let column = event
                .column
                .clamp(canvas.x, canvas.right().saturating_sub(1))
                - canvas.x;
            let row = event.row.clamp(canvas.y, canvas.bottom().saturating_sub(1)) - canvas.y;
            GraphAction::DragTo(column, row)
        }
        MouseEventKind::Up(MouseButton::Left) if dragging => GraphAction::Release,
        MouseEventKind::ScrollUp if in_pane => GraphAction::ScrollPane(3),
        MouseEventKind::ScrollDown if in_pane => GraphAction::ScrollPane(-3),
        MouseEventKind::ScrollUp if event.modifiers.contains(KeyModifiers::SHIFT) => {
            GraphAction::Pan(-PAN_COLUMNS, 0)
        }
        MouseEventKind::ScrollDown if event.modifiers.contains(KeyModifiers::SHIFT) => {
            GraphAction::Pan(PAN_COLUMNS, 0)
        }
        MouseEventKind::ScrollUp => GraphAction::Pan(0, -PAN_ROWS),
        MouseEventKind::ScrollDown => GraphAction::Pan(0, PAN_ROWS),
        MouseEventKind::ScrollLeft => GraphAction::Pan(-PAN_COLUMNS, 0),
        MouseEventKind::ScrollRight => GraphAction::Pan(PAN_COLUMNS, 0),
        _ => return Vec::new(),
    };
    reduce(app, action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};

    /// A coordinator at world (0, 0) and its worker one column right, on a
    /// canvas whose top-left screen cell is (1, 1).
    fn app() -> (App, AgentId, AgentId) {
        let mut app = App::new_disconnected();
        app.mode = Mode::Graph(None);
        let coordinator = AgentId::new();
        let worker = AgentId::new();
        let graph = &mut app.task.list.graph;
        graph.add_node(coordinator, None, "implement", "task-a");
        graph.add_node(worker, Some(coordinator), "implement", "task-b");
        graph.add_message(worker, AgentMessageRole::Task, "task: tidy");
        graph.areas.canvas = Rect::new(1, 1, 100, 30);
        (app, coordinator, worker)
    }

    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> Vec<Effect> {
        on_mouse(
            app,
            &MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
        )
    }

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Option<Vec<Effect>> {
        on_key(app, &KeyEvent::new(code, modifiers))
    }

    fn steer_of(effects: &[Effect]) -> Option<&AgentSteer> {
        effects.iter().find_map(|effect| match effect {
            Effect::SteerAgent { steer, .. } => Some(steer),
            _ => None,
        })
    }

    #[test]
    fn dragging_a_card_moves_it_and_selects_it_without_opening_it() {
        let (mut app, coordinator, _) = app();
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 4, 2);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 14, 5);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 14, 5);
        let graph = &app.task.list.graph;
        assert_eq!(
            graph.canvas(None).unwrap().moved[&coordinator.to_string()],
            (10, 3)
        );
        assert_eq!(
            graph.selected.as_deref(),
            Some(coordinator.to_string().as_str())
        );
        assert!(graph.pane.is_none());
    }

    #[test]
    fn clicking_a_card_opens_its_pane_and_empty_space_deselects() {
        let (mut app, _, worker) = app();
        let worker_x = 1 + (canvas::CARD_WIDTH + canvas::COLUMN_GAP) as u16 + 3;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            worker_x,
            2,
        );
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), worker_x, 2);
        let pane = app.task.list.graph.pane.clone().unwrap();
        assert_eq!(pane.node_id, worker.to_string());
        assert!(!pane.focused);

        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 90, 25);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 90, 25);
        assert!(app.task.list.graph.selected.is_none());
        assert!(
            app.task.list.graph.pane.is_some(),
            "the pane stays until closed"
        );
    }

    #[test]
    fn dragging_empty_canvas_pans_and_the_wheel_scrolls() {
        let (mut app, _, _) = app();
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 90, 25);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 80, 20);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 80, 20);
        assert_eq!(app.task.list.graph.canvas(None).unwrap().offset, (10, 5));
        mouse(&mut app, MouseEventKind::ScrollDown, 50, 10);
        assert_eq!(
            app.task.list.graph.canvas(None).unwrap().offset,
            (10, 5 + PAN_ROWS)
        );
    }

    #[test]
    fn typing_in_the_pane_asks_the_agent_and_never_reaches_the_menu() {
        let (mut app, _, worker) = app();
        app.task.list.graph.selected = Some(worker.to_string());
        assert_eq!(
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE),
            Some(Vec::new())
        );
        assert!(
            app.task.list.graph.pane.as_ref().unwrap().focused,
            "a worker's pane opens to write"
        );

        for ch in "q hi".chars() {
            assert_eq!(
                key(&mut app, KeyCode::Char(ch), KeyModifiers::NONE),
                Some(Vec::new())
            );
        }
        assert_eq!(app.task.list.graph.pane.as_ref().unwrap().draft, "q hi");
        let effects = key(&mut app, KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert_eq!(
            effects,
            vec![Effect::SteerAgent {
                agent_id: worker,
                steer: AgentSteer::Ask {
                    text: "q hi".into()
                }
            }]
        );
        assert!(app.task.list.graph.pane.as_ref().unwrap().draft.is_empty());
        assert_eq!(
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE),
            Some(Vec::new()),
            "empty drafts send nothing"
        );
    }

    #[test]
    fn alt_keys_steer_the_open_agent_and_follow_its_mode() {
        let (mut app, _, worker) = app();
        app.task.list.graph.open_pane(&worker.to_string());
        let effects = key(&mut app, KeyCode::Char('i'), KeyModifiers::ALT).unwrap();
        assert_eq!(steer_of(&effects), Some(&AgentSteer::Interrupt));
        let sent = app.task.list.graph.pane.as_ref().unwrap().sent;
        assert_eq!(sent.map(|(_, mode)| mode), Some(AgentControlMode::Running));
        assert!(
            key(&mut app, KeyCode::Char('r'), KeyModifiers::ALT)
                .unwrap()
                .is_empty(),
            "a running worker has nothing to release"
        );

        let graph = &mut app.task.list.graph;
        graph.set_control(worker, AgentControlMode::Controlled);
        graph.set_approval(worker, "c1", "write_file", "{}", ApprovalState::Pending);
        graph.set_control(worker, AgentControlMode::Awaiting);
        let effects = key(&mut app, KeyCode::Char('a'), KeyModifiers::ALT).unwrap();
        assert_eq!(
            steer_of(&effects),
            Some(&AgentSteer::Approve {
                call_id: "c1".into()
            })
        );

        app.task.list.graph.pane.as_mut().unwrap().draft = "not that file".into();
        let effects = key(&mut app, KeyCode::Char('d'), KeyModifiers::ALT).unwrap();
        assert_eq!(
            steer_of(&effects),
            Some(&AgentSteer::Deny {
                call_id: "c1".into(),
                reason: Some("not that file".into())
            })
        );
        assert!(app.task.list.graph.pane.as_ref().unwrap().draft.is_empty());
    }

    #[test]
    fn a_coordinator_cannot_be_asked() {
        let (mut app, coordinator, _) = app();
        app.task.list.graph.open_pane(&coordinator.to_string());
        let pane = app.task.list.graph.pane.as_mut().unwrap();
        pane.focused = true;
        pane.draft = "hello".into();
        assert_eq!(
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE),
            Some(Vec::new())
        );
        assert!(
            key(&mut app, KeyCode::Char('i'), KeyModifiers::ALT)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn keys_move_the_selected_card_collapse_it_and_relayout() {
        let (mut app, coordinator, _) = app();
        app.task.list.graph.selected = Some(coordinator.to_string());
        key(&mut app, KeyCode::Char('L'), KeyModifiers::SHIFT);
        key(&mut app, KeyCode::Char('J'), KeyModifiers::SHIFT);
        assert_eq!(
            app.task.list.graph.canvas(None).unwrap().moved[&coordinator.to_string()],
            (2, 1)
        );
        key(&mut app, KeyCode::Char('z'), KeyModifiers::NONE);
        assert!(
            app.task
                .list
                .graph
                .canvas(None)
                .unwrap()
                .collapsed
                .contains(&coordinator.to_string())
        );
        key(&mut app, KeyCode::Char('0'), KeyModifiers::NONE);
        assert!(app.task.list.graph.canvas(None).unwrap().moved.is_empty());
        assert_eq!(
            key(&mut app, KeyCode::Char('q'), KeyModifiers::NONE),
            None,
            "q still quits from the canvas"
        );
    }
}
