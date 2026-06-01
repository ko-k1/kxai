use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
};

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
        let spinner = app.tasks.thinking_animation.as_ref().map_or("⠿", |a| a.current());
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
        } else if e.starts_with('⠋') || e.starts_with('⠙') || e.starts_with('⠹') || e.starts_with('⠸') || e.starts_with('⠼')
            || e.starts_with('⠴') || e.starts_with('⠦') || e.starts_with('⠧') || e.starts_with('⠇') || e.starts_with('⠏')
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

pub fn draw_graph(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(3)])
        .margin(1)
        .split(area);

    let graph = &app.tasks.graph;

    let mut lines: Vec<Line> = Vec::new();

    if graph.is_empty() {
        lines.push(Line::from(Span::styled(
            "No agent nodes yet. Submit a task to see the graph.",
            Style::default().fg(MUTED),
        )));
    } else {
        for node in &graph.nodes {
            render_node(&graph, node, 0, &mut lines);
        }
    }

    let nodes_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(BORDER))
        .title(" Agent Graph ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(Paragraph::new(Text::from(lines)).block(nodes_block), chunks[0]);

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

fn render_node(graph: &crate::model::graph::GraphData, node: &GraphNode, depth: usize, lines: &mut Vec<Line>) {
    let indent = "  ".repeat(depth);
    let selected = graph.selected == graph.nodes.iter().position(|n| n.id == node.id).unwrap_or(usize::MAX);
    let icon = node_icon(&node.state);
    let color = node_color(&node.state);

    let mut spans = vec![
        Span::styled(indent, Style::default()),
        Span::raw(format!("{} ", icon)),
    ];

    if selected {
        spans.push(Span::styled(
            format!("▸ {} [{}]", node.label, node.id),
            Style::default().fg(color).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ));
    } else {
        spans.push(Span::styled(
            format!("  {} [{}]", node.label, node.id),
            Style::default().fg(color),
        ));
    }
    lines.push(Line::from(spans));

    if graph.is_expanded(&node.id) {
        let child_indent = "  ".repeat(depth + 1);
        if !node.thinking_steps.is_empty() {
            lines.push(Line::from(vec![
                Span::styled(format!("{}Thinking steps:", child_indent), Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            ]));
            for step in node.thinking_steps.iter().rev().take(5) {
                let truncated = if step.len() > 100 {
                    format!("{}...", &step[..100])
                } else {
                    step.clone()
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{}  {}", child_indent, truncated), Style::default().fg(TEXT)),
                ]));
            }
            if node.thinking_steps.len() > 5 {
                lines.push(Line::from(vec![
                    Span::styled(format!("{}  ... {} more steps", child_indent, node.thinking_steps.len() - 5), Style::default().fg(MUTED)),
                ]));
            }
        }

        if !node.tool_calls.is_empty() {
            lines.push(Line::from(vec![
                Span::styled(format!("{}Tool calls:", child_indent), Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            ]));
            for tc in &node.tool_calls {
                let truncated = if tc.result.len() > 80 {
                    format!("{}...", &tc.result[..80])
                } else {
                    tc.result.clone()
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{}  🔧 {} → {}", child_indent, tc.tool, truncated), Style::default().fg(TEXT)),
                ]));
            }
        }

        if let Some(ref output) = node.output {
            lines.push(Line::from(vec![
                Span::styled(format!("{}Output:", child_indent), Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            ]));
            let truncated = if output.len() > 200 {
                format!("{}...", &output[..200])
            } else {
                output.clone()
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{}  {}", child_indent, truncated), Style::default().fg(SUCCESS)),
            ]));
        }
    }
}
