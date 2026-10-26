//! Canvas geometry for the agent graph, in pixels: where cards sit, how
//! wires run between them, and what a pointer press, drag, or wheel does.
//!
//! WHY pure: the reducer and the view agree on one layout, and tests need no
//! GPUI. The graph itself and its tree placement come from `koteli-graph`.

use std::collections::HashMap;

use koteli_graph::{AgentGraph, GraphScope, TreeSlots, tree_slots};

pub const CARD_WIDTH: f32 = 240.;
pub const CARD_HEIGHT: f32 = 112.;
pub const COLUMN_GAP: f32 = 64.;
pub const ROW_GAP: f32 = 16.;
/// Space between the canvas edge and the laid-out tree.
pub const MARGIN: f32 = 24.;
/// Pointer travel before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.;

/// An `(x, y)` position in pixels.
pub type Point = (f32, f32);

/// One view's canvas: what the user moved and where they panned to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasState {
    /// The world point shown at the canvas's top-left corner.
    pub offset: Point,
    /// Cards the user placed, by node id; others follow the layout.
    pub moved: HashMap<String, Point>,
    pub drag: Option<Drag>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    /// Pressed on a card; `grab` is the pointer's offset inside it.
    Card {
        id: String,
        grab: Point,
        start: Point,
        moved: bool,
    },
    /// Pressed on empty canvas.
    Pan {
        start: Point,
        origin: Point,
        moved: bool,
    },
}

/// What a press and release without a drag in between clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    Card(String),
    Empty,
}

impl CanvasState {
    /// Start a card drag or a pan at `at`, a point in canvas coordinates.
    pub fn press(&mut self, layout: &CanvasLayout, at: Point, selected: Option<&str>) {
        let world = (at.0 + self.offset.0, at.1 + self.offset.1);
        self.drag = Some(match layout.card_at(world, selected) {
            Some(card) => Drag::Card {
                id: card.id.clone(),
                grab: (world.0 - card.x, world.1 - card.y),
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

    /// Follow the pointer; `true` when the canvas changed.
    pub fn drag_to(&mut self, at: Point) -> bool {
        let offset = self.offset;
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        let (start, moved) = match drag {
            Drag::Card { start, moved, .. } | Drag::Pan { start, moved, .. } => (*start, moved),
        };
        if !*moved && distance(start, at) < DRAG_THRESHOLD {
            return false;
        }
        *moved = true;
        match drag {
            Drag::Card { id, grab, .. } => {
                let place = (at.0 + offset.0 - grab.0, at.1 + offset.1 - grab.1);
                let id = id.clone();
                self.moved.insert(id, place);
            }
            Drag::Pan { start, origin, .. } => {
                self.offset = (origin.0 - (at.0 - start.0), origin.1 - (at.1 - start.1));
            }
        }
        true
    }

    /// End the press; a press that never became a drag is a click.
    pub fn release(&mut self) -> Option<Click> {
        match self.drag.take()? {
            Drag::Card {
                id, moved: false, ..
            } => Some(Click::Card(id)),
            Drag::Pan { moved: false, .. } => Some(Click::Empty),
            Drag::Card { .. } | Drag::Pan { .. } => None,
        }
    }

    /// Pan by a wheel or touchpad delta (positive when the content should
    /// move down or right, as GPUI reports it).
    pub fn scroll(&mut self, delta: Point) {
        self.offset = (self.offset.0 - delta.0, self.offset.1 - delta.1);
    }

    /// Forget moved cards and the pan, so the tree layout applies again.
    pub fn relayout(&mut self) {
        self.offset = (0., 0.);
        self.moved.clear();
        self.drag = None;
    }
}

fn distance(a: Point, b: Point) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// A card's world position.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedCard {
    pub id: String,
    pub x: f32,
    pub y: f32,
}

impl PlacedCard {
    pub fn contains(&self, (x, y): Point) -> bool {
        x >= self.x && x < self.x + CARD_WIDTH && y >= self.y && y < self.y + CARD_HEIGHT
    }

    /// Where wires to its children leave: the middle of its right edge.
    pub fn out_port(&self) -> Point {
        (self.x + CARD_WIDTH, self.y + CARD_HEIGHT / 2.)
    }

    /// Where the wire from its parent arrives: the middle of its left edge.
    pub fn in_port(&self) -> Point {
        (self.x, self.y + CARD_HEIGHT / 2.)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasLayout {
    /// In node order, root cards first.
    pub cards: Vec<PlacedCard>,
    /// Parent id to child id.
    pub edges: Vec<(String, String)>,
}

impl CanvasLayout {
    pub fn card(&self, id: &str) -> Option<&PlacedCard> {
        self.cards.iter().find(|card| card.id == id)
    }

    /// The card under a world point; the selected card is drawn on top, so
    /// it wins.
    pub fn card_at(&self, point: Point, selected: Option<&str>) -> Option<&PlacedCard> {
        if let Some(card) = selected.and_then(|id| self.card(id))
            && card.contains(point)
        {
            return Some(card);
        }
        self.cards.iter().rev().find(|card| card.contains(point))
    }
}

/// Lays a view's cards out as a tree growing to the right, then applies the
/// cards the user placed.
pub fn arrange(graph: &AgentGraph, scope: GraphScope, state: &CanvasState) -> CanvasLayout {
    let TreeSlots { ids, slots, edges } = tree_slots(graph, scope);
    let cards = ids
        .iter()
        .map(|id| {
            let (depth, row) = slots.get(id.as_str()).copied().unwrap_or((0, 0.));
            let (x, y) = state.moved.get(id).copied().unwrap_or((
                MARGIN + depth as f32 * (CARD_WIDTH + COLUMN_GAP),
                MARGIN + row * (CARD_HEIGHT + ROW_GAP),
            ));
            PlacedCard {
                id: id.clone(),
                x,
                y,
            }
        })
        .collect();
    CanvasLayout { cards, edges }
}

/// The wire from a parent to a child as a cubic Bézier curve: start, two
/// control points, end, in world coordinates.
pub fn wire(from: &PlacedCard, to: &PlacedCard) -> [Point; 4] {
    let start = from.out_port();
    let end = to.in_port();
    // WHY a floor: a child dragged left of its parent still leaves and
    // enters its cards sideways instead of folding back over them.
    let reach = ((end.0 - start.0).abs() / 2.).max(COLUMN_GAP / 2.);
    [
        start,
        (start.0 + reach, start.1),
        (end.0 - reach, end.1),
        end,
    ]
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::{AgentId, TaskId};

    use super::*;

    fn tree() -> (AgentGraph, String, String, String) {
        let mut graph = AgentGraph::new();
        let task = TaskId::new().to_string();
        let lead = AgentId::new();
        let first = AgentId::new();
        let second = AgentId::new();
        graph.add_node(lead, None, "coordinate", &task);
        graph.add_node(first, Some(lead), "implement", &task);
        graph.add_node(second, Some(lead), "review", &task);
        (
            graph,
            lead.to_string(),
            first.to_string(),
            second.to_string(),
        )
    }

    #[test]
    fn cards_grow_right_from_their_parent_in_pixels() {
        let (graph, lead, first, second) = tree();
        let layout = arrange(&graph, GraphScope::All, &CanvasState::default());

        let lead = layout.card(&lead).unwrap();
        let first = layout.card(&first).unwrap();
        let second = layout.card(&second).unwrap();
        assert_eq!(lead.x, MARGIN);
        assert_eq!(first.x, MARGIN + CARD_WIDTH + COLUMN_GAP);
        assert_eq!(second.x, first.x);
        assert_eq!(second.y - first.y, CARD_HEIGHT + ROW_GAP);
        // The parent sits between its children.
        assert_eq!(lead.y, (first.y + second.y) / 2.);
        assert_eq!(layout.edges.len(), 2);
    }

    #[test]
    fn a_wire_runs_from_the_parents_right_edge_to_the_childs_left_edge() {
        let parent = PlacedCard {
            id: "p".into(),
            x: 0.,
            y: 0.,
        };
        let child = PlacedCard {
            id: "c".into(),
            x: 400.,
            y: 200.,
        };
        let [start, first, second, end] = wire(&parent, &child);
        assert_eq!(start, (CARD_WIDTH, CARD_HEIGHT / 2.));
        assert_eq!(end, (400., 200. + CARD_HEIGHT / 2.));
        // Control points leave and enter horizontally.
        assert_eq!(first.1, start.1);
        assert_eq!(second.1, end.1);
        assert!(first.0 > start.0 && second.0 < end.0);
    }

    #[test]
    fn dragging_a_card_places_it_and_a_still_press_is_a_click() {
        let (graph, lead, ..) = tree();
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);
        let card = layout.card(&lead).unwrap().clone();

        // A press that barely moves is a click on the card.
        state.press(&layout, (card.x + 10., card.y + 10.), None);
        assert!(!state.drag_to((card.x + 11., card.y + 11.)));
        assert_eq!(state.release(), Some(Click::Card(lead.clone())));
        assert!(state.moved.is_empty());

        // A drag moves the card by the pointer's travel, keeping the grab.
        state.press(&layout, (card.x + 10., card.y + 10.), None);
        assert!(state.drag_to((card.x + 110., card.y + 60.)));
        assert_eq!(state.release(), None);
        assert_eq!(state.moved[&lead], (card.x + 100., card.y + 50.));
        let moved = arrange(&graph, GraphScope::All, &state);
        assert_eq!(moved.card(&lead).unwrap().x, card.x + 100.);

        state.relayout();
        assert_eq!(arrange(&graph, GraphScope::All, &state), layout);
    }

    #[test]
    fn dragging_empty_canvas_or_the_wheel_pans() {
        let (graph, ..) = tree();
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);

        state.press(&layout, (2000., 2000.), None);
        assert!(state.drag_to((1900., 1950.)));
        assert_eq!(state.release(), None);
        assert_eq!(state.offset, (100., 50.));

        state.press(&layout, (2000., 2000.), None);
        assert_eq!(state.release(), Some(Click::Empty));

        state.scroll((0., -30.));
        assert_eq!(state.offset, (100., 80.));
    }

    #[test]
    fn a_press_hits_cards_through_the_pan_and_the_selected_card_wins() {
        let (graph, lead, first, _) = tree();
        let mut state = CanvasState {
            offset: (50., 0.),
            ..CanvasState::default()
        };
        let layout = arrange(&graph, GraphScope::All, &state);
        let card = layout.card(&first).unwrap().clone();

        state.press(&layout, (card.x - 50. + 1., card.y + 1.), None);
        assert_eq!(state.release(), Some(Click::Card(first.clone())));

        // Overlapping cards: the selected one is on top.
        let mut overlapping = layout.clone();
        overlapping.cards[0].x = card.x;
        overlapping.cards[0].y = card.y;
        let point = (card.x + 1., card.y + 1.);
        assert_eq!(overlapping.card_at(point, Some(&lead)).unwrap().id, lead);
        assert_ne!(overlapping.card_at(point, None).unwrap().id, lead);
    }
}
