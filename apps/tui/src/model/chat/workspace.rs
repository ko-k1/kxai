use ratatui::layout::Rect;
use uuid::Uuid;

use super::ChatModel;
use super::layout::IdeLayout;

pub type ChatTabId = u64;

const MAX_VISIBLE_PANES: usize = 4;
pub const MIN_PANE_WIDTH: u16 = 50;
pub const MIN_PANE_HEIGHT: u16 = 12;

pub struct ChatTab {
    pub id: ChatTabId,
    pub session_id: Option<Uuid>,
    pub shell_session_id: Option<Uuid>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct SplitGroup {
    tab_ids: Vec<ChatTabId>,
    focus_mru: Vec<ChatTabId>,
    pane_tree: PaneTree,
}

impl SplitGroup {
    fn new(tab_ids: Vec<ChatTabId>, focused_pane: ChatTabId) -> Self {
        let pane_tree = balanced_pane_tree(&tab_ids);
        let mut group = Self {
            focus_mru: tab_ids.clone(),
            tab_ids,
            pane_tree,
        };
        group.record_focus(focused_pane);
        group
    }

    fn record_focus(&mut self, tab_id: ChatTabId) {
        self.focus_mru.retain(|id| *id != tab_id);
        self.focus_mru.push(tab_id);
    }

    fn reflow(&mut self) {
        let tab_ids = &self.tab_ids;
        self.focus_mru.retain(|id| tab_ids.contains(id));
        self.pane_tree = balanced_pane_tree(&self.tab_ids);
    }
}

pub struct ChatWorkspace {
    tabs: Vec<ChatTab>,
    focused_tab: ChatTabId,
    focused_pane: ChatTabId,
    next_tab_id: ChatTabId,
    full_view_tree: PaneTree,
    split_groups: Vec<SplitGroup>,
    active_group: Option<usize>,
    /// The terminal pane, sidebar, and region focus around the panes.
    pub ide: IdeLayout,
}

impl ChatWorkspace {
    pub fn new(chat: ChatModel) -> Self {
        let tab_id = 1;
        Self {
            tabs: vec![ChatTab {
                id: tab_id,
                session_id: None,
                shell_session_id: None,
                chat,
            }],
            focused_tab: tab_id,
            focused_pane: tab_id,
            next_tab_id: tab_id + 1,
            full_view_tree: PaneTree::Leaf(tab_id),
            split_groups: Vec::new(),
            active_group: None,
            ide: IdeLayout::default(),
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
        self.active_pane_tree()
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

        if let Some(group_index) = self.group_index_for_tab(tab_id) {
            self.active_group = Some(group_index);
            self.split_groups[group_index].record_focus(tab_id);
            self.focused_pane = tab_id;
            self.focused_tab = tab_id;
            return true;
        }

        self.active_group = None;
        self.full_view_tree = PaneTree::Leaf(tab_id);
        self.focused_pane = tab_id;
        self.focused_tab = tab_id;
        true
    }

    pub fn split_tab_groups(&self) -> Vec<Vec<ChatTabId>> {
        self.split_groups
            .iter()
            .map(|group| group.tab_ids.clone())
            .collect()
    }

    pub fn session_tab_groups(&self) -> Vec<Vec<ChatTabId>> {
        let split_groups = self.split_tab_groups();
        let grouped_tabs: Vec<_> = split_groups.iter().flatten().copied().collect();
        let mut groups: Vec<Vec<_>> = split_groups
            .into_iter()
            .map(|group| {
                group
                    .into_iter()
                    .filter(|tab_id| {
                        self.tab(*tab_id)
                            .is_some_and(|tab| tab.session_id.is_some())
                    })
                    .collect()
            })
            .filter(|group: &Vec<_>| !group.is_empty())
            .collect();
        for tab in self.tabs.iter().filter(|tab| tab.session_id.is_some()) {
            if !grouped_tabs.contains(&tab.id) {
                groups.push(vec![tab.id]);
            }
        }
        groups
    }

    pub fn session_tab_ids(&self) -> Vec<ChatTabId> {
        self.session_tab_groups().into_iter().flatten().collect()
    }

    pub fn focus_pane(&mut self, tab_id: ChatTabId) -> bool {
        if self.is_tab_visible(tab_id) && self.tab(tab_id).is_some() {
            if let Some(group_index) = self.active_group {
                self.split_groups[group_index].record_focus(tab_id);
            }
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
        self.active_group
            .map(|group_index| self.split_groups[group_index].tab_ids.len())
            .unwrap_or(1)
    }

    pub fn is_tab_visible(&self, tab_id: ChatTabId) -> bool {
        match self.active_group {
            Some(group_index) => self.split_groups[group_index].tab_ids.contains(&tab_id),
            None => self.focused_tab == tab_id,
        }
    }

    pub fn can_split(&self) -> bool {
        self.visible_pane_count() < MAX_VISIBLE_PANES
    }

    pub fn split_focused_with_tab(&mut self, tab_id: ChatTabId, _focused_rect: Rect) -> bool {
        if self.tab(tab_id).is_none() {
            return false;
        }
        if self.is_tab_visible(tab_id) {
            return self.focus_pane(tab_id);
        }
        if self.group_index_for_tab(tab_id).is_some() {
            return self.focus_tab(tab_id);
        }
        if !self.can_split() {
            return false;
        }

        if let Some(group_index) = self.active_group {
            let group = &mut self.split_groups[group_index];
            group.tab_ids.push(tab_id);
            group.record_focus(tab_id);
            group.reflow();
        } else {
            self.split_groups
                .push(SplitGroup::new(vec![self.focused_pane, tab_id], tab_id));
            self.active_group = Some(self.split_groups.len() - 1);
        }
        self.focused_pane = tab_id;
        self.focused_tab = tab_id;
        true
    }

    pub fn close_focused_tab(&mut self, replacement: ChatModel) -> Option<ChatTab> {
        let closing_id = self.focused_tab;
        if self.tabs.len() <= 1 {
            let tab = self.tabs.first_mut()?;
            tab.session_id = None;
            tab.shell_session_id = None;
            tab.chat = replacement;
            self.focused_tab = tab.id;
            self.focused_pane = tab.id;
            self.full_view_tree = PaneTree::Leaf(tab.id);
            self.split_groups.clear();
            self.active_group = None;
            return None;
        }

        let closing_group = self.group_index_for_tab(closing_id);
        let tab_index = self.tabs.iter().position(|tab| tab.id == closing_id)?;
        let closed = self.tabs.remove(tab_index);
        let fallback_index = tab_index.min(self.tabs.len().saturating_sub(1));
        let fallback_id = self.tabs[fallback_index].id;

        if let Some(group_index) = closing_group {
            let member_index = self.split_groups[group_index]
                .tab_ids
                .iter()
                .position(|tab_id| *tab_id == closing_id)
                .unwrap_or(0);
            self.split_groups[group_index]
                .tab_ids
                .retain(|tab_id| *tab_id != closing_id);

            if self.split_groups[group_index].tab_ids.len() >= 2 {
                let next_member = self.split_groups[group_index].tab_ids
                    [member_index.min(self.split_groups[group_index].tab_ids.len() - 1)];
                let group = &mut self.split_groups[group_index];
                group.reflow();
                group.record_focus(next_member);
                self.active_group = Some(group_index);
                self.focused_pane = next_member;
                self.focused_tab = next_member;
            } else {
                let remaining = self.split_groups[group_index].tab_ids.first().copied();
                self.split_groups.remove(group_index);
                self.active_group = None;
                self.focus_tab(remaining.unwrap_or(fallback_id));
            }
        } else {
            self.focus_tab(fallback_id);
        }
        Some(closed)
    }

    pub fn layout(&self, area: Rect) -> PaneLayout {
        let mut panes = Vec::new();
        self.active_pane_tree().layout(area, &mut panes);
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
        if collapse {
            PaneLayout::Collapsed {
                tab_id: self.focused_pane,
                area,
            }
        } else {
            PaneLayout::Expanded(visible)
        }
    }

    /// The one-cell gaps between visible split panes, where line separators
    /// go; empty when the panes collapse to one.
    pub fn pane_separators(&self, area: Rect) -> Vec<Rect> {
        if matches!(self.layout(area), PaneLayout::Collapsed { .. }) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.active_pane_tree().separators(area, &mut out);
        out
    }

    pub fn collapse_to_focused_pane(&mut self) {
        let Some(group_index) = self.active_group.take() else {
            return;
        };
        self.split_groups.remove(group_index);
        self.full_view_tree = PaneTree::Leaf(self.focused_pane);
        self.focused_tab = self.focused_pane;
    }

    pub fn focus_spatial(
        &mut self,
        direction: SpatialDirection,
        pane_hit_areas: &[(ChatTabId, Rect)],
    ) -> bool {
        let Some(current) = pane_hit_areas
            .iter()
            .find(|(id, _)| *id == self.focused_pane)
            .copied()
        else {
            return false;
        };
        let is_eligible = |(id, area): &(ChatTabId, Rect)| {
            *id != current.0
                && match direction {
                    SpatialDirection::Left => {
                        edges_meet(area.right(), current.1.left())
                            && area.top().max(current.1.top())
                                < area.bottom().min(current.1.bottom())
                    }
                    SpatialDirection::Right => {
                        edges_meet(current.1.right(), area.left())
                            && area.top().max(current.1.top())
                                < area.bottom().min(current.1.bottom())
                    }
                    SpatialDirection::Up => {
                        edges_meet(area.bottom(), current.1.top())
                            && area.left().max(current.1.left())
                                < area.right().min(current.1.right())
                    }
                    SpatialDirection::Down => {
                        edges_meet(current.1.bottom(), area.top())
                            && area.left().max(current.1.left())
                                < area.right().min(current.1.right())
                    }
                }
        };
        let candidate = self
            .active_group
            .and_then(|group_index| {
                self.split_groups[group_index]
                    .focus_mru
                    .iter()
                    .rev()
                    .find(|id| {
                        pane_hit_areas
                            .iter()
                            .any(|hit| hit.0 == **id && is_eligible(hit))
                    })
                    .copied()
            })
            .or_else(|| {
                pane_hit_areas
                    .iter()
                    .find(|hit| is_eligible(hit))
                    .map(|hit| hit.0)
            });

        let Some(tab_id) = candidate else {
            return false;
        };
        self.focus_pane(tab_id)
    }

    fn active_pane_tree(&self) -> &PaneTree {
        self.active_group
            .map(|group_index| &self.split_groups[group_index].pane_tree)
            .unwrap_or(&self.full_view_tree)
    }

    fn group_index_for_tab(&self, tab_id: ChatTabId) -> Option<usize> {
        self.split_groups
            .iter()
            .position(|group| group.tab_ids.contains(&tab_id))
    }
}

impl PaneTree {
    fn layout(&self, area: Rect, out: &mut Vec<(ChatTabId, Rect)>) {
        match self {
            PaneTree::Leaf(id) => out.push((*id, area)),
            PaneTree::Split {
                direction,
                first,
                second,
            } => {
                let (a, _, b) = split_rect(area, *direction);
                first.layout(a, out);
                second.layout(b, out);
            }
        }
    }

    fn separators(&self, area: Rect, out: &mut Vec<Rect>) {
        if let PaneTree::Split {
            direction,
            first,
            second,
        } = self
        {
            let (a, gap, b) = split_rect(area, *direction);
            if gap.width > 0 && gap.height > 0 {
                out.push(gap);
            }
            first.separators(a, out);
            second.separators(b, out);
        }
    }
}

fn balanced_pane_tree(tab_ids: &[ChatTabId]) -> PaneTree {
    let leaf = |index| Box::new(PaneTree::Leaf(tab_ids[index]));
    match tab_ids.len() {
        1 => PaneTree::Leaf(tab_ids[0]),
        2 => PaneTree::Split {
            direction: SplitDirection::Horizontal,
            first: leaf(0),
            second: leaf(1),
        },
        3 => PaneTree::Split {
            direction: SplitDirection::Horizontal,
            first: leaf(0),
            second: Box::new(PaneTree::Split {
                direction: SplitDirection::Vertical,
                first: leaf(1),
                second: leaf(2),
            }),
        },
        4 => PaneTree::Split {
            direction: SplitDirection::Vertical,
            first: Box::new(PaneTree::Split {
                direction: SplitDirection::Horizontal,
                first: leaf(0),
                second: leaf(1),
            }),
            second: Box::new(PaneTree::Split {
                direction: SplitDirection::Horizontal,
                first: leaf(2),
                second: leaf(3),
            }),
        },
        _ => panic!("split groups must contain one to four tabs"),
    }
}

/// Cells between two split panes, where the line separator is drawn.
pub const SPLIT_GAP: u16 = 1;

/// Halve `area`, leaving `SPLIT_GAP` cells between the halves for the line
/// separator. WHY a gap rather than borders: a full frame around every pane
/// costs two columns and two rows of transcript per pane; one shared line
/// costs a single cell.
fn split_rect(area: Rect, direction: SplitDirection) -> (Rect, Rect, Rect) {
    match direction {
        SplitDirection::Horizontal => {
            let gap = SPLIT_GAP.min(area.width);
            let first_width = area.width.saturating_sub(gap) / 2;
            let second_width = area.width.saturating_sub(first_width + gap);
            (
                Rect {
                    width: first_width,
                    ..area
                },
                Rect {
                    x: area.x + first_width,
                    width: gap,
                    ..area
                },
                Rect {
                    x: area.x + first_width + gap,
                    width: second_width,
                    ..area
                },
            )
        }
        SplitDirection::Vertical => {
            let gap = SPLIT_GAP.min(area.height);
            let first_height = area.height.saturating_sub(gap) / 2;
            let second_height = area.height.saturating_sub(first_height + gap);
            (
                Rect {
                    height: first_height,
                    ..area
                },
                Rect {
                    y: area.y + first_height,
                    height: gap,
                    ..area
                },
                Rect {
                    y: area.y + first_height + gap,
                    height: second_height,
                    ..area
                },
            )
        }
    }
}

/// Whether an edge ending at `end` meets one starting at `start`, directly
/// or across a split separator.
fn edges_meet(end: u16, start: u16) -> bool {
    start >= end && start - end <= SPLIT_GAP
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use koteli_core::tool::{ChatMessage, ToolDef};
    use std::sync::Arc;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    fn chat() -> ChatModel {
        ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
    }

    fn layout_hit_areas(ws: &ChatWorkspace, area: Rect) -> Vec<(ChatTabId, Rect)> {
        match ws.layout(area) {
            PaneLayout::Expanded(panes) => panes,
            PaneLayout::Collapsed { tab_id, area } => vec![(tab_id, area)],
        }
    }

    fn workspace_with_panes(
        count: usize,
        area: Rect,
    ) -> (ChatWorkspace, Vec<ChatTabId>, Vec<(ChatTabId, Rect)>) {
        let mut ws = ChatWorkspace::new(chat());
        let mut ids = vec![ws.focused_tab_id()];
        for _ in 1..count {
            let id = ws.add_tab(None, chat());
            assert!(ws.split_focused_with_tab(id, area));
            ids.push(id);
        }
        let pane_hit_areas = layout_hit_areas(&ws, area);
        (ws, ids, pane_hit_areas)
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
        // Column 59 is left for the line separator between the panes.
        assert_eq!(layout[0], (first, Rect::new(0, 0, 59, 30)));
        assert_eq!(layout[1], (second, Rect::new(60, 0, 60, 30)));
        assert_eq!(
            ws.pane_separators(Rect::new(0, 0, 120, 30)),
            vec![Rect::new(59, 0, 1, 30)]
        );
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
        assert_eq!(ws.split_tab_groups(), vec![vec![first, second]]);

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
    fn two_pane_spatial_focus_stops_at_outer_edges() {
        let (mut ws, ids, pane_hit_areas) = workspace_with_panes(2, Rect::new(0, 0, 120, 30));
        let (left, right) = (ids[0], ids[1]);

        for direction in [
            SpatialDirection::Up,
            SpatialDirection::Down,
            SpatialDirection::Right,
        ] {
            assert!(!ws.focus_spatial(direction, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), right);
        }
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), left);
        for direction in [
            SpatialDirection::Left,
            SpatialDirection::Up,
            SpatialDirection::Down,
        ] {
            assert!(!ws.focus_spatial(direction, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), left);
        }
        assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), right);
    }

    #[test]
    fn three_pane_spatial_focus_uses_only_shared_edges() {
        let (mut ws, ids, pane_hit_areas) = workspace_with_panes(3, Rect::new(0, 0, 120, 30));
        let (left, upper_right, lower_right) = (ids[0], ids[1], ids[2]);

        assert!(ws.focus_pane(upper_right));
        assert!(ws.focus_spatial(SpatialDirection::Down, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), lower_right);
        assert!(ws.focus_spatial(SpatialDirection::Up, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), upper_right);
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), left);
        assert!(!ws.focus_spatial(SpatialDirection::Up, &pane_hit_areas));
        assert!(!ws.focus_spatial(SpatialDirection::Down, &pane_hit_areas));

        assert!(ws.focus_pane(lower_right));
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), left);
    }

    #[test]
    fn t_junction_uses_most_recently_focused_neighbor() {
        let (mut ws, ids, pane_hit_areas) = workspace_with_panes(3, Rect::new(0, 0, 120, 30));
        let (left, upper_right, lower_right) = (ids[0], ids[1], ids[2]);

        for right in [upper_right, lower_right] {
            assert!(ws.focus_pane(right));
            assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), left);
            assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), right);
        }
    }

    #[test]
    fn four_pane_spatial_focus_never_jumps_diagonally() {
        let (mut ws, ids, pane_hit_areas) = workspace_with_panes(4, Rect::new(0, 0, 120, 40));
        let (upper_left, upper_right, lower_left, lower_right) = (ids[0], ids[1], ids[2], ids[3]);

        for (from, direction, to) in [
            (upper_left, SpatialDirection::Right, upper_right),
            (upper_left, SpatialDirection::Down, lower_left),
            (upper_right, SpatialDirection::Left, upper_left),
            (upper_right, SpatialDirection::Down, lower_right),
            (lower_left, SpatialDirection::Right, lower_right),
            (lower_left, SpatialDirection::Up, upper_left),
            (lower_right, SpatialDirection::Left, lower_left),
            (lower_right, SpatialDirection::Up, upper_right),
        ] {
            assert!(ws.focus_pane(from));
            assert!(ws.focus_spatial(direction, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), to);
        }

        for (pane, direction) in [
            (upper_left, SpatialDirection::Left),
            (upper_left, SpatialDirection::Up),
            (upper_right, SpatialDirection::Right),
            (upper_right, SpatialDirection::Up),
            (lower_left, SpatialDirection::Left),
            (lower_left, SpatialDirection::Down),
            (lower_right, SpatialDirection::Right),
            (lower_right, SpatialDirection::Down),
        ] {
            assert!(ws.focus_pane(pane));
            assert!(!ws.focus_spatial(direction, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), pane);
        }
    }

    #[test]
    fn spatial_focus_is_stable_across_odd_and_even_heights() {
        let (mut ws, ids, _) = workspace_with_panes(3, Rect::new(0, 0, 120, 25));
        let (left, upper_right) = (ids[0], ids[1]);

        for height in [25, 26, 27] {
            let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, height));
            assert_eq!(pane_hit_areas.len(), 3);
            assert!(ws.focus_pane(upper_right));
            assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), left);
            assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), upper_right);
        }
    }

    #[test]
    fn collapsed_layout_disables_every_spatial_move() {
        let (mut ws, _, pane_hit_areas) = workspace_with_panes(3, Rect::new(0, 0, 80, 20));
        let focused = ws.focused_pane_tab_id();

        for direction in [
            SpatialDirection::Left,
            SpatialDirection::Down,
            SpatialDirection::Up,
            SpatialDirection::Right,
        ] {
            assert!(!ws.focus_spatial(direction, &pane_hit_areas));
            assert_eq!(ws.focused_pane_tab_id(), focused);
        }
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

    #[test]
    fn independent_groups_restore_and_do_not_duplicate_members() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));

        let third = ws.add_and_focus_tab(None, chat());
        let fourth = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30)));
        assert_eq!(
            ws.split_tab_groups(),
            vec![vec![first, second], vec![third, fourth]]
        );

        assert!(ws.focus_tab(first));
        assert_eq!(ws.focused_pane_tab_id(), first);
        assert_eq!(ws.visible_pane_count(), 2);

        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 30)));
        assert_eq!(ws.focused_pane_tab_id(), third);
        assert_eq!(ws.visible_pane_count(), 2);
        assert_eq!(
            ws.split_tab_groups(),
            vec![vec![first, second], vec![third, fourth]]
        );

        let fifth = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(fifth, Rect::new(0, 0, 120, 30)));
        assert_eq!(
            ws.split_tab_groups(),
            vec![vec![first, second], vec![third, fourth, fifth]]
        );

        let sixth = ws.add_tab(None, chat());
        assert!(ws.focus_tab(first));
        assert!(ws.split_focused_with_tab(sixth, Rect::new(0, 0, 120, 30)));
        assert_eq!(
            ws.split_tab_groups(),
            vec![vec![first, second, sixth], vec![third, fourth, fifth]]
        );

        let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, 30));
        assert!(ws.focus_pane(second));
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), first);

        assert!(ws.focus_tab(fifth));
        let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, 30));
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), third);

        assert!(ws.focus_tab(first));
        let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, 30));
        assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), second);

        assert!(ws.focus_tab(third));
        let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, 30));
        assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), fifth);
    }

    #[test]
    fn three_and_four_pane_layouts_are_balanced_in_member_order() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        let third = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 40)));
        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 40)));

        assert_eq!(
            ws.layout(Rect::new(0, 0, 120, 40)),
            PaneLayout::Expanded(vec![
                (first, Rect::new(0, 0, 59, 40)),
                (second, Rect::new(60, 0, 60, 19)),
                (third, Rect::new(60, 20, 60, 20)),
            ])
        );

        let fourth = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 40)));
        assert_eq!(
            ws.layout(Rect::new(0, 0, 120, 40)),
            PaneLayout::Expanded(vec![
                (first, Rect::new(0, 0, 59, 19)),
                (second, Rect::new(60, 0, 60, 19)),
                (third, Rect::new(0, 20, 59, 20)),
                (fourth, Rect::new(60, 20, 60, 20)),
            ])
        );
    }

    #[test]
    fn closing_a_pane_reflows_for_the_remaining_count() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        let third = ws.add_tab(None, chat());
        let fourth = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 40)));
        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 40)));
        assert!(ws.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 40)));
        assert!(ws.focus_pane(second));

        assert_eq!(ws.close_focused_tab(chat()).unwrap().id, second);
        assert_eq!(ws.split_tab_groups(), vec![vec![first, third, fourth]]);
        assert!(!ws.split_groups[0].focus_mru.contains(&second));
        assert_eq!(
            ws.layout(Rect::new(0, 0, 120, 40)),
            PaneLayout::Expanded(vec![
                (first, Rect::new(0, 0, 59, 40)),
                (third, Rect::new(60, 0, 60, 19)),
                (fourth, Rect::new(60, 20, 60, 20)),
            ])
        );
        assert_eq!(ws.focused_pane_tab_id(), third);
        let pane_hit_areas = layout_hit_areas(&ws, Rect::new(0, 0, 120, 40));
        assert!(ws.focus_spatial(SpatialDirection::Left, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), first);
        assert!(ws.focus_spatial(SpatialDirection::Right, &pane_hit_areas));
        assert_eq!(ws.focused_pane_tab_id(), third);
    }

    #[test]
    fn closing_two_pane_group_member_dissolves_the_group() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));

        assert_eq!(ws.close_focused_tab(chat()).unwrap().id, second);
        assert!(ws.split_tab_groups().is_empty());
        assert_eq!(ws.focused_tab_id(), first);
        assert_eq!(ws.visible_pane_count(), 1);
    }

    #[test]
    fn unsplit_dissolves_only_the_active_group_and_is_a_standalone_no_op() {
        let mut ws = ChatWorkspace::new(chat());
        let first = ws.focused_tab_id();
        let second = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 30)));
        let third = ws.add_and_focus_tab(None, chat());
        let fourth = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30)));

        ws.collapse_to_focused_pane();
        assert_eq!(ws.split_tab_groups(), vec![vec![first, second]]);
        assert_eq!(ws.focused_tab_id(), fourth);
        assert_eq!(ws.visible_pane_count(), 1);

        ws.collapse_to_focused_pane();
        assert_eq!(ws.split_tab_groups(), vec![vec![first, second]]);
        assert!(ws.focus_tab(first));
        assert_eq!(ws.visible_pane_count(), 2);
        assert_eq!(ws.focused_pane_tab_id(), first);

        assert!(ws.focus_tab(third));
        assert_eq!(ws.visible_pane_count(), 1);
    }

    #[test]
    fn stacked_panes_still_collapse_below_minimum_height() {
        let mut ws = ChatWorkspace::new(chat());
        let second = ws.add_tab(None, chat());
        let third = ws.add_tab(None, chat());
        assert!(ws.split_focused_with_tab(second, Rect::new(0, 0, 120, 40)));
        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 40)));

        assert!(matches!(
            ws.layout(Rect::new(0, 0, 120, 20)),
            PaneLayout::Collapsed { tab_id, .. } if tab_id == third
        ));
    }

    #[test]
    fn session_tab_ids_uses_group_first_order_after_split() {
        let first_session = Uuid::now_v7();
        let mut ws = ChatWorkspace::new(chat());
        ws.tabs_mut()[0].session_id = Some(first_session);
        let first = ws.focused_tab_id();
        let hidden = ws.add_tab(Some(Uuid::now_v7()), chat());
        let third = ws.add_tab(Some(Uuid::now_v7()), chat());

        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 30)));
        assert!(ws.focus_tab(hidden));

        assert_eq!(
            ws.session_tab_groups(),
            vec![vec![first, third], vec![hidden]]
        );
        assert_eq!(ws.session_tab_ids(), vec![first, third, hidden]);
    }

    #[test]
    fn session_tab_ids_excludes_blank_tabs_from_numbering() {
        let mut ws = ChatWorkspace::new(chat());
        let _first = ws.focused_tab_id();
        let blank = ws.add_tab(None, chat());
        let third = ws.add_tab(Some(Uuid::now_v7()), chat());

        assert!(ws.split_focused_with_tab(third, Rect::new(0, 0, 120, 30)));
        assert!(ws.focus_tab(blank));

        assert_eq!(ws.session_tab_groups(), vec![vec![third]]);
        assert_eq!(ws.session_tab_ids(), vec![third]);
    }
}
