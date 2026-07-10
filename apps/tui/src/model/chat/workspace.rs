use ratatui::layout::{Position, Rect};
use uuid::Uuid;

use super::ChatModel;

pub type ChatTabId = u64;

const MAX_VISIBLE_PANES: usize = 4;
pub const MIN_PANE_WIDTH: u16 = 50;
pub const MIN_PANE_HEIGHT: u16 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitArea {
    pub id: ChatTabId,
    pub area: Rect,
}

pub struct ChatTab {
    pub id: ChatTabId,
    pub session_id: Option<Uuid>,
    pub shell_session_id: Option<Uuid>,
    pub shell_visible: bool,
    pub chat: ChatModel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneTree {
    Leaf(ChatTabId),
    Split {
        direction: SplitDirection,
        first: Box<PaneTree>,
        second: Box<PaneTree>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneLayout {
    Expanded(Vec<(ChatTabId, Rect)>),
    Collapsed { tab_id: ChatTabId, area: Rect },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpatialDirection {
    Left,
    Down,
    Up,
    Right,
}

pub struct ChatWorkspace {
    tabs: Vec<ChatTab>,
    focused_tab: ChatTabId,
    focused_pane: ChatTabId,
    next_tab_id: ChatTabId,
    pane_tree: PaneTree,
    suspended_pane_tree: Option<PaneTree>,
    suspended_focused_pane: Option<ChatTabId>,
    pub tab_hit_areas: Vec<HitArea>,
    pub pane_hit_areas: Vec<HitArea>,
}

impl ChatWorkspace {
    pub fn new(chat: ChatModel) -> Self {
        let tab_id = 1;
        Self {
            tabs: vec![ChatTab {
                id: tab_id,
                session_id: None,
                shell_session_id: None,
                shell_visible: false,
                chat,
            }],
            focused_tab: tab_id,
            focused_pane: tab_id,
            next_tab_id: tab_id + 1,
            pane_tree: PaneTree::Leaf(tab_id),
            suspended_pane_tree: None,
            suspended_focused_pane: None,
            tab_hit_areas: Vec::new(),
            pane_hit_areas: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn tabs(&self) -> &[ChatTab] {
        &self.tabs
    }

    pub fn tabs_mut(&mut self) -> &mut [ChatTab] {
        &mut self.tabs
    }

    #[cfg(test)]
    pub fn pane_tree(&self) -> &PaneTree {
        &self.pane_tree
    }

    pub fn focused_tab_id(&self) -> ChatTabId {
        self.focused_tab
    }

    pub fn focused_pane_tab_id(&self) -> ChatTabId {
        self.focused_pane
    }

    pub fn focused_tab(&self) -> Option<&ChatTab> {
        self.tab(self.focused_tab)
    }

    pub fn focused_tab_mut(&mut self) -> Option<&mut ChatTab> {
        self.tab_mut(self.focused_tab)
    }

    pub fn focused_chat(&self) -> Option<&ChatModel> {
        self.focused_tab().map(|tab| &tab.chat)
    }

    pub fn focused_chat_mut(&mut self) -> Option<&mut ChatModel> {
        self.focused_tab_mut().map(|tab| &mut tab.chat)
    }

    pub fn tab(&self, tab_id: ChatTabId) -> Option<&ChatTab> {
        self.tabs.iter().find(|tab| tab.id == tab_id)
    }

    pub fn tab_mut(&mut self, tab_id: ChatTabId) -> Option<&mut ChatTab> {
        self.tabs.iter_mut().find(|tab| tab.id == tab_id)
    }

    pub fn tab_for_session(&self, session_id: Uuid) -> Option<ChatTabId> {
        self.tabs
            .iter()
            .find(|tab| tab.session_id == Some(session_id))
            .map(|tab| tab.id)
    }

    pub fn add_tab(&mut self, session_id: Option<Uuid>, chat: ChatModel) -> ChatTabId {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(ChatTab {
            id,
            session_id,
            shell_session_id: session_id,
            shell_visible: false,
            chat,
        });
        id
    }

    #[cfg(test)]
    pub fn add_and_focus_tab(&mut self, session_id: Option<Uuid>, chat: ChatModel) -> ChatTabId {
        let id = self.add_tab(session_id, chat);
        self.focus_tab(id);
        id
    }

    pub fn focus_tab(&mut self, tab_id: ChatTabId) -> bool {
        if self.tab(tab_id).is_none() {
            return false;
        }

        if self
            .suspended_pane_tree
            .as_ref()
            .is_some_and(|tree| tree.contains(tab_id))
        {
            self.restore_suspended_split();
            self.focused_pane = tab_id;
            self.focused_tab = tab_id;
            return true;
        }

        if self.pane_tree.contains(tab_id) {
            self.focused_pane = tab_id;
            self.focused_tab = tab_id;
            return true;
        }

        self.suspend_current_split();
        self.pane_tree = PaneTree::Leaf(tab_id);
        self.focused_pane = tab_id;
        self.focused_tab = tab_id;
        self.pane_hit_areas.clear();
        true
    }

    pub fn split_tab_ids(&self) -> Vec<ChatTabId> {
        let mut ids = Vec::new();
        if self.pane_tree.leaf_count() > 1 {
            self.pane_tree.leaf_ids(&mut ids);
        } else if let Some(tree) = &self.suspended_pane_tree {
            tree.leaf_ids(&mut ids);
        }
        ids
    }

    pub fn focus_pane(&mut self, tab_id: ChatTabId) -> bool {
        if self.pane_tree.contains(tab_id) && self.tab(tab_id).is_some() {
            self.focused_pane = tab_id;
            self.focused_tab = tab_id;
            true
        } else {
            false
        }
    }

    pub fn focus_next_tab(&mut self) -> bool {
        if self.tabs.is_empty() {
            return false;
        }
        let current = self
            .tabs
            .iter()
            .position(|tab| tab.id == self.focused_tab)
            .unwrap_or(0);
        let next = (current + 1) % self.tabs.len();
        let id = self.tabs[next].id;
        self.focus_tab(id)
    }

    pub fn focus_previous_tab(&mut self) -> bool {
        if self.tabs.is_empty() {
            return false;
        }
        let current = self
            .tabs
            .iter()
            .position(|tab| tab.id == self.focused_tab)
            .unwrap_or(0);
        let prev = if current == 0 {
            self.tabs.len() - 1
        } else {
            current - 1
        };
        let id = self.tabs[prev].id;
        self.focus_tab(id)
    }

    pub fn visible_pane_count(&self) -> usize {
        self.pane_tree.leaf_count()
    }

    pub fn is_tab_visible(&self, tab_id: ChatTabId) -> bool {
        self.pane_tree.contains(tab_id)
    }

    pub fn can_split(&self) -> bool {
        self.visible_pane_count() < MAX_VISIBLE_PANES
    }

    pub fn split_focused_with_tab(&mut self, tab_id: ChatTabId, focused_rect: Rect) -> bool {
        if self.tab(tab_id).is_none() {
            return false;
        }
        if self.pane_tree.leaf_count() == 1 && self.suspended_pane_tree.is_some() {
            self.restore_suspended_split();
        }
        if self.pane_tree.contains(tab_id) {
            return self.focus_pane(tab_id);
        }
        if !self.can_split() {
            return false;
        }

        let direction =
            if self.visible_pane_count() == 1 || focused_rect.width >= focused_rect.height {
                SplitDirection::Horizontal
            } else {
                SplitDirection::Vertical
            };

        let replaced = self
            .pane_tree
            .split_leaf(self.focused_pane, tab_id, direction);
        if replaced {
            self.focused_pane = tab_id;
            self.focused_tab = tab_id;
        }
        replaced
    }

    pub fn close_focused_tab(&mut self, replacement: ChatModel) -> Option<ChatTab> {
        let closing_id = self.focused_tab;
        if self.tabs.len() <= 1 {
            let tab = self.tabs.first_mut()?;
            tab.session_id = None;
            tab.shell_session_id = None;
            tab.shell_visible = false;
            tab.chat = replacement;
            self.focused_tab = tab.id;
            self.focused_pane = tab.id;
            self.pane_tree = PaneTree::Leaf(tab.id);
            self.suspended_pane_tree = None;
            self.suspended_focused_pane = None;
            self.tab_hit_areas.clear();
            self.pane_hit_areas.clear();
            return None;
        }

        let closing_full_overlay =
            self.pane_tree.leaf_count() == 1 && self.suspended_pane_tree.is_some();
        let tab_index = self.tabs.iter().position(|tab| tab.id == closing_id)?;
        let closed = self.tabs.remove(tab_index);
        let fallback_index = tab_index.min(self.tabs.len().saturating_sub(1));
        let fallback_id = self.tabs[fallback_index].id;

        let valid_ids = self.tab_ids();
        self.pane_tree.remove_leaf(closing_id, fallback_id);
        self.pane_tree.prune_missing(&valid_ids, fallback_id);
        if let Some(tree) = self.suspended_pane_tree.as_mut() {
            tree.remove_leaf(closing_id, fallback_id);
            tree.prune_missing(&valid_ids, fallback_id);
        }
        if self.suspended_focused_pane == Some(closing_id) {
            self.suspended_focused_pane = Some(fallback_id);
        }
        if self
            .suspended_pane_tree
            .as_ref()
            .is_some_and(|tree| tree.leaf_count() <= 1)
        {
            self.suspended_pane_tree = None;
            self.suspended_focused_pane = None;
        }
        if closing_full_overlay && self.suspended_pane_tree.is_some() {
            self.restore_suspended_split();
            return Some(closed);
        }
        if !self.pane_tree.contains(self.focused_pane) {
            self.focused_pane = fallback_id;
        }
        self.focused_tab = if self.pane_tree.contains(fallback_id) {
            fallback_id
        } else {
            self.focused_pane
        };
        if self.tab(self.focused_tab).is_none() {
            self.focused_tab = fallback_id;
            self.focused_pane = fallback_id;
            self.pane_tree = PaneTree::Leaf(fallback_id);
        }
        Some(closed)
    }

    pub fn layout(&mut self, area: Rect) -> PaneLayout {
        let mut panes = Vec::new();
        self.pane_tree.layout(area, &mut panes);
        panes.retain(|(tab_id, _)| self.tab(*tab_id).is_some());
        if panes.is_empty() {
            panes.push((self.focused_tab, area));
        }

        let collapse = panes.len() > 1
            && panes
                .iter()
                .any(|(_, rect)| rect.width < MIN_PANE_WIDTH || rect.height < MIN_PANE_HEIGHT);
        let visible = if collapse {
            vec![(self.focused_pane, area)]
        } else {
            panes
        };
        self.pane_hit_areas = visible
            .iter()
            .map(|(id, area)| HitArea {
                id: *id,
                area: *area,
            })
            .collect();
        if collapse {
            PaneLayout::Collapsed {
                tab_id: self.focused_pane,
                area,
            }
        } else {
            PaneLayout::Expanded(visible)
        }
    }

    pub fn focused_pane_rect(&self) -> Option<Rect> {
        self.pane_hit_areas
            .iter()
            .find(|hit| hit.id == self.focused_pane)
            .map(|hit| hit.area)
    }

    pub fn tab_at(&self, pos: Position) -> Option<ChatTabId> {
        self.tab_hit_areas
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| hit.id)
    }

    pub fn pane_at(&self, pos: Position) -> Option<ChatTabId> {
        self.pane_hit_areas
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| hit.id)
    }

    pub fn collapse_to_focused_pane(&mut self) {
        self.pane_tree = PaneTree::Leaf(self.focused_pane);
        self.focused_tab = self.focused_pane;
        self.suspended_pane_tree = None;
        self.suspended_focused_pane = None;
        self.pane_hit_areas.clear();
    }

    pub fn focus_spatial(&mut self, direction: SpatialDirection) -> bool {
        let Some(current) = self
            .pane_hit_areas
            .iter()
            .find(|hit| hit.id == self.focused_pane)
            .cloned()
        else {
            return false;
        };
        let current_center = rect_center(current.area);
        let mut best: Option<(ChatTabId, u32, u32)> = None;

        for hit in &self.pane_hit_areas {
            if hit.id == current.id {
                continue;
            }
            let center = rect_center(hit.area);
            let candidate = match direction {
                SpatialDirection::Left if center.0 < current_center.0 => Some((
                    current_center.0 - center.0,
                    axis_distance(current_center.1, center.1),
                )),
                SpatialDirection::Right if center.0 > current_center.0 => Some((
                    center.0 - current_center.0,
                    axis_distance(current_center.1, center.1),
                )),
                SpatialDirection::Up if center.1 < current_center.1 => Some((
                    current_center.1 - center.1,
                    axis_distance(current_center.0, center.0),
                )),
                SpatialDirection::Down if center.1 > current_center.1 => Some((
                    center.1 - current_center.1,
                    axis_distance(current_center.0, center.0),
                )),
                _ => None,
            };
            let Some((primary, secondary)) = candidate else {
                continue;
            };
            if best
                .as_ref()
                .is_none_or(|(_, best_primary, best_secondary)| {
                    (primary, secondary) < (*best_primary, *best_secondary)
                })
            {
                best = Some((hit.id, primary, secondary));
            }
        }

        let Some((tab_id, _, _)) = best else {
            return false;
        };
        self.focus_pane(tab_id)
    }

    fn suspend_current_split(&mut self) {
        if self.pane_tree.leaf_count() <= 1 {
            return;
        }
        self.suspended_focused_pane = Some(self.focused_pane);
        self.suspended_pane_tree = Some(self.pane_tree.clone());
    }

    fn restore_suspended_split(&mut self) -> bool {
        let Some(tree) = self.suspended_pane_tree.take() else {
            return false;
        };
        let fallback = tree.first_leaf().unwrap_or(self.focused_tab);
        let focus = self
            .suspended_focused_pane
            .take()
            .filter(|tab_id| tree.contains(*tab_id))
            .unwrap_or(fallback);
        self.pane_tree = tree;
        self.focused_pane = focus;
        self.focused_tab = focus;
        self.pane_hit_areas.clear();
        true
    }

    fn tab_ids(&self) -> Vec<ChatTabId> {
        self.tabs.iter().map(|tab| tab.id).collect()
    }
}

impl PaneTree {
    fn leaf_count(&self) -> usize {
        match self {
            PaneTree::Leaf(_) => 1,
            PaneTree::Split { first, second, .. } => first.leaf_count() + second.leaf_count(),
        }
    }

    fn contains(&self, tab_id: ChatTabId) -> bool {
        match self {
            PaneTree::Leaf(id) => *id == tab_id,
            PaneTree::Split { first, second, .. } => {
                first.contains(tab_id) || second.contains(tab_id)
            }
        }
    }

    fn first_leaf(&self) -> Option<ChatTabId> {
        match self {
            PaneTree::Leaf(id) => Some(*id),
            PaneTree::Split { first, .. } => first.first_leaf(),
        }
    }

    fn leaf_ids(&self, out: &mut Vec<ChatTabId>) {
        match self {
            PaneTree::Leaf(id) => out.push(*id),
            PaneTree::Split { first, second, .. } => {
                first.leaf_ids(out);
                second.leaf_ids(out);
            }
        }
    }

    fn split_leaf(
        &mut self,
        target: ChatTabId,
        new_tab_id: ChatTabId,
        direction: SplitDirection,
    ) -> bool {
        match self {
            PaneTree::Leaf(id) if *id == target => {
                *self = PaneTree::Split {
                    direction,
                    first: Box::new(PaneTree::Leaf(target)),
                    second: Box::new(PaneTree::Leaf(new_tab_id)),
                };
                true
            }
            PaneTree::Leaf(_) => false,
            PaneTree::Split { first, second, .. } => {
                first.split_leaf(target, new_tab_id, direction)
                    || second.split_leaf(target, new_tab_id, direction)
            }
        }
    }

    fn remove_leaf(&mut self, target: ChatTabId, fallback: ChatTabId) -> bool {
        match self {
            PaneTree::Leaf(id) if *id == target => {
                *id = fallback;
                true
            }
            PaneTree::Leaf(_) => false,
            PaneTree::Split { first, second, .. } => {
                if first.contains(target) {
                    if matches!(**first, PaneTree::Leaf(id) if id == target) {
                        *self = (**second).clone();
                        return true;
                    }
                    return first.remove_leaf(target, fallback);
                }
                if second.contains(target) {
                    if matches!(**second, PaneTree::Leaf(id) if id == target) {
                        *self = (**first).clone();
                        return true;
                    }
                    return second.remove_leaf(target, fallback);
                }
                false
            }
        }
    }

    fn prune_missing(&mut self, valid_ids: &[ChatTabId], fallback: ChatTabId) {
        match self {
            PaneTree::Leaf(id) => {
                if !valid_ids.contains(id) {
                    *id = fallback;
                }
            }
            PaneTree::Split { first, second, .. } => {
                first.prune_missing(valid_ids, fallback);
                second.prune_missing(valid_ids, fallback);
            }
        }
    }

    fn layout(&self, area: Rect, out: &mut Vec<(ChatTabId, Rect)>) {
        match self {
            PaneTree::Leaf(id) => out.push((*id, area)),
            PaneTree::Split {
                direction,
                first,
                second,
            } => {
                let (a, b) = split_rect(area, *direction);
                first.layout(a, out);
                second.layout(b, out);
            }
        }
    }
}

fn split_rect(area: Rect, direction: SplitDirection) -> (Rect, Rect) {
    match direction {
        SplitDirection::Horizontal => {
            let first_width = area.width / 2;
            let second_width = area.width.saturating_sub(first_width);
            (
                Rect {
                    width: first_width,
                    ..area
                },
                Rect {
                    x: area.x + first_width,
                    width: second_width,
                    ..area
                },
            )
        }
        SplitDirection::Vertical => {
            let first_height = area.height / 2;
            let second_height = area.height.saturating_sub(first_height);
            (
                Rect {
                    height: first_height,
                    ..area
                },
                Rect {
                    y: area.y + first_height,
                    height: second_height,
                    ..area
                },
            )
        }
    }
}

fn rect_center(rect: Rect) -> (u32, u32) {
    (
        rect.x as u32 + rect.width as u32 / 2,
        rect.y as u32 + rect.height as u32 / 2,
    )
}

fn axis_distance(a: u32, b: u32) -> u32 {
    a.max(b) - a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use kxai_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use kxai_core::tool::{ChatMessage, ToolDef};
    use std::sync::Arc;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, String> {
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: Vec::new(),
                token_usage: 0,
            })
        }
    }

    fn chat() -> ChatModel {
        ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
    }

    #[test]
    fn startup_has_one_blank_tab_and_pane() {
        let ws = ChatWorkspace::new(chat());

        assert_eq!(ws.tab_count(), 1);
        assert_eq!(ws.visible_pane_count(), 1);
        assert!(ws.focused_tab().unwrap().session_id.is_none());
    }

    #[test]
    fn first_split_places_new_pane_on_right() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());

        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));
        assert_eq!(
            ws.pane_tree(),
            &PaneTree::Split {
                direction: SplitDirection::Horizontal,
                first: Box::new(PaneTree::Leaf(first)),
                second: Box::new(PaneTree::Leaf(second)),
            }
        );

        let layout = match ws.layout(Rect::new(0, 0, 120, 30)) {
            PaneLayout::Expanded(layout) => layout,
            PaneLayout::Collapsed { .. } => panic!("layout should fit"),
        };
        assert_eq!(layout[0], (first, Rect::new(0, 0, 60, 30)));
        assert_eq!(layout[1], (second, Rect::new(60, 0, 60, 30)));
    }

    #[test]
    fn full_focus_suspends_and_restores_split_without_replacing_panes() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        let third = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));

        assert!(ws.focus_tab(third));
        assert_eq!(ws.visible_pane_count(), 1);
        assert_eq!(ws.pane_tree(), &PaneTree::Leaf(third));
        assert_eq!(ws.split_tab_ids(), vec![first, second]);

        assert!(ws.focus_tab(first));
        assert_eq!(ws.visible_pane_count(), 2);
        assert_eq!(
            ws.pane_tree(),
            &PaneTree::Split {
                direction: SplitDirection::Horizontal,
                first: Box::new(PaneTree::Leaf(first)),
                second: Box::new(PaneTree::Leaf(second)),
            }
        );
        assert_eq!(ws.focused_pane_tab_id(), first);
    }

    #[test]
    fn split_is_capped_at_four_visible_panes() {
        let mut ws = ChatWorkspace::new(chat());
        for _ in 0..3 {
            let id = ws.add_tab(None, chat());
            assert!(ws.split_focused_with_tab(id, Rect::new(0, 0, 120, 30)));
        }
        let overflow = ws.add_tab(None, chat());

        assert_eq!(ws.visible_pane_count(), 4);
        assert!(!ws.split_focused_with_tab(overflow, Rect::new(0, 0, 120, 30)));
        assert_eq!(ws.visible_pane_count(), 4);
    }

    #[test]
    fn spatial_focus_uses_rendered_pane_positions() {
        let mut ws = ChatWorkspace::new(chat());
        let right = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(right, Rect::new(0, 0, 120, 30)));
        ws.layout(Rect::new(0, 0, 120, 30));

        assert!(ws.focus_spatial(SpatialDirection::Left));
        assert_ne!(ws.focused_pane_tab_id(), right);
        assert!(ws.focus_spatial(SpatialDirection::Right));
        assert_eq!(ws.focused_pane_tab_id(), right);
    }

    #[test]
    fn small_terminal_collapses_to_focused_pane() {
        let mut ws = ChatWorkspace::new(chat());
        let second = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));

        assert!(matches!(
            ws.layout(Rect::new(0, 0, 80, 20)),
            PaneLayout::Collapsed { tab_id, .. } if tab_id == second
        ));
    }
}
