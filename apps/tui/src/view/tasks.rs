use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
};
use std::collections::HashMap;

use crate::app::App;
use crate::model::Mode;
use crate::model::graph::{GraphNode, GraphNodeState};
use crate::view::theme::*;

pub fn draw_task_list(f: &mut Frame, area: Rect, app: &App) {
    let header_style = Style::default()
        .fg(MUTED)
        .bg(SURFACE)
        .add_modifier(Modifier::BOLD);

    let header = ["ID", "Description", "Kind", "State", "Created"]
        .iter()
        .map(|h| Cell::from(*h).style(header_style))
        .collect::<Row>()
        .height(1);

    let rows = app.tasks.tasks.iter().enumerate().map(|(i, task)| {
        let style = if i == app.tasks.selected {
            Style::default().bg(SELECTED)
        } else {
            Style::default()
        };
        let state_style = state_color(&task.state);
        Row::new(vec![
            Cell::from(task.id.split('-').nth(1).unwrap_or(&task.id)[..8].to_string()),
            Cell::from(task.description.clone()),
            Cell::from(task.kind.clone()),
            Cell::from(task.state.clone()).style(Style::default().fg(state_style)),
            Cell::from(task.created_at.clone()),
        ])
        .style(style)
        .height(1)
    });

    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(10),
            Constraint::Length(16),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(BORDER))
            .title(" Tasks ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
    );

    f.render_widget(table, area);
}

pub fn draw_task_detail(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(1)])
        .margin(1)
        .split(area);

    let task = match &app.mode {
        Mode::TaskDetail(id) => app.tasks.detail_task(id),
        _ => None,
    };

    if let Some(ref task) = task {
        let state_style = state_color(&task.state);
        let info = vec![
            Line::from(vec![
                Span::styled("ID: ", Style::default().fg(MUTED)),
                Span::raw(&task.id),
            ]),
            Line::from(vec![
                Span::styled("Description: ", Style::default().fg(MUTED)),
                Span::raw(&task.description),
            ]),
            Line::from(vec![
                Span::styled("Kind: ", Style::default().fg(MUTED)),
                Span::raw(&task.kind),
                Span::raw("  "),
                Span::styled("State: ", Style::default().fg(MUTED)),
                Span::styled(
                    &task.state,
                    Style::default()
                        .fg(state_style)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Created: ", Style::default().fg(MUTED)),
                Span::raw(&task.created_at),
            ]),
        ];

        let info_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(BORDER))
            .title(" Task Detail ")
            .title_style(Style::default().fg(ACCENT));

        f.render_widget(Paragraph::new(info).block(info_block), chunks[0]);
    } else {
        let no_task = Paragraph::new(Line::from(Span::styled(
            "Task not found",
            Style::default().fg(MUTED),
        )));
        f.render_widget(
            no_task.block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Plain)
                    .border_style(Style::default().fg(BORDER)),
            ),
            chunks[0],
        );
    }

    let mut event_lines: Vec<Line> = Vec::new();

    if app.tasks.is_thinking() {
        let spinner = app
            .tasks
            .thinking_animation
            .as_ref()
            .map_or("⠿", |a| a.current());
        event_lines.push(Line::from(Span::styled(
            format!("{spinner} Agent thinking..."),
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        )));
        event_lines.push(Line::from(Span::styled(
            "━".repeat(40),
            Style::default().fg(BORDER),
        )));
    }

    event_lines.extend(app.tasks.events.iter().rev().take(100).map(|e| {
        let color = if e.starts_with('✅') || e.starts_with('✔') {
            SUCCESS
        } else if e.starts_with('❌') || e.starts_with('✘') {
            ERROR
        } else if e.starts_with('⠋')
            || e.starts_with('⠙')
            || e.starts_with('⠹')
            || e.starts_with('⠸')
            || e.starts_with('⠼')
            || e.starts_with('⠴')
            || e.starts_with('⠦')
            || e.starts_with('⠧')
            || e.starts_with('⠇')
            || e.starts_with('⠏')
        {
            WARN
        } else if e.starts_with('▶') || e.starts_with('📋') || e.starts_with('🤖') {
            ACCENT
        } else if e.starts_with('⚠') || e.starts_with('📝') {
            WARN
        } else if e.starts_with('🔨') {
            ACCENT
        } else {
            TEXT
        };
        Line::from(Span::styled(e.clone(), Style::default().fg(color)))
    }));

    let events_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(BORDER))
        .title(" Events ")
        .title_style(Style::default().fg(ACCENT));

    f.render_widget(
        Paragraph::new(Text::from(event_lines)).block(events_block),
        chunks[1],
    );
}

fn node_color(state: &GraphNodeState) -> Color {
    match state {
        GraphNodeState::Thinking | GraphNodeState::ToolCalling => ACCENT,
        GraphNodeState::Completed => SUCCESS,
    }
}

fn node_icon(state: &GraphNodeState) -> &'static str {
    match state {
        GraphNodeState::Thinking => "🧠",
        GraphNodeState::ToolCalling => "🔧",
        GraphNodeState::Completed => "✅",
    }
}

fn node_state_line(state: &GraphNodeState, steps: usize, calls: usize) -> String {
    match state {
        GraphNodeState::Thinking => format!("Thinking  · {} steps", steps),
        GraphNodeState::ToolCalling => format!("ToolCall  · {} calls", calls),
        GraphNodeState::Completed => "Completed".into(),
    }
}

fn node_window_height(node: &GraphNode, expanded: bool) -> u16 {
    let mut h = 2u16; // block borders
    h += 2; // ID + state lines
    if expanded {
        if !node.thinking_steps.is_empty() {
            h += 2; // header + at least 1 step
            let steps = node.thinking_steps.len().min(5) as u16;
            h += steps;
            if node.thinking_steps.len() > 5 {
                h += 1;
            }
        }
        if !node.tool_calls.is_empty() {
            h += 1; // header
            h += node.tool_calls.len().min(5) as u16;
        }
        if node.output.is_some() {
            h += 2; // header + output line
        }
    }
    h
}

const BOX_W: u16 = 44;

fn collect_visible<'a>(
    children: &HashMap<Option<String>, Vec<&'a GraphNode>>,
    parent_id: &Option<String>,
    result: &mut Vec<&'a GraphNode>,
    expanded_nodes: &[String],
) {
    if let Some(nodes) = children.get(parent_id) {
        for node in nodes {
            result.push(node);
            if expanded_nodes.iter().any(|e| e == &node.id) {
                collect_visible(children, &Some(node.id.clone()), result, expanded_nodes);
            }
        }
    }
}

pub fn draw_graph(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(3)])
        .margin(1)
        .split(area);

    let graph = &app.tasks.graph;

    if graph.is_empty() {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(BORDER))
            .title(" Agent Graph ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "No agent nodes yet. Submit a task to see the graph.",
                Style::default().fg(MUTED),
            )))
            .block(block),
            chunks[0],
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "↑↓ select  ⏎ expand/collapse  Esc back",
                Style::default().fg(MUTED),
            ))),
            chunks[1],
        );
        return;
    }

    // Build children map
    let mut children: HashMap<Option<String>, Vec<&GraphNode>> = HashMap::new();
    for node in &graph.nodes {
        children
            .entry(node.parent_id.clone())
            .or_default()
            .push(node);
    }

    // Collect visible nodes in DFS order (only recursing into expanded parents)
    let mut visible: Vec<&GraphNode> = Vec::new();
    collect_visible(&children, &None, &mut visible, &graph.expanded_nodes);

    // Compute height per node
    let heights: Vec<u16> = visible
        .iter()
        .map(|n| node_window_height(n, graph.is_expanded(&n.id)))
        .collect();

    // Find depth per node for indentation
    let mut depths: HashMap<&str, usize> = HashMap::new();
    for node in &visible {
        let d = node
            .parent_id
            .as_ref()
            .and_then(|p| depths.get(p.as_str()).copied())
            .unwrap_or(0)
            + if node.parent_id.is_some() { 1 } else { 0 };
        depths.insert(&node.id, d);
    }

    // Create vertical slices for each node window
    let constraints: Vec<Constraint> = heights.iter().map(|&h| Constraint::Length(h)).collect();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(chunks[0]);

    // Determine is_last_child for each visible node (last among VISIBLE siblings)
    let mut is_last_child: HashMap<&str, bool> = HashMap::new();
    for node in &visible {
        if let Some(ref pid) = node.parent_id {
            let last_visible = visible
                .iter()
                .rev()
                .find(|n| n.parent_id.as_ref() == Some(pid));
            is_last_child.insert(
                &node.id,
                last_visible.map(|n| n.id == node.id).unwrap_or(true),
            );
        }
    }

    // Render each node as its own fixed-width window
    let branch_w = 4u16;
    for (i, node) in visible.iter().enumerate() {
        let depth = depths.get(node.id.as_str()).copied().unwrap_or(0);
        let indent = (depth * 2) as u16;
        let sel = graph
            .selected_node()
            .map(|n| n.id == node.id)
            .unwrap_or(false);

        let color = node_color(&node.state);
        let icon = node_icon(&node.state);
        let title = format!(" {} {} ", icon, node.label);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(if sel {
                Style::default().fg(color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(BORDER)
            })
            .title(title)
            .title_style(Style::default().fg(color).add_modifier(Modifier::BOLD));

        // Split row into: [indent] [branch] [block]
        // root nodes (depth=0) skip the branch area
        let is_branch = depth > 0;
        let block_offset = indent + if is_branch { branch_w } else { 0 };
        let remaining_w = rows[i].width.saturating_sub(block_offset);
        let actual_w = BOX_W.min(remaining_w);
        let row_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(block_offset),
                Constraint::Length(actual_w),
            ])
            .split(rows[i]);
        let node_area = row_chunks[1];

        // Draw tree branch connector in the left margin area
        if is_branch {
            let h = node_window_height(node, graph.is_expanded(&node.id));
            let is_last = is_last_child.get(node.id.as_str()).copied().unwrap_or(true);
            let branch_char = if is_last { "└── " } else { "├── " };
            let mut branch_lines: Vec<Line> = Vec::new();
            branch_lines.push(Line::from(Span::styled(
                branch_char,
                Style::default().fg(MUTED),
            )));
            for _ in 1..h {
                branch_lines.push(Line::from(Span::raw("")));
            }
            let branch_area = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(indent), Constraint::Length(branch_w)])
                .split(rows[i])[1];
            f.render_widget(Paragraph::new(Text::from(branch_lines)), branch_area);
        }

        // Build content
        let mut content: Vec<Line> = Vec::new();

        let short_id = if node.id.len() > 36 {
            format!("..{}", &node.id[node.id.len() - 34..])
        } else {
            node.id.clone()
        };
        content.push(Line::from(Span::styled(
            format!("  ID: {}", short_id),
            Style::default().fg(TEXT),
        )));

        let state_text = node_state_line(
            &node.state,
            node.thinking_steps.len(),
            node.tool_calls.len(),
        );
        content.push(Line::from(Span::styled(
            format!("  {}", state_text),
            Style::default().fg(color),
        )));

        if graph.is_expanded(&node.id) {
            if !node.thinking_steps.is_empty() {
                content.push(Line::from(Span::styled(
                    "  Thinking:",
                    Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
                )));
                for step in node.thinking_steps.iter().rev().take(5) {
                    let t = if step.len() > 80 {
                        format!("{}...", &step[..80])
                    } else {
                        step.clone()
                    };
                    content.push(Line::from(Span::styled(
                        format!("    {}", t),
                        Style::default().fg(TEXT),
                    )));
                }
                if node.thinking_steps.len() > 5 {
                    content.push(Line::from(Span::styled(
                        format!("    ...{} more steps", node.thinking_steps.len() - 5),
                        Style::default().fg(MUTED),
                    )));
                }
            }
            if !node.tool_calls.is_empty() {
                content.push(Line::from(Span::styled(
                    "  Tools:",
                    Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
                )));
                for tc in &node.tool_calls {
                    let r = if tc.result.len() > 60 {
                        format!("{}...", &tc.result[..60])
                    } else {
                        tc.result.clone()
                    };
                    content.push(Line::from(Span::styled(
                        format!("    {} → {}", tc.tool, r),
                        Style::default().fg(TEXT),
                    )));
                }
            }
            if let Some(ref output) = node.output {
                let o = if output.len() > 150 {
                    format!("{}...", &output[..150])
                } else {
                    output.clone()
                };
                content.push(Line::from(Span::styled(
                    "  Output:",
                    Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
                )));
                content.push(Line::from(Span::styled(
                    format!("    {}", o),
                    Style::default().fg(SUCCESS),
                )));
            }
        }

        f.render_widget(Paragraph::new(Text::from(content)).block(block), node_area);
    }

    // Help bar
    let mut help = String::from("↑↓ select  ⏎ expand/collapse  Esc back");
    if let Some(selected) = graph.selected_node() {
        if graph.is_expanded(&selected.id) {
            let tc_count = selected.tool_calls.len();
            let ts_count = selected.thinking_steps.len();
            let mut detail = format!("Selected: {} ({}", selected.label, selected.id);
            if ts_count > 0 {
                detail.push_str(&format!(", {} thinking steps", ts_count));
            }
            if tc_count > 0 {
                detail.push_str(&format!(", {} tool calls", tc_count));
            }
            if let Some(ref out) = selected.output {
                detail.push_str(&format!(", output: {} chars", out.len()));
            }
            detail.push(')');
            help = detail;
        }
    }
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(help, Style::default().fg(MUTED)))),
        chunks[1],
    );
}
