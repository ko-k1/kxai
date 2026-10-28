use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    widgets::{Block, BorderType, Borders, Cell, Row, Table},
};

use crate::app::App;
use crate::theme::*;

pub fn draw_task_list(f: &mut Frame, area: Rect, app: &App) {
    let header_style = Style::default()
        .fg(theme().muted)
        .bg(theme().surface)
        .add_modifier(Modifier::BOLD);

    let header = [
        "ID",
        "Session",
        "Description",
        "Kind",
        "State",
        "Verified",
        "Created",
    ]
    .iter()
    .map(|h| Cell::from(*h).style(header_style))
    .collect::<Row>()
    .height(1);

    // Rows are kept in tree order (children after their parent); the depth
    // indents a child under it.
    let depths: std::collections::HashMap<&str, usize> =
        koteli_protocol::task_tree(&app.task.list.tasks)
            .into_iter()
            .map(|(depth, task)| (task.id.as_str(), depth))
            .collect();
    let rows = app.task.list.tasks.iter().enumerate().map(|(i, task)| {
        let style = if i == app.task.list.selected {
            Style::default().bg(theme().selected)
        } else {
            Style::default()
        };
        let state_style = state_color(&task.state);
        let depth = depths.get(task.id.as_str()).copied().unwrap_or(0);
        let description = if depth == 0 {
            task.description.clone()
        } else {
            format!("{}└ {}", "  ".repeat(depth - 1), task.description)
        };
        Row::new(vec![
            Cell::from(task.id.split('-').nth(1).unwrap_or(&task.id)[..8].to_string()),
            Cell::from(task.session_label()).style(Style::default().fg(theme().muted)),
            Cell::from(description),
            Cell::from(task.kind.clone()),
            Cell::from(task.state.clone()).style(Style::default().fg(state_style)),
            Cell::from(task.verification_label().to_owned()),
            Cell::from(task.created_at.clone()),
        ])
        .style(style)
        .height(1)
    });

    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Length(9),
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(10),
            // WHY 10: the longest state, `UNVERIFIED`.
            Constraint::Length(10),
            Constraint::Length(16),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme().border))
            .title(" Tasks ")
            .title_style(
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD),
            ),
    );

    f.render_widget(table, area);
}
