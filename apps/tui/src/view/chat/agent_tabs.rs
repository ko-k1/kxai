//! Agent tabs: once a chat's session has agents, its own tab (`main`, as
//! other harnesses name the agent the user talks to) and one per agent sit
//! right-aligned on the composer's top row, and the agent a tab picks shows
//! in the transcript's place.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::app::{AgentTabHitArea, ChatPaneRenderState};
use crate::markdown::str_display_width;
use crate::model::chat::ChatModel;
use crate::model::graph::{GraphNode, GraphNodeState, is_working};
use crate::theme::*;
use crate::view::tasks::{middle_fit, pane_lines, state_color};

use super::shimmer::{WaveColors, thinking_colors, wave_spans};

/// Most columns an agent's title takes on its tab.
const TAB_TITLE_WIDTH: usize = 16;

/// The chat's own tab.
const MAIN_TAB: &str = "main";

/// What the agent view says under a tool call that waits for a decision:
/// the chat's keys do not answer it, the graph's pane does.
const APPROVAL_HINT: &str = "  Approve or deny it in the graph (Ctrl+G)";

/// One tab: the chat's own, `main` (`node` is `None`), or an agent's.
struct Tab<'a> {
    node: Option<&'a GraphNode>,
    title: String,
    /// What the tab is doing, which picks its colours.
    state: TabState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabState {
    /// At work: its title shimmers.
    Working,
    /// Stopped until a human answers it.
    NeedsYou,
    Done,
    Failed,
    /// Neither working nor finished: a chat between turns, or a coordinator
    /// waiting for its sub-agents.
    Idle,
}

impl TabState {
    /// The mark after the title, with its colour.
    fn mark(self) -> Option<(&'static str, Color)> {
        match self {
            Self::NeedsYou => Some(("!", theme().warn)),
            Self::Done => Some(("✓", theme().success)),
            Self::Failed => Some(("✗", theme().error)),
            Self::Working | Self::Idle => None,
        }
    }
}

impl Tab<'_> {
    fn agent_id(&self) -> Option<&str> {
        self.node.map(|node| node.id.as_str())
    }

    /// Columns it takes: a space, the title, the mark after a space, and a
    /// closing space.
    fn width(&self) -> usize {
        let mark = self
            .state
            .mark()
            .map_or(0, |(mark, _)| 1 + str_display_width(mark));
        str_display_width(&self.title) + mark + 2
    }

    fn is_live(&self) -> bool {
        matches!(self.state, TabState::Working | TabState::NeedsYou)
    }
}

fn agent_tab(node: &GraphNode) -> Tab<'_> {
    let state = if node.waits_for_human() {
        TabState::NeedsYou
    } else if is_working(node) {
        TabState::Working
    } else {
        match node.state {
            GraphNodeState::Completed => TabState::Done,
            GraphNodeState::Failed => TabState::Failed,
            GraphNodeState::Thinking | GraphNodeState::ToolCalling => TabState::Idle,
        }
    };
    Tab {
        node: Some(node),
        // WHY the middle: sibling workers' titles often share a start.
        title: middle_fit(&node.title(), TAB_TITLE_WIDTH),
        state,
    }
}

fn main_tab(chat: &ChatModel) -> Tab<'static> {
    let state = if chat.pending_confirmation.is_some() {
        TabState::NeedsYou
    } else if chat.agent_busy {
        TabState::Working
    } else {
        TabState::Idle
    };
    Tab {
        node: None,
        title: MAIN_TAB.to_string(),
        state,
    }
}

/// The agent of `agents` the chat shows in its transcript's place, if it
/// is still among them.
pub(super) fn viewed_agent<'a>(
    chat: &ChatModel,
    agents: &[&'a GraphNode],
) -> Option<&'a GraphNode> {
    let view = chat.viewed_agent.as_ref()?;
    agents.iter().copied().find(|node| node.id == view.id)
}

/// The tabs that fit in `width` columns, as indexes in display order, and
/// how many were left out. `main` and the shown agent's tab come first,
/// then agents at work or waiting for a human, then finished ones, newest
/// first within each.
fn fit(tabs: &[Tab<'_>], viewed: Option<&str>, width: usize) -> (Vec<usize>, usize) {
    let total: usize = tabs.iter().map(Tab::width).sum();
    if total <= width {
        return ((0..tabs.len()).collect(), 0);
    }
    let mut order = vec![0];
    order.extend(
        tabs.iter()
            .position(|tab| viewed.is_some() && tab.agent_id() == viewed),
    );
    let newest_first = (1..tabs.len()).rev();
    order.extend(newest_first.clone().filter(|&at| tabs[at].is_live()));
    order.extend(newest_first.filter(|&at| !tabs[at].is_live()));
    // WHY the count of every tab: the label's width must not depend on how
    // many it finally hides.
    let mut used = more_label(tabs.len()).chars().count();
    let mut shown: Vec<usize> = Vec::new();
    for at in order {
        if shown.contains(&at) {
            continue;
        }
        // WHY stop at the first that misses: a narrower tab further down
        // would jump the order the tabs are kept in.
        if used + tabs[at].width() > width {
            break;
        }
        used += tabs[at].width();
        shown.push(at);
    }
    shown.sort_unstable();
    let hidden = tabs.len() - shown.len();
    (shown, hidden)
}

/// The label that counts tabs left out.
fn more_label(hidden: usize) -> String {
    format!(" +{hidden} ")
}

/// A tab's spans: its title and its mark, with no background of their own:
/// the tabs read as text on the composer. The tab shown is all accent: its
/// title in the accent (a white band sweeping over it while it works) and
/// underlined in the accent. A working tab not shown runs the chat's own
/// thinking shimmer; the rest are muted. Marks keep their state colours.
fn tab_spans(tab: &Tab<'_>, chosen: bool, phase: f64) -> Vec<Span<'static>> {
    let title = if chosen {
        // WHY its own colour: an underline otherwise follows the text, and
        // a working tab's text sweeps from the accent to the text colour.
        Style::default()
            .add_modifier(Modifier::UNDERLINED)
            .underline_color(theme().accent)
    } else {
        Style::default()
    };
    let mut spans = vec![Span::raw(" ")];
    if tab.state == TabState::Working {
        // WHY per tab: each working tab runs its own sweep, so every one of
        // them shows that it works, however many tabs sit between them.
        let run_len = tab.title.chars().count();
        spans.extend(wave_spans(
            &tab.title,
            phase,
            (0, run_len),
            // WHY the accent on the shown tab only: one accent marks where
            // you are; the rest look like the chat's own thinking.
            if chosen {
                WaveColors {
                    dim: theme().accent,
                    bright: theme().text,
                }
            } else {
                thinking_colors()
            },
            title,
        ));
    } else {
        // WHY the accent before the waiting colour: the tab shown is the
        // accent's whole; its `!` mark still says it waits.
        let fg = match tab.state {
            _ if chosen => theme().accent,
            TabState::NeedsYou => theme().warn,
            _ => theme().muted_light,
        };
        spans.push(Span::styled(tab.title.clone(), title.fg(fg)));
    }
    if let Some((mark, color)) = tab.state.mark() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(mark, Style::default().fg(color)));
    }
    spans.push(Span::raw(" "));
    spans
}

/// Draws the agent tabs on the composer's top row, right-aligned, and
/// records where each landed. Nothing is drawn until the chat's session has
/// an agent, so a chat that delegates nothing looks as it always did.
pub(super) fn render_agent_tabs(
    f: &mut Frame,
    chat: &ChatModel,
    agents: &[&GraphNode],
    pane_render: &mut ChatPaneRenderState,
    composer: Rect,
    phase: f64,
) {
    pane_render.agent_tabs.clear();
    // WHY three rows: the tabs take the composer's top row, which is blank
    // padding only when the draft and the label rows sit below it.
    if agents.is_empty() || composer.height < 3 {
        return;
    }
    let left = composer
        .x
        .saturating_add(super::overlays::COMPOSER_TEXT_INDENT);
    let right = composer.right().saturating_sub(1);
    let width = right.saturating_sub(left) as usize;

    let viewed = viewed_agent(chat, agents).map(|node| node.id.as_str());
    let mut tabs = vec![main_tab(chat)];
    tabs.extend(agents.iter().map(|node| agent_tab(node)));
    let (shown, hidden) = fit(&tabs, viewed, width);
    if shown.is_empty() {
        return;
    }

    let more = (hidden > 0).then(|| more_label(hidden));
    let used = shown.iter().map(|&at| tabs[at].width()).sum::<usize>()
        + more.as_ref().map_or(0, |label| label.chars().count());
    let mut x = right.saturating_sub(used as u16);
    let row = composer.y;
    if let Some(label) = more {
        let line = Line::from(Span::styled(
            label.clone(),
            Style::default().fg(theme().muted),
        ));
        f.buffer_mut()
            .set_line(x, row, &line, label.chars().count() as u16);
        x = x.saturating_add(label.chars().count() as u16);
    }
    let hovered_at = pane_render.hovered_position;
    for at in shown {
        let tab = &tabs[at];
        let tab_width = tab.width() as u16;
        let area = Rect::new(x, row, tab_width, 1);
        let chosen = tab.agent_id() == viewed;
        let line = Line::from(tab_spans(tab, chosen, phase));
        f.buffer_mut().set_line(x, row, &line, tab_width);
        // A hovered tab brightens its text, as a tool call's fold row does.
        if hovered_at.is_some_and(|position: Position| area.contains(position)) {
            super::transcript::brighten_text(f.buffer_mut(), x, row, tab_width);
        }
        pane_render.agent_tabs.push(AgentTabHitArea {
            agent: tab.agent_id().map(str::to_string),
            area,
        });
        x = x.saturating_add(tab_width);
    }
}

/// Draws `node` in the transcript's place: its title, state, and metrics,
/// then everything it did, kept at its newest entry unless scrolled back.
pub(super) fn render_agent_view(f: &mut Frame, area: Rect, chat: &mut ChatModel, node: &GraphNode) {
    if area.is_empty() {
        return;
    }
    let width = area.width as usize;
    let metrics = node.metrics.detail();
    let hint = node
        .steer_actions()
        .ask
        .then_some("Ctrl+G opens the graph, where you can steer it");
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2 + u16::from(metrics.is_some())),
            Constraint::Min(1),
            Constraint::Length(u16::from(hint.is_some())),
        ])
        .split(area);

    let mut head = vec![
        Line::from(Span::styled(
            middle_fit(&node.title(), width),
            Style::default()
                .fg(theme().text)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled(
                format!(" {} ", node.state_text()),
                Style::default()
                    .fg(Color::Black)
                    .bg(state_color(node))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " {} · agent {}",
                    node.label,
                    node.id
                        .trim_start_matches("agent-")
                        .get(..8)
                        .unwrap_or(&node.id)
                ),
                Style::default().fg(theme().muted),
            ),
        ]),
    ];
    head.extend(metrics.map(|metrics| {
        Line::from(Span::styled(
            middle_fit(&metrics, width),
            Style::default().fg(theme().muted),
        ))
    }));
    f.render_widget(Paragraph::new(head), sections[0]);

    let lines = pane_lines(node, width, APPROVAL_HINT);
    let bottom = lines.len().saturating_sub(sections[1].height as usize);
    // WHY here: only a frame knows how far back there is to scroll, so the
    // wheel cannot push the view past the timeline's first row.
    let scroll_back = chat.viewed_agent.as_mut().map_or(0, |view| {
        view.scroll_back = view.scroll_back.min(bottom);
        view.scroll_back
    });
    let top = bottom - scroll_back;
    f.render_widget(
        Paragraph::new(lines).scroll((top.min(u16::MAX as usize) as u16, 0)),
        sections[1],
    );
    if let Some(hint) = hint {
        f.render_widget(
            Paragraph::new(Span::styled(
                middle_fit(hint, width),
                Style::default().fg(theme().muted),
            )),
            sections[2],
        );
    }
}

#[cfg(test)]
mod tests;
