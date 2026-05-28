use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
};

use crate::app::App;
use crate::model::Mode;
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
            .border_type(BorderType::Rounded)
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
            .border_type(BorderType::Rounded)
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
                    .border_type(BorderType::Rounded)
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
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Events ")
        .title_style(Style::default().fg(ACCENT));

    f.render_widget(
        Paragraph::new(Text::from(event_lines)).block(events_block),
        chunks[1],
    );
}
