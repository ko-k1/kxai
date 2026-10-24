//! Canvas geometry for the agent graph, in terminal cells: where cards sit,
//! how wires run between them, and what a point hits. Pure, so the view and
//! the input handlers agree and tests need no terminal.

use std::collections::{HashMap, HashSet};

use super::{GraphData, GraphScope};

pub const CARD_WIDTH: i32 = 30;
/// Border, title, state row, newest step, border.
pub const CARD_HEIGHT: i32 = 5;
/// Border, title, border.
pub const COLLAPSED_HEIGHT: i32 = 3;
pub const COLUMN_GAP: i32 = 8;
pub const ROW_GAP: i32 = 1;
/// The row of a card, from its top, that holds its ports.
pub const PORT_ROW: i32 = 1;
/// Pointer travel, in cells, before a press becomes a drag.
const DRAG_THRESHOLD: i32 = 1;

/// One view's canvas: what the user moved, collapsed, and scrolled to.
#[derive(Clone, Debug, Default)]
pub struct CanvasState {
    /// The world cell shown at the canvas's top-left corner.
    pub offset: (i32, i32),
    /// Cards the user placed, by node id; others follow the layout.
    pub moved: HashMap<String, (i32, i32)>,
    pub collapsed: HashSet<String>,
    pub drag: Option<Drag>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drag {
    /// Pressed on a card; `grab` is the pointer's offset inside it.
    Card {
        id: String,
        grab: (i32, i32),
        start: (u16, u16),
        moved: bool,
    },
    /// Pressed on empty canvas.
    Pan {
        start: (u16, u16),
        origin: (i32, i32),
        moved: bool,
    },
}

/// The agent pane: which agent it shows and the message being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneState {
    pub node_id: String,
    pub draft: String,
    /// Keys go to the composer instead of the canvas.
    pub focused: bool,
    /// Rows scrolled up from the newest entry.
    pub scroll_back: usize,
    /// The control last sent and the agent's mode then: the worker reads
    /// steering only between steps, so the pane says it was sent until the
    /// mode changes.
    pub sent: Option<(&'static str, koteli_shared::event::AgentControlMode)>,
}

impl PaneState {
    pub fn new(node_id: &str) -> Self {
        Self {
            node_id: node_id.to_string(),
            draft: String::new(),
            focused: false,
            scroll_back: 0,
            sent: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedCard {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub height: i32,
}

impl PlacedCard {
    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.x && x < self.x + CARD_WIDTH && y >= self.y && y < self.y + self.height
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanvasLayout {
    /// In node order.
    pub cards: Vec<PlacedCard>,
    /// Parent id to child id.
    pub edges: Vec<(String, String)>,
}

impl CanvasLayout {
    pub fn card(&self, id: &str) -> Option<&PlacedCard> {
        self.cards.iter().find(|card| card.id == id)
    }

    /// The card under a world cell; the selected card is on top.
    pub fn card_at(&self, point: (i32, i32), selected: Option<&str>) -> Option<&PlacedCard> {
        if let Some(card) = selected.and_then(|id| self.card(id))
            && card.contains(point)
        {
            return Some(card);
        }
        self.cards.iter().rev().find(|card| card.contains(point))
    }
}

/// Lays a view's nodes out as a tree growing to the right, then applies the
/// cards the user placed and the ones collapsed.
pub fn arrange(graph: &GraphData, scope: GraphScope, state: &CanvasState) -> CanvasLayout {
    let ids = graph.visible_ids(scope);
    let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut roots = Vec::new();
    for id in &ids {
        let parent = graph
            .card_parent(id, &shown)
            .and_then(|parent| shown.get(parent.as_str()).copied());
        match parent {
            Some(parent) => children.entry(parent).or_default().push(id),
            None => roots.push(id.as_str()),
        }
    }

    let mut rows: HashMap<&str, (i32, f32)> = HashMap::new();
    let mut edges = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut next_row = 0i32;

    // Depth-first; `seen` breaks parent cycles, whose members are laid out
    // as roots after everything a root reaches.
    fn place<'a>(
        id: &'a str,
        depth: i32,
        children: &HashMap<&'a str, Vec<&'a str>>,
        seen: &mut HashSet<&'a str>,
        rows: &mut HashMap<&'a str, (i32, f32)>,
        edges: &mut Vec<(String, String)>,
        next_row: &mut i32,
    ) -> f32 {
        seen.insert(id);
        let kids: Vec<&str> = children
            .get(id)
            .map(|kids| {
                kids.iter()
                    .copied()
                    .filter(|kid| !seen.contains(kid))
                    .collect()
            })
            .unwrap_or_default();
        for kid in &kids {
            seen.insert(kid);
        }
        let row = if kids.is_empty() {
            let row = *next_row as f32;
            *next_row += 1;
            row
        } else {
            let placed: Vec<f32> = kids
                .iter()
                .map(|kid| {
                    edges.push((id.to_string(), kid.to_string()));
                    place(kid, depth + 1, children, seen, rows, edges, next_row)
                })
                .collect();
            (placed[0] + placed[placed.len() - 1]) / 2.0
        };
        rows.insert(id, (depth, row));
        row
    }

    for root in &roots {
        place(
            root,
            0,
            &children,
            &mut seen,
            &mut rows,
            &mut edges,
            &mut next_row,
        );
    }
    for id in &ids {
        if !seen.contains(id.as_str()) {
            place(
                id,
                0,
                &children,
                &mut seen,
                &mut rows,
                &mut edges,
                &mut next_row,
            );
        }
    }

    let cards = ids
        .iter()
        .map(|id| {
            let (depth, row) = rows.get(id.as_str()).copied().unwrap_or((0, 0.0));
            let (x, y) = state.moved.get(id).copied().unwrap_or((
                depth * (CARD_WIDTH + COLUMN_GAP),
                (row * (CARD_HEIGHT + ROW_GAP) as f32).round() as i32,
            ));
            PlacedCard {
                id: id.clone(),
                x,
                y,
                height: if state.collapsed.contains(id) {
                    COLLAPSED_HEIGHT
                } else {
                    CARD_HEIGHT
                },
            }
        })
        .collect();
    CanvasLayout { cards, edges }
}

/// The cells of a wire from a parent's `spawn` port (just right of its card)
/// to a child's `parent` port (just left of its card), as an elbow.
pub fn wire_cells(parent: &PlacedCard, child: &PlacedCard) -> Vec<((i32, i32), &'static str)> {
    let from = (parent.x + CARD_WIDTH, parent.y + PORT_ROW);
    let to = (child.x - 1, child.y + PORT_ROW);
    let mut cells = Vec::new();
    if from.1 == to.1 {
        let (start, end) = (from.0.min(to.0), from.0.max(to.0));
        for x in start..=end {
            cells.push(((x, from.1), "─"));
        }
        return cells;
    }
    let mid = if to.0 > from.0 + 1 {
        from.0 + (to.0 - from.0) / 2
    } else {
        from.0 + 1
    };
    for x in from.0..mid {
        cells.push(((x, from.1), "─"));
    }
    let down = to.1 > from.1;
    cells.push(((mid, from.1), if down { "╮" } else { "╯" }));
    let (top, bottom) = (from.1.min(to.1), from.1.max(to.1));
    for y in top + 1..bottom {
        cells.push(((mid, y), "│"));
    }
    cells.push(((mid, to.1), if down { "╰" } else { "╭" }));
    let (start, end) = if to.0 > mid {
        (mid + 1, to.0)
    } else {
        (to.0, mid - 1)
    };
    for x in start..=end {
        cells.push(((x, to.1), "─"));
    }
    cells
}

impl CanvasState {
    /// The world cell under a canvas-relative screen cell.
    pub fn world(&self, (column, row): (u16, u16)) -> (i32, i32) {
        (
            self.offset.0 + i32::from(column),
            self.offset.1 + i32::from(row),
        )
    }

    /// Starts a drag where the pointer went down.
    pub fn press(&mut self, layout: &CanvasLayout, at: (u16, u16), selected: Option<&str>) {
        let point = self.world(at);
        self.drag = Some(match layout.card_at(point, selected) {
            Some(card) => Drag::Card {
                id: card.id.clone(),
                grab: (point.0 - card.x, point.1 - card.y),
                start: at,
                moved: false,
            },
            None => Drag::Pan {
                start: at,
                origin: self.offset,
                moved: false,
            },
        });
    }

    /// Follows the pointer: moves the grabbed card or pans. Returns the card
    /// being dragged once the pointer travelled far enough.
    pub fn drag_to(&mut self, at: (u16, u16)) -> Option<String> {
        let offset = self.offset;
        let drag = self.drag.as_mut()?;
        let travel = |start: (u16, u16)| {
            (i32::from(at.0) - i32::from(start.0)).abs()
                + (i32::from(at.1) - i32::from(start.1)).abs()
        };
        match drag {
            Drag::Card {
                id,
                grab,
                start,
                moved,
            } => {
                if !*moved && travel(*start) < DRAG_THRESHOLD {
                    return None;
                }
                *moved = true;
                let position = (
                    offset.0 + i32::from(at.0) - grab.0,
                    offset.1 + i32::from(at.1) - grab.1,
                );
                let id = id.clone();
                self.moved.insert(id.clone(), position);
                Some(id)
            }
            Drag::Pan {
                start,
                origin,
                moved,
            } => {
                if !*moved && travel(*start) < DRAG_THRESHOLD {
                    return None;
                }
                *moved = true;
                self.offset = (
                    origin.0 - (i32::from(at.0) - i32::from(start.0)),
                    origin.1 - (i32::from(at.1) - i32::from(start.1)),
                );
                None
            }
        }
    }

    /// Ends a drag. A press that never moved is a click: the card it was on,
    /// or `Some(None)` for empty canvas.
    pub fn release(&mut self) -> Option<Option<String>> {
        match self.drag.take()? {
            Drag::Card {
                id, moved: false, ..
            } => Some(Some(id)),
            Drag::Pan { moved: false, .. } => Some(None),
            _ => None,
        }
    }

    pub fn move_card(&mut self, card: &PlacedCard, by: (i32, i32)) {
        self.moved
            .insert(card.id.clone(), (card.x + by.0, card.y + by.1));
    }

    pub fn pan(&mut self, by: (i32, i32)) {
        self.offset = (self.offset.0 + by.0, self.offset.1 + by.1);
    }

    pub fn toggle_collapsed(&mut self, id: &str) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
    }

    /// Back to the tree layout, scrolled to its start.
    pub fn relayout(&mut self) {
        self.moved.clear();
        self.offset = (0, 0);
    }

    /// Scrolls the least needed to show a card inside a `width`×`height`
    /// canvas.
    pub fn reveal(&mut self, card: &PlacedCard, width: u16, height: u16) {
        let (width, height) = (i32::from(width), i32::from(height));
        if card.x < self.offset.0 {
            self.offset.0 = card.x - 1;
        } else if card.x + CARD_WIDTH > self.offset.0 + width {
            self.offset.0 = card.x + CARD_WIDTH - width + 1;
        }
        if card.y < self.offset.1 {
            self.offset.1 = card.y;
        } else if card.y + card.height > self.offset.1 + height {
            self.offset.1 = card.y + card.height - height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_shared::id::AgentId;

    fn graph(edges: &[(&str, Option<&str>)]) -> (GraphData, HashMap<String, String>) {
        let mut graph = GraphData::new();
        let mut ids: HashMap<String, String> = HashMap::new();
        for (name, parent) in edges {
            let id = AgentId::new();
            let parent = parent.map(|parent| ids[parent].parse::<AgentId>().unwrap());
            graph.add_node(id, parent, name, "task-a");
            ids.insert(name.to_string(), id.to_string());
        }
        (graph, ids)
    }

    #[test]
    fn children_sit_one_column_right_and_their_parent_is_centred() {
        let (graph, ids) = graph(&[("root", None), ("a", Some("root")), ("b", Some("root"))]);
        let layout = arrange(&graph, GraphScope::All, &CanvasState::default());
        let root = layout.card(&ids["root"]).unwrap();
        let a = layout.card(&ids["a"]).unwrap();
        let b = layout.card(&ids["b"]).unwrap();
        assert_eq!(a.x, CARD_WIDTH + COLUMN_GAP);
        assert_eq!(a.x, b.x);
        assert_eq!(b.y - a.y, CARD_HEIGHT + ROW_GAP);
        assert_eq!(root.y, (a.y + b.y) / 2);
        assert_eq!(layout.edges.len(), 2);
    }

    #[test]
    fn a_placed_card_keeps_its_place_and_collapsed_cards_are_short() {
        let (graph, ids) = graph(&[("root", None), ("a", Some("root"))]);
        let mut state = CanvasState::default();
        state.moved.insert(ids["a"].clone(), (90, -4));
        state.collapsed.insert(ids["root"].clone());
        let layout = arrange(&graph, GraphScope::All, &state);
        assert_eq!(
            layout.card(&ids["a"]).map(|card| (card.x, card.y)),
            Some((90, -4))
        );
        assert_eq!(layout.card(&ids["root"]).unwrap().height, COLLAPSED_HEIGHT);
    }

    #[test]
    fn dragging_a_card_moves_it_with_the_pointer() {
        let (graph, ids) = graph(&[("root", None)]);
        let mut state = CanvasState {
            offset: (-2, -1),
            ..CanvasState::default()
        };
        let layout = arrange(&graph, GraphScope::All, &state);
        // Grab the card three cells into its title row.
        state.press(&layout, (5, 2), None);
        assert!(state.drag_to((5, 2)).is_none(), "no travel, no drag");
        assert_eq!(state.drag_to((15, 7)), Some(ids["root"].clone()));
        assert_eq!(state.moved[&ids["root"]], (10, 5));
        assert_eq!(state.release(), None, "a drag is not a click");
    }

    #[test]
    fn a_press_without_travel_is_a_click() {
        let (graph, ids) = graph(&[("root", None)]);
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);
        state.press(&layout, (1, 1), None);
        assert_eq!(state.release(), Some(Some(ids["root"].clone())));
        state.press(&layout, (60, 20), None);
        assert_eq!(state.release(), Some(None));
        assert!(state.moved.is_empty());
    }

    #[test]
    fn dragging_empty_canvas_pans() {
        let (graph, _) = graph(&[("root", None)]);
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);
        state.press(&layout, (60, 20), None);
        state.drag_to((50, 17));
        assert_eq!(state.offset, (10, 3));
        assert_eq!(state.release(), None);
    }

    #[test]
    fn the_selected_card_is_hit_first_where_cards_overlap() {
        let (graph, ids) = graph(&[("a", None), ("b", None)]);
        let mut state = CanvasState::default();
        state.moved.insert(ids["b"].clone(), (0, 0));
        let layout = arrange(&graph, GraphScope::All, &state);
        assert_eq!(layout.card_at((1, 1), None).unwrap().id, ids["b"]);
        assert_eq!(
            layout.card_at((1, 1), Some(&ids["a"])).unwrap().id,
            ids["a"]
        );
        assert!(layout.card_at((CARD_WIDTH + 5, 1), None).is_none());
    }

    #[test]
    fn a_wire_is_an_elbow_between_the_ports() {
        let parent = PlacedCard {
            id: "p".into(),
            x: 0,
            y: 0,
            height: CARD_HEIGHT,
        };
        let child = PlacedCard {
            id: "c".into(),
            x: 40,
            y: 6,
            height: CARD_HEIGHT,
        };
        let cells = wire_cells(&parent, &child);
        assert_eq!(cells.first(), Some(&((CARD_WIDTH, PORT_ROW), "─")));
        assert_eq!(cells.last(), Some(&((39, 6 + PORT_ROW), "─")));
        assert!(cells.contains(&((34, PORT_ROW), "╮")));
        assert!(cells.contains(&((34, 6 + PORT_ROW), "╰")));
        assert!(cells.contains(&((34, 4), "│")));

        let level = PlacedCard {
            y: 0,
            ..child.clone()
        };
        assert!(
            wire_cells(&parent, &level)
                .iter()
                .all(|(_, glyph)| *glyph == "─")
        );
        let above = PlacedCard { y: -6, ..child };
        let cells = wire_cells(&parent, &above);
        assert!(cells.contains(&((34, PORT_ROW), "╯")));
        assert!(cells.contains(&((34, -6 + PORT_ROW), "╭")));
    }

    #[test]
    fn reveal_scrolls_just_enough() {
        let card = PlacedCard {
            id: "c".into(),
            x: 100,
            y: 40,
            height: CARD_HEIGHT,
        };
        let mut state = CanvasState::default();
        state.reveal(&card, 80, 20);
        assert_eq!(
            state.offset,
            (100 + CARD_WIDTH - 80 + 1, 40 + CARD_HEIGHT - 20)
        );
        let before = state.offset;
        state.reveal(&card, 80, 20);
        assert_eq!(state.offset, before);
    }
}
