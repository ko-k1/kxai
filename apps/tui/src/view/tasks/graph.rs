//! The agent canvas: cards with ports and elbow wires on a pannable canvas,
//! and the agent pane beside it.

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
use crate::model::graph::{GraphAreas, GraphNode, GraphNodeState, TimelineEntry};
use crate::render::{RenderedLine, active_profile, push_grapheme, wrap_words};
use crate::theme::*;

/// The pane's widest share of the screen, and its most columns.
const PANE_MAX_WIDTH: u16 = 56;
/// Rows the composer may grow to.
const COMPOSER_MAX_ROWS: u16 = 4;

fn state_color(node: &GraphNode) -> Color {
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
    if node.waits_for_human() {
        "needs you"
    } else {
        node.state.label()
    }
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
fn middle_fit(text: &str, width: usize) -> String {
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

fn task_filter(app: &App) -> Option<String> {
    match &app.mode {
        Mode::Graph(Some(task_id)) => Some(task_id.to_string()),
        _ => None,
    }
}

pub fn draw_graph(f: &mut Frame, area: Rect, app: &mut App) {
    let filter = task_filter(app);
    let filter = filter.as_deref();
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
    let title = match filter {
        Some(task) => format!(
            " Agents · {} ",
            task.trim_start_matches("task-").get(..8).unwrap_or(task)
        ),
        None => " Agents ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if pane_focused {
            theme().border
        } else {
            theme().accent
        }))
        .title(title)
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );
    let canvas_area = block.inner(columns[0]);
    f.render_widget(block, columns[0]);
    let pane_area = pane_open.then(|| columns[1]);
    app.task.list.graph.areas = GraphAreas {
        canvas: canvas_area,
        pane: pane_area,
    };

    draw_canvas(f, canvas_area, app, filter);
    if let Some(pane_area) = pane_area {
        draw_pane(f, pane_area, app);
    }
    draw_hints(f, rows[1], app);
}

fn draw_canvas(f: &mut Frame, area: Rect, app: &mut App, filter: Option<&str>) {
    let graph = &mut app.task.list.graph;
    if !graph.has_nodes(filter) {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if filter.is_some() {
                    "  No agents yet for this task."
                } else {
                    "  No agents yet. Submit a task to see them here."
                },
                Style::default().fg(theme().muted),
            ))),
            area,
        );
        return;
    }
    let state = graph.canvas_mut(filter).clone();
    let layout = canvas::arrange(graph, filter, &state);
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
        if let Some(node) = graph.node(&card.id) {
            let has_children = layout.edges.iter().any(|(parent, _)| parent == &card.id);
            let selected = selected.as_deref() == Some(card.id.as_str());
            draw_card(
                &mut painter,
                card,
                node,
                selected,
                dragging == Some(card.id.as_str()),
                has_children,
            );
        }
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
    node: &GraphNode,
    selected: bool,
    dragging: bool,
    has_children: bool,
) {
    let color = state_color(node);
    let border = if selected || dragging {
        Style::default()
            .fg(theme().text)
            .add_modifier(Modifier::BOLD)
    } else if node.waits_for_human() || node.state == GraphNodeState::Failed {
        Style::default().fg(color)
    } else {
        Style::default().fg(theme().border)
    };
    let inner = (CARD_WIDTH - 2) as usize;
    let horizontal = "─".repeat(inner);
    let (top, bottom) = if node.waits_for_human() || selected {
        (
            format!("┏{}┓", "━".repeat(inner)),
            format!("┗{}┛", "━".repeat(inner)),
        )
    } else {
        (format!("╭{horizontal}╮"), format!("╰{horizontal}╯"))
    };
    let side = if node.waits_for_human() || selected {
        "┃"
    } else {
        "│"
    };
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
    painter.put((card.x, card.y + PORT_ROW), "●", Style::default().fg(color));
    let spawn = if has_children { color } else { theme().muted };
    painter.put(
        (card.x + CARD_WIDTH - 1, card.y + PORT_ROW),
        "●",
        Style::default().fg(spawn),
    );

    let collapsed = card.height < canvas::CARD_HEIGHT;
    let chevron = if collapsed { "▸ " } else { "▾ " };
    let tag = middle_fit(&node.label, 10);
    let title_width = inner.saturating_sub(2 + 1 + text_width(&tag) + 1);
    let title = middle_fit(&node_title(node), title_width);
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
        Style::default().fg(theme().success),
    );
    if collapsed {
        return;
    }

    let state = format!(" {} ", state_text(node));
    painter.put(
        (card.x + 2, card.y + 2),
        &state,
        Style::default()
            .fg(Color::Black)
            .bg(color)
            .add_modifier(Modifier::BOLD),
    );
    if node.steerable && !node.is_settled() && node.control != AgentControlMode::Running {
        painter.put(
            (card.x + 3 + text_width(&state) as i32, card.y + 2),
            &middle_fit(
                node.control.as_str(),
                inner.saturating_sub(text_width(&state) + 3),
            ),
            Style::default().fg(theme().warn),
        );
    }
    // Counts sit on the bottom border, where they cost no row.
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let counts = format!(
        " {} · {} ",
        plural(node.thinking_steps.len(), "step", "steps"),
        plural(node.tool_calls.len(), "tool", "tools")
    );
    painter.put(
        (card.x + 2, card.y + card.height - 1),
        &middle_fit(&counts, inner.saturating_sub(2)),
        Style::default().fg(theme().muted),
    );
    let settled = node.is_settled();
    let latest = node
        .latest_line()
        .map(|line| line.replace(['\n', '\r', '\t'], " "))
        .unwrap_or_else(|| {
            if settled {
                "No steps recorded.".into()
            } else {
                "Starting…".into()
            }
        });
    painter.put(
        (card.x + 2, card.y + 3),
        &middle_fit(&latest, inner - 2),
        Style::default().fg(theme().muted_light),
    );
}

/// A worker's title: its task's description is not in the graph, so the
/// first line of its task prompt stands in, then the node label.
fn node_title(node: &GraphNode) -> String {
    node.timeline
        .iter()
        .find_map(|entry| match entry {
            TimelineEntry::Message {
                role: AgentMessageRole::Task,
                text,
            } => text
                .lines()
                .next()
                .map(|line| line.trim_start_matches("task:").trim().to_string()),
            _ => None,
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| node.label.clone())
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

/// The timeline as the pane shows it: the task prompt's parts merge into one
/// line, and switching between working and waiting under control is left to
/// the footer, as the web pane does.
fn pane_lines(node: &GraphNode, width: usize) -> Vec<Line<'static>> {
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
                        "  Alt+a approve · Alt+d deny (the draft is the reason)",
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

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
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
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                middle_fit(&node_title(node), width),
                Style::default()
                    .fg(theme().text)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(meta),
        ]),
        sections[0],
    );

    // Timeline, kept at its newest entry unless scrolled back.
    let lines = pane_lines(node, width);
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

fn draw_hints(f: &mut Frame, area: Rect, app: &App) {
    let graph = &app.task.list.graph;
    let pane = graph.pane.as_ref();
    let can_ask = pane
        .and_then(|pane| graph.node(&pane.node_id))
        .is_some_and(|node| node.steer_actions().ask);
    let hints = if pane.is_some_and(|pane| pane.focused) && can_ask {
        "type to ask · ⏎ send · Alt+i/c/r steer · Alt+a/d decide · PgUp/PgDn scroll · Tab canvas · Esc close"
    } else if pane.is_some_and(|pane| pane.focused) {
        "PgUp/PgDn scroll · Tab canvas · Esc close"
    } else if pane.is_some() {
        "drag cards · j/k select · ⏎ open · H/J/K/L move · ←→/PgUp/PgDn pan · z collapse · 0 re-layout · Tab pane · Esc close"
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
        app.mode = Mode::Graph(None);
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
    fn cards_partly_outside_the_canvas_are_clipped_to_it() {
        let (mut app, _, _) = graph_app();
        app.task.list.graph.canvas_mut(None).offset = (12, -2);
        let buffer = draw(&mut app, 60, 14);
        let canvas = app.task.list.graph.areas.canvas;
        // The canvas border column stays a border: no card cell spills over.
        for y in canvas.y..canvas.bottom() {
            assert_eq!(buffer[(canvas.x - 1, y)].symbol(), "│", "row {y}");
        }
    }
}
