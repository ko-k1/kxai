//! Where a view's cards sit in the tree, in abstract slots: a depth (the
//! column, growing to the right) and a row. Each client turns slots into its
//! own units — terminal cells in the TUI, pixels in the GUI.

use std::collections::{HashMap, HashSet};

use crate::{AgentGraph, GraphScope};

/// A view's cards in tree order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeSlots {
    /// The cards shown, as [`AgentGraph::visible_ids`] orders them.
    pub ids: Vec<String>,
    /// Each card's depth and row; a parent sits midway between its first and
    /// last child.
    pub slots: HashMap<String, (i32, f32)>,
    /// Parent and child of each wire.
    pub edges: Vec<(String, String)>,
}

impl TreeSlots {
    /// A card's depth and row; a card the tree does not know sits at the top.
    pub fn slot(&self, id: &str) -> (i32, f32) {
        self.slots.get(id).copied().unwrap_or((0, 0.0))
    }
}

/// Lays out a view as a tree that grows to the right: depth-first from each
/// root, one row per leaf.
pub fn tree_slots(graph: &AgentGraph, scope: GraphScope) -> TreeSlots {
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

    let slots = rows
        .into_iter()
        .map(|(id, slot)| (id.to_string(), slot))
        .collect();
    TreeSlots { ids, slots, edges }
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::AgentId;

    use super::*;

    #[test]
    fn a_parent_sits_between_its_children_one_column_left() {
        let mut graph = AgentGraph::new();
        let (parent, first, second) = (AgentId::new(), AgentId::new(), AgentId::new());
        graph.add_node(parent, None, "implement", "task-a");
        graph.add_node(first, Some(parent), "implement", "task-b");
        graph.add_node(second, Some(parent), "implement", "task-c");

        let tree = tree_slots(&graph, GraphScope::All);

        assert_eq!(tree.slot(&parent.to_string()), (0, 0.5));
        assert_eq!(tree.slot(&first.to_string()), (1, 0.0));
        assert_eq!(tree.slot(&second.to_string()), (1, 1.0));
        assert_eq!(
            tree.edges,
            [
                (parent.to_string(), first.to_string()),
                (parent.to_string(), second.to_string())
            ]
        );
    }
}
