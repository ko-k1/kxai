use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::Mode;
use crate::theme::*;

pub fn draw_task_detail(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(1)])
        .margin(1)
        .split(area);

    let task = match &app.mode {
        Mode::TaskDetail(id) => app.task.list.detail_task(id),
        _ => None,
    };

    if let Some(ref task) = task {
        let state_style = state_color(&task.state);
        let info = vec![
            Line::from(vec![
                Span::styled("ID: ", Style::default().fg(theme().muted)),
                Span::raw(&task.id),
            ]),
            Line::from(vec![
                Span::styled("Description: ", Style::default().fg(theme().muted)),
                Span::raw(&task.description),
            ]),
            Line::from(vec![
                Span::styled("Kind: ", Style::default().fg(theme().muted)),
                Span::raw(&task.kind),
                Span::raw("  "),
                Span::styled("State: ", Style::default().fg(theme().muted)),
                Span::styled(
                    &task.state,
                    Style::default()
                        .fg(state_style)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Created: ", Style::default().fg(theme().muted)),
                Span::raw(&task.created_at),
            ]),
        ];

        let info_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme().border))
            .title(" Task Detail ")
            .title_style(Style::default().fg(theme().accent));

        f.render_widget(Paragraph::new(info).block(info_block), chunks[0]);
    } else {
        let no_task = Paragraph::new(Line::from(Span::styled(
            "Task not found",
            Style::default().fg(theme().muted),
        )));
        f.render_widget(
            no_task.block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Plain)
                    .border_style(Style::default().fg(theme().border)),
            ),
            chunks[0],
        );
    }

    let mut event_lines: Vec<Line> = Vec::new();

    if app.task.list.is_thinking() {
        let spinner = app
            .task
            .list
            .thinking_animation
            .as_ref()
            .map_or("⠿", |a| a.current());
        event_lines.push(Line::from(Span::styled(
            format!("{spinner} Agent thinking..."),
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        )));
        event_lines.push(Line::from(Span::styled(
            "━".repeat(40),
            Style::default().fg(theme().border),
        )));
    }

    event_lines.extend(app.task.list.events.iter().rev().take(100).map(|e| {
        let color = if e.starts_with('✅') || e.starts_with('✔') {
            theme().success
        } else if e.starts_with('❌') || e.starts_with('✘') {
            theme().error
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
            theme().warn
        } else if e.starts_with('▶') || e.starts_with('📋') || e.starts_with('🤖') {
            theme().accent
        } else if e.starts_with('⚠') || e.starts_with('📝') {
            theme().warn
        } else if e.starts_with('🔨') {
            theme().accent
        } else {
            theme().text
        };
        Line::from(Span::styled(e.clone(), Style::default().fg(color)))
    }));

    let events_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().border))
        .title(" Events ")
        .title_style(Style::default().fg(theme().accent));

    f.render_widget(
        Paragraph::new(Text::from(event_lines)).block(events_block),
        chunks[1],
    );
}
