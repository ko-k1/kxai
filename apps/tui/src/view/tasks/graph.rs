//! The agent canvas: cards with ports and elbow wires on a pannable canvas,
//! and the agent pane beside it.

use std::collections::HashSet;

use koteli_protocol::TaskSummary;
use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::App;
use crate::model::Mode;
use crate::model::graph::canvas::{self, CARD_WIDTH, CanvasLayout, PORT_ROW, PlacedCard};
use crate::model::graph::{
    GraphAreas, GraphNode, GraphNodeState, GraphScope, RootState, SessionRoot, TimelineEntry,
};
use crate::render::{RenderedLine, active_profile, push_grapheme, wrap_words};
use crate::theme::*;

/// The pane's widest share of the screen, and its most columns.
const PANE_MAX_WIDTH: u16 = 56;
/// Rows the composer may grow to.
const COMPOSER_MAX_ROWS: u16 = 4;

pub(crate) fn state_color(node: &GraphNode) -> Color {
    if node.waits_for_human() {
        return theme().warn;
    }
    match node.state {
        GraphNodeState::Thinking | GraphNodeState::ToolCalling => theme().accent,
        GraphNodeState::Completed => theme().success,
        GraphNodeState::Failed => theme().error,
    }
}

fn state_text(node: &GraphNode) -> &'static str {
    node.state_text()
}

fn control_text(mode: AgentControlMode) -> &'static str {
    match mode {
        AgentControlMode::Running => "Working on its own",
        AgentControlMode::Interrupting => "Stopping at its next step…",
        AgentControlMode::Paused => "Paused — waiting for you",
        AgentControlMode::Controlled => "You are in control",
        AgentControlMode::Awaiting => "Waiting for your decision or instruction",
    }
}

/// Width of a string as the terminal in use draws it.
fn text_width(text: &str) -> usize {
    let profile = active_profile();
    text.graphemes(true).map(|g| profile.width(g)).sum()
}

/// Fits `text` into `width` cells by cutting from the middle, so sibling
/// workers keep the ends that tell them apart.
pub(crate) fn middle_fit(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".chars().take(width).collect();
    }
    let profile = active_profile();
    let graphemes: Vec<&str> = text.graphemes(true).collect();
    let budget = width - 1;
    let (mut head, mut tail) = (String::new(), Vec::new());
    let (mut used, mut front, mut back) = (0usize, 0usize, graphemes.len());
    while front < back {
        let take_front = used < budget.div_ceil(2) || tail.len() > head.len();
        let grapheme = if take_front {
            graphemes[front]
        } else {
            graphemes[back - 1]
        };
        let cost = profile.width(grapheme);
        if used + cost > budget {
            break;
        }
        used += cost;
        if take_front {
            head.push_str(grapheme);
            front += 1;
        } else {
            tail.push(grapheme);
            back -= 1;
        }
    }
    tail.reverse();
    format!("{head}…{}", tail.concat())
}

/// Draws world-positioned text clipped to the canvas.
struct Painter<'a> {
    buf: &'a mut Buffer,
    clip: Rect,
    offset: (i32, i32),
}

impl Painter<'_> {
    fn put(&mut self, (x, y): (i32, i32), text: &str, style: Style) {
        let row = i32::from(self.clip.y) + y - self.offset.1;
        if row < i32::from(self.clip.y) || row >= i32::from(self.clip.bottom()) {
            return;
        }
        let profile = active_profile();
        let mut column = i32::from(self.clip.x) + x - self.offset.0;
        for grapheme in text.graphemes(true) {
            let shown = profile.display(grapheme);
            let width = profile.width(grapheme) as i32;
            if column >= i32::from(self.clip.right()) {
                break;
            }
            if column >= i32::from(self.clip.x) && column + width <= i32::from(self.clip.right()) {
                self.buf
                    .set_stringn(column as u16, row as u16, &shown, width as usize, style);
            }
            column += width;
        }
    }
}

fn graph_scope(app: &App) -> GraphScope {
    match app.mode {
        Mode::Graph(scope) => scope,
        _ => GraphScope::All,
    }
}

/// The chat sessions this client runs, and those whose turn is running.
/// Another client's chat is known here only through its tasks.
#[derive(Default)]
struct LocalChats {
    open: HashSet<String>,
    busy: HashSet<String>,
}

fn local_chats(app: &App) -> LocalChats {
    let mut chats = LocalChats::default();
    let Some(workspace) = app.chat.workspace.as_ref() else {
        return chats;
    };
    for tab in workspace.tabs() {
        if let Some(id) = tab.chat.conversation_id() {
            chats.open.insert(id.to_string());
            if tab.chat.agent_busy {
                chats.busy.insert(id.to_string());
            }
        }
    }
    chats
}

/// What a session's chat agent is doing, from the daemon's turn events and
/// its open work.
fn root_state(root: &SessionRoot, chats: &LocalChats) -> (&'static str, Color) {
    // WHY: a chat this client runs is busy the moment it sends, a beat
    // before the daemon's start event arrives.
    let state = if chats.busy.contains(&root.session) {
        RootState::TurnRunning
    } else {
        root.state()
    };
    let color = match state {
        RootState::TurnRunning | RootState::Working => theme().accent,
        RootState::TurnFailed => theme().error,
        RootState::AwaitingApproval | RootState::Interrupted => theme().warn,
        RootState::Idle => theme().muted,
    };
    (state.label(), color)
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

pub fn draw_graph(f: &mut Frame, area: Rect, app: &mut App) {
    let scope = graph_scope(app);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(area);
    let pane_open = app.task.list.graph.pane.is_some();
    let columns = if pane_open {
        let pane_width = (rows[0].width / 2).min(PANE_MAX_WIDTH);
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(pane_width)])
            .split(rows[0])
    } else {
        Layout::default()
            .constraints([Constraint::Min(1)])
            .split(rows[0])
    };

    let pane_focused = app
        .task
        .list
        .graph
        .pane
        .as_ref()
        .is_some_and(|pane| pane.focused);
    let title = match scope {
        GraphScope::All => " Agents · every session ".to_string(),
        GraphScope::Task(task_id) => {
            let task_id = task_id.to_string();
            format!(
                " Agents · task {} ",
                short(task_id.trim_start_matches("task-"))
            )
        }
        GraphScope::Session(session) => {
            let session = session.to_string();
            let root = app
                .task
                .list
                .graph
                .root(&crate::model::graph::session_root_id(&session))
                .unwrap_or_default();
            format!(
                " Session {} · {} ",
                short(&session),
                middle_fit(&root.display_title(), 40)
            )
        }
    };
    // WHY: the canvas has no frame; its title row alone names the scope, and
    // its colour shows whether the canvas or the pane has focus.
    let canvas_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(columns[0]);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title,
            Style::default()
                .fg(if pane_focused {
                    theme().muted
                } else {
                    theme().accent
                })
                .add_modifier(Modifier::BOLD),
        ))),
        canvas_rows[0],
    );
    let canvas_area = canvas_rows[1];
    let pane_area = pane_open.then(|| columns[1]);
    app.task.list.graph.areas = GraphAreas {
        canvas: canvas_area,
        pane: pane_area,
    };

    draw_canvas(f, canvas_area, app, scope);
    if let Some(pane_area) = pane_area {
        draw_pane(f, pane_area, app);
    }
    draw_hints(f, rows[1], app);
}

fn draw_canvas(f: &mut Frame, area: Rect, app: &mut App, scope: GraphScope) {
    let chats = local_chats(app);
    let graph = &mut app.task.list.graph;
    if !graph.has_nodes(scope) {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if scope.task().is_some() {
                    "  No agents yet for this task."
                } else {
                    "  No agents yet. They appear when a chat delegates work."
                },
                Style::default().fg(theme().muted),
            ))),
            area,
        );
        return;
    }
    let state = graph.canvas_mut(scope).clone();
    let layout = canvas::arrange(graph, scope, &state);
    let selected = graph.selected.clone();
    let mut painter = Painter {
        buf: f.buffer_mut(),
        clip: area,
        offset: state.offset,
    };
    draw_wires(&mut painter, graph, &layout);
    let mut order: Vec<&PlacedCard> = layout
        .cards
        .iter()
        .filter(|card| Some(&card.id) != selected.as_ref())
        .collect();
    order.extend(
        layout
            .cards
            .iter()
            .filter(|card| Some(&card.id) == selected.as_ref()),
    );
    let dragging = match &state.drag {
        Some(canvas::Drag::Card {
            id, moved: true, ..
        }) => Some(id.as_str()),
        _ => None,
    };
    for card in order {
        let face = match graph.node(&card.id) {
            Some(node) => agent_face(node),
            None => match graph.root(&card.id) {
                Some(root) => root_face(&root, &chats),
                None => continue,
            },
        };
        let has_children = layout.edges.iter().any(|(parent, _)| parent == &card.id);
        let selected = selected.as_deref() == Some(card.id.as_str());
        draw_card(
            &mut painter,
            card,
            &face,
            selected,
            dragging == Some(card.id.as_str()),
            has_children,
        );
    }
}

/// What a card shows, for an agent or a session's root.
struct CardFace {
    title: String,
    tag: String,
    tag_color: Color,
    color: Color,
    /// Waiting for a human: a bold border in the state's color.
    alert: bool,
    /// The border takes the state's color (waiting or failed).
    tinted: bool,
    state: String,
    /// The steering mode beside the state, when not the default.
    mode: Option<String>,
    /// Tokens and run time, right of the state when they fit.
    metrics: Option<String>,
    latest: String,
    counts: String,
    /// Root cards hang from nothing and draw no `parent` port.
    has_parent: bool,
}

fn agent_face(node: &GraphNode) -> CardFace {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let settled = node.is_settled();
    CardFace {
        title: node.title(),
        tag: node.label.clone(),
        tag_color: theme().success,
        color: state_color(node),
        alert: node.waits_for_human(),
        tinted: node.waits_for_human() || node.state == GraphNodeState::Failed,
        state: state_text(node).to_string(),
        mode: (node.steerable && !settled && node.control != AgentControlMode::Running)
            .then(|| node.control.as_str().to_string()),
        metrics: node.metrics.summary(),
        latest: node
            .latest_line()
            .map(|line| line.replace(['\n', '\r', '\t'], " "))
            .unwrap_or_else(|| {
                if settled {
                    "No steps recorded.".into()
                } else {
                    "Starting…".into()
                }
            }),
        counts: format!(
            " {} · {} ",
            plural(node.step_count(), "step", "steps"),
            plural(node.tool_count(), "tool", "tools")
        ),
        has_parent: true,
    }
}

fn root_face(root: &SessionRoot, chats: &LocalChats) -> CardFace {
    let (state, color) = root_state(root, chats);
    CardFace {
        title: root.display_title(),
        tag: "chat".into(),
        tag_color: theme().accent,
        color,
        alert: false,
        tinted: false,
        state: state.into(),
        mode: None,
        metrics: None,
        latest: if chats.open.contains(&root.session) {
            "Open to ask or interrupt".into()
        } else {
            "Its chat is elsewhere".into()
        },
        counts: format!(" {} tasks · {} open ", root.tasks, root.open_tasks),
        has_parent: false,
    }
}

fn draw_wires(
    painter: &mut Painter<'_>,
    graph: &crate::model::graph::GraphData,
    layout: &CanvasLayout,
) {
    for (parent, child) in &layout.edges {
        let (Some(from), Some(to), Some(node)) =
            (layout.card(parent), layout.card(child), graph.node(child))
        else {
            continue;
        };
        let style = Style::default().fg(state_color(node));
        for (cell, glyph) in canvas::wire_cells(from, to) {
            painter.put(cell, glyph, style);
        }
    }
}

fn draw_card(
    painter: &mut Painter<'_>,
    card: &PlacedCard,
    face: &CardFace,
    selected: bool,
    dragging: bool,
    has_children: bool,
) {
    let color = face.color;
    let border = if selected || dragging {
        Style::default()
            .fg(theme().text)
            .add_modifier(Modifier::BOLD)
    } else if face.alert {
        Style::default().fg(color).add_modifier(Modifier::BOLD)
    } else if face.tinted {
        Style::default().fg(color)
    } else {
        Style::default().fg(theme().border)
    };
    let inner = (CARD_WIDTH - 2) as usize;
    // WHY: corners stay rounded in every state, like the wires' elbows; the
    // border's colour and weight, not heavy square glyphs, mark a selected or
    // waiting card.
    let horizontal = "─".repeat(inner);
    let (top, bottom) = (format!("╭{horizontal}╮"), format!("╰{horizontal}╯"));
    let side = "│";
    painter.put((card.x, card.y), &top, border);
    for row in 1..card.height - 1 {
        painter.put((card.x, card.y + row), side, border);
        painter.put(
            (card.x + 1, card.y + row),
            &" ".repeat(inner),
            Style::default(),
        );
        painter.put((card.x + CARD_WIDTH - 1, card.y + row), side, border);
    }
    painter.put((card.x, card.y + card.height - 1), &bottom, border);

    // Ports on the border: `parent` on the left, `spawn` on the right.
    if face.has_parent {
        painter.put((card.x, card.y + PORT_ROW), "●", Style::default().fg(color));
    }
    let spawn = if has_children { color } else { theme().muted };
    painter.put(
        (card.x + CARD_WIDTH - 1, card.y + PORT_ROW),
        "●",
        Style::default().fg(spawn),
    );

    let collapsed = card.height < canvas::CARD_HEIGHT;
    let chevron = if collapsed { "▸ " } else { "▾ " };
    let tag = middle_fit(&face.tag, 10);
    let title_width = inner.saturating_sub(2 + 1 + text_width(&tag) + 1);
    let title = middle_fit(&face.title, title_width);
    let title_style = Style::default()
        .fg(theme().text)
        .add_modifier(Modifier::BOLD);
    painter.put(
        (card.x + 1, card.y + 1),
        chevron,
        Style::default().fg(theme().muted),
    );
    painter.put((card.x + 3, card.y + 1), &title, title_style);
    let tag_x = card.x + CARD_WIDTH - 2 - text_width(&tag) as i32;
    painter.put(
        (tag_x, card.y + 1),
        &tag,
        Style::default().fg(face.tag_color),
    );
    if collapsed {
        return;
    }

    let state = format!(" {} ", face.state);
    painter.put(
        (card.x + 2, card.y + 2),
        &state,
        Style::default()
            .fg(Color::Black)
            .bg(color)
            .add_modifier(Modifier::BOLD),
    );
    // Where the row's text ends, from the card's left edge.
    let mut used = 2 + text_width(&state) as i32;
    if let Some(mode) = &face.mode {
        let mode = middle_fit(mode, inner.saturating_sub(text_width(&state) + 3));
        painter.put(
            (card.x + 3 + text_width(&state) as i32, card.y + 2),
            &mode,
            Style::default().fg(theme().warn),
        );
        used += 1 + text_width(&mode) as i32;
    }
    if let Some(metrics) = &face.metrics {
        let x = card.x + CARD_WIDTH - 2 - text_width(metrics) as i32;
        if x > card.x + used {
            painter.put((x, card.y + 2), metrics, Style::default().fg(theme().muted));
        }
    }
    // Counts sit on the bottom border, where they cost no row.
    painter.put(
        (card.x + 2, card.y + card.height - 1),
        &middle_fit(&face.counts, inner.saturating_sub(2)),
        Style::default().fg(theme().muted),
    );
    painter.put(
        (card.x + 2, card.y + 3),
        &middle_fit(&face.latest, inner - 2),
        Style::default().fg(theme().muted_light),
    );
}

// --- pane ------------------------------------------------------------------------

/// Word-wraps text into lines of `width` cells, as the transcript wraps.
fn wrapped(text: &str, width: usize, style: Style, indent: &str) -> Vec<Line<'static>> {
    let profile = active_profile();
    let width = width.saturating_sub(text_width(indent)).max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut cells = Vec::new();
        for (start, grapheme) in paragraph.grapheme_indices(true) {
            push_grapheme(
                &mut cells,
                grapheme,
                style,
                start..start + grapheme.len(),
                profile,
            );
        }
        if cells.is_empty() {
            lines.push(Line::from(indent.to_string()));
            continue;
        }
        for row in wrap_words(cells, width) {
            let mut line = RenderedLine::from_cells(&row).line;
            line.spans.insert(0, Span::raw(indent.to_string()));
            lines.push(line);
        }
    }
    lines
}

/// The graph pane's line under a tool call that waits for a decision.
const APPROVAL_KEYS: &str = "  Alt+a approve · Alt+d deny (the draft is the reason)";

/// The timeline as the pane shows it: the task prompt's parts merge into one
/// line, and switching between working and waiting under control is left to
/// the footer, as the web pane does. `approval_hint` goes under a tool call
/// that waits for a decision: how the view showing it answers one.
pub(crate) fn pane_lines(
    node: &GraphNode,
    width: usize,
    approval_hint: &str,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let label = |text: &str, color: Color| {
        Line::from(Span::styled(
            text.to_uppercase(),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
    };
    let muted = Style::default().fg(theme().muted);
    let mut task_parts = 0usize;
    let mut control = AgentControlMode::Running;
    let under_control = |mode: AgentControlMode| {
        matches!(
            mode,
            AgentControlMode::Controlled | AgentControlMode::Awaiting
        )
    };
    if node.history_partial() {
        lines.push(Line::from(Span::styled(
            "Loading what it did before this view connected…",
            muted,
        )));
    }
    for entry in &node.timeline {
        if let TimelineEntry::Message {
            role: AgentMessageRole::Task,
            ..
        } = entry
        {
            task_parts += 1;
            continue;
        }
        if task_parts > 0 {
            lines.push(Line::from(Span::styled(
                format!("▸ Task prompt ({task_parts} part(s))"),
                muted,
            )));
            lines.push(Line::default());
            task_parts = 0;
        }
        match entry {
            TimelineEntry::Message { role, text } => {
                let (name, color, indent) = match role {
                    AgentMessageRole::Human => ("You", theme().accent, "  │ "),
                    _ => ("Agent", theme().text, "  "),
                };
                lines.push(label(name, color));
                lines.extend(wrapped(
                    text,
                    width,
                    Style::default().fg(theme().text),
                    indent,
                ));
            }
            TimelineEntry::Thinking(text) => {
                lines.push(label("Thinking", theme().muted));
                lines.extend(wrapped(
                    text,
                    width,
                    Style::default()
                        .fg(theme().muted)
                        .add_modifier(Modifier::ITALIC),
                    "  ",
                ));
            }
            TimelineEntry::Output(text) => {
                lines.push(label("Output", theme().success));
                lines.extend(wrapped(
                    text,
                    width,
                    Style::default().fg(theme().text),
                    "  ",
                ));
            }
            TimelineEntry::Tool(call) => {
                lines.push(Line::from(vec![
                    Span::styled("⚙ ", Style::default().fg(theme().accent)),
                    Span::styled(call.tool.clone(), Style::default().fg(theme().accent)),
                    Span::styled(
                        format!(
                            "  {}",
                            middle_fit(
                                &call.result.replace('\n', " "),
                                width.saturating_sub(call.tool.len() + 4)
                            )
                        ),
                        muted,
                    ),
                ]));
            }
            TimelineEntry::Approval {
                tool, args, state, ..
            } => {
                let (name, color) = match state {
                    ApprovalState::Pending => ("Wants to run", theme().warn),
                    ApprovalState::Approved => ("Approved", theme().success),
                    ApprovalState::Denied => ("Denied", theme().error),
                };
                lines.push(label(name, color));
                lines.push(Line::from(vec![
                    Span::styled(format!("  ⚙ {tool} "), Style::default().fg(theme().accent)),
                    Span::styled(
                        middle_fit(args, width.saturating_sub(tool.len() + 6)),
                        muted,
                    ),
                ]));
                if *state == ApprovalState::Pending && !node.is_settled() {
                    lines.push(Line::from(Span::styled(
                        approval_hint.to_string(),
                        Style::default().fg(theme().warn),
                    )));
                }
            }
            TimelineEntry::Control(mode) => {
                let was = control;
                control = *mode;
                let shown = if under_control(*mode) {
                    (!under_control(was)).then_some(AgentControlMode::Controlled)
                } else {
                    Some(*mode)
                };
                if let Some(mode) = shown {
                    let color = if mode == AgentControlMode::Paused {
                        theme().warn
                    } else {
                        theme().muted
                    };
                    lines.push(Line::from(Span::styled(
                        format!("  — {} —", control_text(mode)),
                        Style::default().fg(color),
                    )));
                }
            }
            TimelineEntry::Settled { failed } => {
                let (text, color) = if *failed {
                    ("  — Task failed —", theme().error)
                } else {
                    ("  — Task finished —", theme().success)
                };
                lines.push(Line::from(Span::styled(text, Style::default().fg(color))));
            }
        }
        lines.push(Line::default());
    }
    if task_parts > 0 {
        lines.push(Line::from(Span::styled(
            format!("▸ Task prompt ({task_parts} part(s))"),
            muted,
        )));
    }
    lines
}

fn draw_pane(f: &mut Frame, area: Rect, app: &mut App) {
    let graph = &app.task.list.graph;
    let Some(pane) = graph.pane.as_ref() else {
        return;
    };
    let focused = pane.focused;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused {
            theme().accent
        } else {
            theme().border
        }))
        .title(" Agent ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );
    if let Some(root) = graph.root(&pane.node_id) {
        draw_root_pane(f, area, app, &root);
        return;
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(node) = graph.node(&pane.node_id) else {
        f.render_widget(
            Paragraph::new(Span::styled(
                "This agent left the graph.",
                Style::default().fg(theme().muted),
            )),
            inner,
        );
        return;
    };
    let width = inner.width as usize;
    let actions = node.steer_actions();
    let steerable = actions.ask;

    let composer_rows = if steerable {
        (wrapped(&pane.draft, width.saturating_sub(2), Style::default(), "").len() as u16)
            .clamp(1, COMPOSER_MAX_ROWS)
            + 2
    } else {
        0
    };
    // Footer: what the agent is doing and the keys that steer it, wrapped.
    let note = if !node.steerable {
        "Coordinates other agents; open one of its workers to steer it."
    } else if node.is_settled() {
        "This agent has finished."
    } else if let Some((sent, _)) = pane.sent.filter(|(_, mode)| *mode == node.control) {
        sent
    } else {
        control_text(node.control)
    };
    let mut keys = Vec::new();
    if actions.interrupt {
        keys.push("Alt+i interrupt");
    }
    if actions.take_control {
        keys.push("Alt+c take control");
    }
    if actions.release {
        keys.push("Alt+r release");
    }
    let note_style = if node.waits_for_human() {
        Style::default()
            .fg(theme().warn)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme().muted)
    };
    let mut footer = wrapped(note, width, note_style, "");
    if !keys.is_empty() {
        footer.extend(wrapped(
            &keys.join(" · "),
            width,
            Style::default().fg(theme().muted),
            "",
        ));
    }

    let metrics = node.metrics.detail();
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2 + u16::from(metrics.is_some())),
            Constraint::Min(1),
            Constraint::Length(footer.len() as u16),
            Constraint::Length(composer_rows),
        ])
        .split(inner);

    // Head: title, then state, mode, and ids.
    let mut meta = vec![Span::styled(
        format!(" {} ", state_text(node)),
        Style::default()
            .fg(Color::Black)
            .bg(state_color(node))
            .add_modifier(Modifier::BOLD),
    )];
    if steerable && node.control != AgentControlMode::Running {
        meta.push(Span::styled(
            format!(" {} ", node.control.as_str()),
            Style::default().fg(theme().warn),
        ));
    }
    meta.push(Span::styled(
        format!(
            " {} · agent {}",
            node.label,
            node.id
                .trim_start_matches("agent-")
                .get(..8)
                .unwrap_or(&node.id)
        ),
        Style::default().fg(theme().muted),
    ));
    let mut head = vec![
        Line::from(Span::styled(
            middle_fit(&node.title(), width),
            Style::default()
                .fg(theme().text)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(meta),
    ];
    head.extend(metrics.map(|metrics| {
        Line::from(Span::styled(
            middle_fit(&metrics, width),
            Style::default().fg(theme().muted),
        ))
    }));
    f.render_widget(Paragraph::new(head), sections[0]);

    // Timeline, kept at its newest entry unless scrolled back.
    let lines = pane_lines(node, width, APPROVAL_KEYS);
    let visible = sections[1].height as usize;
    let bottom = lines.len().saturating_sub(visible);
    let top = bottom.saturating_sub(pane.scroll_back);
    f.render_widget(Paragraph::new(lines).scroll((top as u16, 0)), sections[1]);

    f.render_widget(Paragraph::new(footer), sections[2]);

    if steerable {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if focused {
                theme().accent
            } else {
                theme().border
            }));
        let composer = block.inner(sections[3]);
        f.render_widget(block, sections[3]);
        let placeholder = if focused {
            if node.waits_for_human() {
                "Tell the agent what to do next…"
            } else {
                "Ask the agent… (Enter sends)"
            }
        } else {
            "Tab to write to the agent"
        };
        let text_lines = if pane.draft.is_empty() {
            vec![Line::from(Span::styled(
                placeholder,
                Style::default().fg(theme().muted),
            ))]
        } else {
            wrapped(
                &pane.draft,
                composer.width as usize,
                Style::default().fg(theme().text),
                "",
            )
        };
        let rows = text_lines.len();
        let scroll = rows.saturating_sub(composer.height as usize);
        let last_width = if pane.draft.is_empty() {
            0
        } else {
            text_lines.last().map(Line::width).unwrap_or(0)
        };
        f.render_widget(
            Paragraph::new(text_lines).scroll((scroll as u16, 0)),
            composer,
        );
        if focused {
            let row =
                (rows.saturating_sub(1 + scroll)).min(composer.height.saturating_sub(1) as usize);
            f.set_cursor_position(Position::new(
                composer.x + (last_width as u16).min(composer.width.saturating_sub(1)),
                composer.y + row as u16,
            ));
        }
    }
}

/// The pane of a session's root card: the work it delegated, and the way to
/// its chat, where it is asked and interrupted (ADR-0012).
fn draw_root_pane(f: &mut Frame, area: Rect, app: &App, root: &SessionRoot) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().border))
        .title(" Chat agent ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width as usize;
    let chats = local_chats(app);
    let (state, color) = root_state(root, &chats);
    let local = chats.open.contains(&root.session);
    let busy = chats.busy.contains(&root.session);

    let note = if busy {
        "Its turn is running; it waits for the tasks it delegated."
    } else if local {
        "Waiting for your next message in its chat."
    } else {
        "Its chat is not open in this TUI. Open the session from the session picker to ask or interrupt it."
    };
    let mut footer = wrapped(note, width, Style::default().fg(theme().muted), "");
    if local {
        let keys = if busy {
            "Tab ask in chat · Alt+i interrupt the turn"
        } else {
            "Tab ask in chat"
        };
        footer.extend(wrapped(keys, width, Style::default().fg(theme().muted), ""));
    }
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(footer.len() as u16),
        ])
        .split(inner);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                middle_fit(&root.display_title(), width),
                Style::default()
                    .fg(theme().text)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(
                    format!(" {state} "),
                    Style::default()
                        .fg(Color::Black)
                        .bg(color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" session {}", short(&root.session)),
                    Style::default().fg(theme().muted),
                ),
            ]),
        ]),
        sections[0],
    );
    f.render_widget(
        Paragraph::new(session_task_lines(&app.task.list.tasks, root, width)),
        sections[1],
    );
    f.render_widget(Paragraph::new(footer), sections[2]);
}

/// The session's tasks, children under their parent, each with its state.
fn session_task_lines(
    tasks: &[TaskSummary],
    root: &SessionRoot,
    width: usize,
) -> Vec<Line<'static>> {
    let owned: Vec<TaskSummary> = tasks
        .iter()
        .filter(|task| task.session.as_deref() == Some(root.session.as_str()))
        .cloned()
        .collect();
    if owned.is_empty() {
        return vec![Line::from(Span::styled(
            "No tasks delegated yet.",
            Style::default().fg(theme().muted),
        ))];
    }
    let mut lines = vec![Line::from(Span::styled(
        "Delegated",
        Style::default()
            .fg(theme().muted)
            .add_modifier(Modifier::BOLD),
    ))];
    for (depth, task) in koteli_protocol::task_tree(&owned) {
        let indent = if depth == 0 {
            String::new()
        } else {
            format!("{}└ ", "  ".repeat(depth - 1))
        };
        let state = format!("{:<9} ", task.state);
        let room = width.saturating_sub(text_width(&indent) + text_width(&state));
        lines.push(Line::from(vec![
            Span::styled(state, Style::default().fg(theme().muted_light)),
            Span::styled(indent, Style::default().fg(theme().muted)),
            Span::styled(
                middle_fit(&task.description, room),
                Style::default().fg(theme().text),
            ),
        ]));
    }
    lines
}

fn draw_hints(f: &mut Frame, area: Rect, app: &App) {
    let graph = &app.task.list.graph;
    let pane = graph.pane.as_ref();
    let can_ask = pane
        .and_then(|pane| graph.node(&pane.node_id))
        .is_some_and(|node| node.steer_actions().ask);
    let root_pane = pane.and_then(|pane| graph.root(&pane.node_id));
    let session_view = matches!(app.mode, Mode::Graph(GraphScope::Session(_)));
    let hints = if let Some(root) = root_pane {
        if local_chats(app).busy.contains(&root.session) {
            "Tab ask in chat · Alt+i interrupt the turn · j/k select · ⏎ open · Esc close"
        } else {
            "Tab ask in chat · j/k select · ⏎ open · Esc close"
        }
    } else if pane.is_some_and(|pane| pane.focused) && can_ask {
        "type to ask · ⏎ send · Alt+i/c/r steer · Alt+a/d decide · PgUp/PgDn scroll · Tab canvas · Esc close"
    } else if pane.is_some_and(|pane| pane.focused) {
        "PgUp/PgDn scroll · Tab canvas · Esc close"
    } else if pane.is_some() {
        "drag cards · j/k select · ⏎ open · H/J/K/L move · ←→/PgUp/PgDn pan · z collapse · 0 re-layout · Tab pane · Esc close"
    } else if session_view {
        "drag cards · drag empty space to pan · j/k select · ⏎ open · H/J/K/L move · z collapse · 0 re-layout · g overview · Esc back"
    } else {
        "drag cards · drag empty space to pan · j/k select · ⏎ open agent · H/J/K/L move · z collapse · 0 re-layout · Esc back"
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            middle_fit(hints, area.width as usize),
            Style::default().fg(theme().muted),
        ))),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_fit_keeps_both_ends_within_the_width() {
        assert_eq!(middle_fit("short", 10), "short");
        let fitted = middle_fit("tidy both files — src/lib.rs", 18);
        assert_eq!(text_width(&fitted), 18);
        assert!(fitted.starts_with("tidy"));
        assert!(fitted.ends_with("lib.rs"));
        let wide = middle_fit("漢字漢字漢字漢字", 7);
        assert!(text_width(&wide) <= 7, "{wide}");
    }

    use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};
    use koteli_shared::id::AgentId;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// A coordinator and one worker that published its task prompt.
    fn graph_app() -> (App, AgentId, AgentId) {
        let mut app = App::new_disconnected();
        app.mode = Mode::Graph(GraphScope::All);
        let coordinator = AgentId::new();
        let worker = AgentId::new();
        let graph = &mut app.task.list.graph;
        graph.add_node(coordinator, None, "implement", "task-a");
        graph.add_node(worker, Some(coordinator), "implement", "task-b");
        graph.add_message(worker, AgentMessageRole::Task, "task: tidy src/lib.rs");
        graph.add_thinking_step(worker, "reading the file");
        (app, coordinator, worker)
    }

    fn draw(app: &mut App, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| draw_graph(f, f.area(), app))
            .unwrap()
            .buffer
            .clone()
    }

    fn screen(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_session_graph_draws_its_chat_as_the_root_card_and_pane() {
        let mut app = App::new_disconnected();
        let session = uuid::Uuid::now_v7();
        let task = koteli_shared::id::TaskId::new();
        app.task
            .list
            .graph
            .add_node(AgentId::new(), None, "implement", &task.to_string());
        app.task.list.tasks = vec![TaskSummary {
            id: format!("task-{task}"),
            description: "tidy both files".into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: String::new(),
            session: Some(session.to_string()),
            parent_id: None,
            ..Default::default()
        }];
        let tasks = app.task.list.tasks.clone();
        app.task.list.graph.set_tasks(&tasks);
        app.mode = Mode::Graph(GraphScope::Session(session));
        app.task
            .list
            .graph
            .open_pane(&crate::model::graph::session_root_id(&session.to_string()));

        let text = screen(&draw(&mut app, 160, 30));
        let short = &session.to_string()[..8];
        assert!(
            text.contains(&format!("Session {short} · tidy both files")),
            "{text}"
        );
        assert!(text.contains("tidy both files"), "{text}");
        assert!(text.contains("chat"), "{text}");
        assert!(text.contains("working"), "{text}");
        assert!(text.contains("┌ Chat agent "), "{text}");
        assert!(!text.contains("╭ Chat agent "), "{text}");
        assert!(text.contains("Delegated"), "{text}");
        assert!(text.contains("Its chat is not open in this TUI"), "{text}");
    }

    /// A chat this TUI does not run shows its turn from the daemon's events,
    /// before it has delegated anything.
    #[test]
    fn a_root_card_shows_a_turn_running_elsewhere() {
        use koteli_shared::event::{ChatTurnOutcome, Event};

        let mut app = App::new_disconnected();
        let session = uuid::Uuid::now_v7();
        app.mode = Mode::Graph(GraphScope::Session(session));
        let graph = &mut app.task.list.graph;
        graph.apply(&Event::ChatTurnStarted {
            session: session.to_string(),
            turn_id: "turn".into(),
        });

        let text = screen(&draw(&mut app, 120, 20));
        assert!(text.contains("turn running"), "{text}");
        assert!(text.contains("Chat session"), "{text}");

        app.task.list.graph.apply(&Event::ChatTurnEnded {
            session: session.to_string(),
            turn_id: "turn".into(),
            outcome: ChatTurnOutcome::Interrupted,
        });
        let text = screen(&draw(&mut app, 120, 20));
        assert!(!text.contains("turn running"), "{text}");
        assert!(text.contains("interrupted"), "{text}");
    }

    #[test]
    fn cards_have_ports_and_a_wire_joins_parent_and_child() {
        let (mut app, _, _) = graph_app();
        let text = screen(&draw(&mut app, 100, 20));
        assert!(text.contains("tidy src/lib.rs"), "{text}");
        assert!(text.contains("thinking"), "{text}");
        assert!(text.contains('●'), "{text}");
        assert!(text.contains("─") && text.contains('╭'), "{text}");
        assert!(text.contains("reading the file"), "{text}");
        let areas = app.task.list.graph.areas;
        assert!(areas.canvas.width > 0 && areas.pane.is_none());
    }

    #[test]
    fn the_pane_shows_the_conversation_and_the_keys_that_steer() {
        let (mut app, _, worker) = graph_app();
        app.task.list.graph.open_pane(&worker.to_string());
        let text = screen(&draw(&mut app, 120, 30));
        assert!(text.contains("Task prompt (1 part(s))"), "{text}");
        assert!(text.contains("reading the file"), "{text}");
        assert!(text.contains("Alt+i interrupt"), "{text}");
        assert!(text.contains("Tab to write to the agent"), "{text}");
        assert!(app.task.list.graph.areas.pane.is_some());
    }

    #[test]
    fn a_worker_shows_its_tokens_on_the_card_and_its_calls_in_the_pane() {
        let (mut app, _, worker) = graph_app();
        let usage = koteli_shared::context::LlmUsage {
            status: koteli_shared::context::LlmUsageStatus::Exact,
            total_tokens: Some(1_250),
            ..Default::default()
        };
        let graph = &mut app.task.list.graph;
        graph.add_model_call(worker, &usage);
        graph.finish_run(worker, 1_250, 4_120, "gpt-x");

        let text = screen(&draw(&mut app, 100, 20));
        // Only the worker called a model; the coordinator's card has none.
        assert_eq!(text.matches("1.2k tok · 4.1s").count(), 1, "{text}");
        assert_eq!(text.matches(" tok").count(), 1, "{text}");

        app.task.list.graph.open_pane(&worker.to_string());
        let text = screen(&draw(&mut app, 120, 30));
        assert!(
            text.contains("1 model call · 1.2k tokens · gpt-x · 4.1s"),
            "{text}"
        );

        // A steering mode keeps the row; the tokens give way.
        app.task.list.graph.pane = None;
        app.task
            .list
            .graph
            .set_control(worker, AgentControlMode::Interrupting);
        let text = screen(&draw(&mut app, 100, 20));
        assert!(text.contains("interrupting"), "{text}");
        assert!(!text.contains(" tok"), "{text}");
    }

    #[test]
    fn a_waiting_worker_needs_you_and_shows_its_pending_call() {
        let (mut app, _, worker) = graph_app();
        let graph = &mut app.task.list.graph;
        graph.set_control(worker, AgentControlMode::Controlled);
        graph.set_approval(
            worker,
            "c1",
            "write_file",
            "{\"path\":\"a\"}",
            ApprovalState::Pending,
        );
        graph.set_control(worker, AgentControlMode::Awaiting);
        graph.open_pane(&worker.to_string());
        let text = screen(&draw(&mut app, 120, 30));
        assert!(text.contains("needs you"), "{text}");
        assert!(text.contains("WANTS TO RUN"), "{text}");
        assert!(text.contains("Alt+a approve"), "{text}");
        assert!(text.contains("You are in control"), "{text}");
        assert!(text.contains("Alt+r release"), "{text}");
    }

    #[test]
    fn a_coordinator_pane_points_to_its_workers() {
        let (mut app, coordinator, _) = graph_app();
        app.task.list.graph.open_pane(&coordinator.to_string());
        let text = screen(&draw(&mut app, 120, 30));
        assert!(text.contains("open one of its workers"), "{text}");
        assert!(!text.contains("Tab to write"), "{text}");
    }

    #[test]
    fn the_canvas_has_no_frame_and_a_selected_card_keeps_round_corners() {
        let (mut app, coordinator, _) = graph_app();
        app.task.list.graph.selected = Some(coordinator.to_string());
        let buffer = draw(&mut app, 100, 20);
        let text = screen(&buffer);
        let first_row = text.lines().next().unwrap();
        assert!(first_row.starts_with(" Agents · every session "), "{text}");
        assert!(
            !first_row.contains('╭') && !first_row.contains('─'),
            "{text}"
        );
        let canvas = app.task.list.graph.areas.canvas;
        assert_eq!(canvas.x, 0, "no left frame column");
        for heavy in ['┏', '┓', '┗', '┛', '━', '┃'] {
            assert!(!text.contains(heavy), "{heavy} in\n{text}");
        }
        assert!(text.contains('╭') && text.contains('╯'), "{text}");
    }

    #[test]
    fn cards_partly_outside_the_canvas_are_clipped_to_it() {
        let (mut app, _, _) = graph_app();
        app.task.list.graph.canvas_mut(GraphScope::All).offset = (12, -2);
        let buffer = draw(&mut app, 60, 14);
        let canvas = app.task.list.graph.areas.canvas;
        // A card pushed above the canvas never draws over its title row.
        let title: String = (canvas.x..canvas.right())
            .map(|x| buffer[(x, canvas.y - 1)].symbol().to_string())
            .collect();
        assert!(title.starts_with(" Agents · every session "), "{title}");
    }
}
