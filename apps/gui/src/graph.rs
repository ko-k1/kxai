//! Canvas geometry for the agent graph, in pixels: where cards sit, how
//! wires run between them, and what a pointer press, drag, or wheel does.
//!
//! WHY pure: the reducer and the view agree on one layout, and tests need no
//! GPUI. The graph itself and its tree placement come from `koteli-graph`.

use std::collections::{HashMap, HashSet};

use koteli_graph::{AgentGraph, GraphScope, TreeSlots, tree_slots};

pub const CARD_WIDTH: f32 = 240.;
pub const CARD_HEIGHT: f32 = 112.;
/// A collapsed card shows only its title row.
pub const COLLAPSED_HEIGHT: f32 = 40.;
/// The collapse toggle: a square this wide, `TOGGLE_INSET` in from a
/// card's top-right corner.
pub const TOGGLE_SIZE: f32 = 24.;
pub const TOGGLE_INSET: f32 = 8.;
pub const COLUMN_GAP: f32 = 64.;
pub const ROW_GAP: f32 = 16.;
/// Space between the canvas edge and the laid-out tree.
pub const MARGIN: f32 = 24.;
/// Pointer travel before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.;

/// An `(x, y)` position in pixels.
pub type Point = (f32, f32);

/// One view's canvas: what the user moved, collapsed, and panned to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasState {
    /// The world point shown at the canvas's top-left corner.
    pub offset: Point,
    /// Cards the user placed, by node id; others follow the layout.
    pub moved: HashMap<String, Point>,
    /// Cards showing only their title row.
    pub collapsed: HashSet<String>,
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
        /// Pressed on the card's collapse toggle.
        on_toggle: bool,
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
    /// The card's collapse toggle.
    Toggle(String),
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
                on_toggle: card.toggle_contains(world),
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
                id,
                moved: false,
                on_toggle,
                ..
            } => Some(if on_toggle {
                Click::Toggle(id)
            } else {
                Click::Card(id)
            }),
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
    /// Collapsed cards stay collapsed.
    pub fn relayout(&mut self) {
        self.offset = (0., 0.);
        self.moved.clear();
        self.drag = None;
    }

    pub fn toggle_collapsed(&mut self, id: &str) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
    }

    /// Place a card `by` pixels from where it sits now.
    pub fn move_card(&mut self, card: &PlacedCard, by: Point) {
        self.moved
            .insert(card.id.clone(), (card.x + by.0, card.y + by.1));
    }

    /// Pan the least that shows a card and a margin inside a canvas of
    /// `viewport` size; a card larger than the canvas shows its top-left.
    pub fn reveal(&mut self, card: &PlacedCard, viewport: Point) {
        let (width, height) = viewport;
        let (left, top) = (card.x - MARGIN, card.y - MARGIN);
        let (right, bottom) = (card.x + CARD_WIDTH + MARGIN, card.y + card.height + MARGIN);
        if right > self.offset.0 + width {
            self.offset.0 = right - width;
        }
        if left < self.offset.0 {
            self.offset.0 = left;
        }
        if bottom > self.offset.1 + height {
            self.offset.1 = bottom - height;
        }
        if top < self.offset.1 {
            self.offset.1 = top;
        }
    }
}

fn distance(a: Point, b: Point) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// A card's world position and height.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedCard {
    pub id: String,
    pub x: f32,
    pub y: f32,
    /// [`CARD_HEIGHT`], or [`COLLAPSED_HEIGHT`] when collapsed.
    pub height: f32,
}

impl PlacedCard {
    pub fn contains(&self, (x, y): Point) -> bool {
        x >= self.x && x < self.x + CARD_WIDTH && y >= self.y && y < self.y + self.height
    }

    /// Whether a world point is on the card's collapse toggle.
    pub fn toggle_contains(&self, (x, y): Point) -> bool {
        let left = self.x + CARD_WIDTH - TOGGLE_INSET - TOGGLE_SIZE;
        let top = self.y + TOGGLE_INSET;
        x >= left && x < left + TOGGLE_SIZE && y >= top && y < top + TOGGLE_SIZE
    }

    /// Where wires to its children leave: the middle of its right edge.
    pub fn out_port(&self) -> Point {
        (self.x + CARD_WIDTH, self.y + self.height / 2.)
    }

    /// Where the wire from its parent arrives: the middle of its left edge.
    pub fn in_port(&self) -> Point {
        (self.x, self.y + self.height / 2.)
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
/// cards the user placed and the ones collapsed.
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
            height: CARD_HEIGHT,
        };
        let child = PlacedCard {
            id: "c".into(),
            x: 400.,
            y: 200.,
            height: CARD_HEIGHT,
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

    #[test]
    fn the_toggle_collapses_a_card_and_its_wires_follow() {
        let (graph, lead, first, _) = tree();
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);
        let card = layout.card(&lead).unwrap().clone();

        // A click on the toggle is not a click on the card.
        let toggle = (
            card.x + CARD_WIDTH - TOGGLE_INSET - TOGGLE_SIZE / 2.,
            card.y + TOGGLE_INSET + TOGGLE_SIZE / 2.,
        );
        state.press(&layout, toggle, None);
        assert_eq!(state.release(), Some(Click::Toggle(lead.clone())));
        // Dragging by the toggle still moves the card.
        state.press(&layout, toggle, None);
        assert!(state.drag_to((toggle.0 + 50., toggle.1)));
        assert_eq!(state.release(), None);
        state.relayout();

        state.toggle_collapsed(&lead);
        let collapsed = arrange(&graph, GraphScope::All, &state);
        let short = collapsed.card(&lead).unwrap();
        assert_eq!(short.height, COLLAPSED_HEIGHT);
        assert_eq!(short.out_port().1, short.y + COLLAPSED_HEIGHT / 2.);
        assert!(!short.contains((short.x + 1., short.y + COLLAPSED_HEIGHT + 1.)));
        // Its children keep their places.
        assert_eq!(collapsed.card(&first), layout.card(&first));

        // Re-layout keeps it collapsed; a second toggle opens it.
        state.relayout();
        assert!(state.collapsed.contains(&lead));
        state.toggle_collapsed(&lead);
        assert_eq!(arrange(&graph, GraphScope::All, &state), layout);
    }

    #[test]
    fn keys_move_a_card_and_reveal_pans_just_enough() {
        let (graph, lead, ..) = tree();
        let mut state = CanvasState::default();
        let layout = arrange(&graph, GraphScope::All, &state);
        let card = layout.card(&lead).unwrap().clone();

        state.move_card(&card, (16., -16.));
        let moved = arrange(&graph, GraphScope::All, &state);
        assert_eq!(
            moved.card(&lead).map(|card| (card.x, card.y)),
            Some((card.x + 16., card.y - 16.))
        );

        // A card right of a 300×200 canvas: pan right until its right edge
        // and the margin show.
        let far = PlacedCard {
            id: "far".into(),
            x: 1000.,
            y: 50.,
            height: CARD_HEIGHT,
        };
        state.reveal(&far, (300., 200.));
        assert_eq!(state.offset, (1000. + CARD_WIDTH + MARGIN - 300., 0.));
        let before = state.offset;
        state.reveal(&far, (300., 200.));
        assert_eq!(state.offset, before);
        // Back left to the lead, which also reaches below the canvas.
        state.reveal(&card, (300., 200.));
        assert_eq!(
            state.offset,
            (card.x - MARGIN, card.y + CARD_HEIGHT + MARGIN - 200.)
        );
    }
}
