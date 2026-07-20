use std::collections::HashMap;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::model::graph::{GraphNode, GraphNodeState};
use crate::view::theme::*;

fn node_color(state: &GraphNodeState) -> Color {
    match state {
        GraphNodeState::Thinking | GraphNodeState::ToolCalling => theme().accent,
        GraphNodeState::Completed => theme().success,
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
    let task_filter = match &app.mode {
        Mode::Graph(Some(task_id)) => Some(task_id.to_string()),
        _ => None,
    };
    let task_filter = task_filter.as_deref();

    if !graph.has_nodes(task_filter) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme().border))
            .title(" Agent Graph ")
            .title_style(
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if task_filter.is_some() {
                    "No agent nodes yet for this task."
                } else {
                    "No agent nodes yet. Submit a task to see the graph."
                },
                Style::default().fg(theme().muted),
            )))
            .block(block),
            chunks[0],
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "↑↓/j/k select  ⏎ expand/collapse  Esc back",
                Style::default().fg(theme().muted),
            ))),
            chunks[1],
        );
        return;
    }

    let visible_node_ids: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|node| task_filter.is_none_or(|task_id| node.task_id == task_id))
        .map(|node| node.id.as_str())
        .collect();

    // Build children map
    let mut children: HashMap<Option<String>, Vec<&GraphNode>> = HashMap::new();
    for node in graph
        .nodes
        .iter()
        .filter(|node| task_filter.is_none_or(|task_id| node.task_id == task_id))
    {
        let parent_id = node.parent_id.as_ref().and_then(|parent_id| {
            visible_node_ids
                .contains(&parent_id.as_str())
                .then(|| parent_id.clone())
        });
        children.entry(parent_id).or_default().push(node);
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
            .selected_node(task_filter)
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
                Style::default().fg(theme().border)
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
                Style::default().fg(theme().muted),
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
            Style::default().fg(theme().text),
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
                    Style::default()
                        .fg(theme().muted)
                        .add_modifier(Modifier::BOLD),
                )));
                for step in node.thinking_steps.iter().rev().take(5) {
                    let t = if step.len() > 80 {
                        format!("{}...", &step[..80])
                    } else {
                        step.clone()
                    };
                    content.push(Line::from(Span::styled(
                        format!("    {}", t),
                        Style::default().fg(theme().text),
                    )));
                }
                if node.thinking_steps.len() > 5 {
                    content.push(Line::from(Span::styled(
                        format!("    ...{} more steps", node.thinking_steps.len() - 5),
                        Style::default().fg(theme().muted),
                    )));
                }
            }
            if !node.tool_calls.is_empty() {
                content.push(Line::from(Span::styled(
                    "  Tools:",
                    Style::default()
                        .fg(theme().muted)
                        .add_modifier(Modifier::BOLD),
                )));
                for tc in &node.tool_calls {
                    let label = if tc.args.trim().is_empty() || tc.args == "{}" {
                        tc.tool.clone()
                    } else {
                        format!("{} {}", tc.tool, tc.args)
                    };
                    let label = if label.len() > 52 {
                        format!("{}...", &label[..52])
                    } else {
                        label
                    };
                    let r = if tc.result.len() > 48 {
                        format!("{}...", &tc.result[..48])
                    } else {
                        tc.result.clone()
                    };
                    content.push(Line::from(Span::styled(
                        format!("    {} → {}", label, r),
                        Style::default().fg(theme().text),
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
                    Style::default()
                        .fg(theme().muted)
                        .add_modifier(Modifier::BOLD),
                )));
                content.push(Line::from(Span::styled(
                    format!("    {}", o),
                    Style::default().fg(theme().success),
                )));
            }
        }

        f.render_widget(Paragraph::new(Text::from(content)).block(block), node_area);
    }

    // Help bar
    let mut help = String::from("↑↓/j/k select  ⏎ expand/collapse  Esc back");
    if let Some(selected) = graph.selected_node(task_filter)
        && graph.is_expanded(&selected.id)
    {
        let tc_count = selected.tool_calls.len();
        let ts_count = selected.thinking_steps.len();
        let mut detail = format!(
            "Selected: {} ({}, task {}",
            selected.label, selected.id, selected.task_id
        );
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
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            help,
            Style::default().fg(theme().muted),
        ))),
        chunks[1],
    );
}
