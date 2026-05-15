use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table,
    },
};

use crate::app::{App, Mode};

const ACCENT: Color = Color::Rgb(88, 166, 255);
const SUCCESS: Color = Color::Rgb(63, 185, 80);
const WARN: Color = Color::Rgb(210, 153, 34);
const ERROR: Color = Color::Rgb(248, 81, 73);
const MUTED: Color = Color::Rgb(139, 148, 158);
const SURFACE: Color = Color::Rgb(22, 27, 34);
const BORDER: Color = Color::Rgb(48, 54, 61);
const SELECTED: Color = Color::Rgb(33, 38, 45);
const TEXT: Color = Color::Rgb(230, 237, 243);

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(area);

    draw_body(f, chunks[0], app);
    draw_status_bar(f, chunks[1], app);
}

fn draw_body(f: &mut Frame, area: Rect, app: &mut App) {
    if !app.connected {
        draw_disconnected(f, area);
        return;
    }

    match &app.mode {
        Mode::TaskList => draw_task_list(f, area, app),
        Mode::TaskDetail(_) => draw_task_detail(f, area, app),
        Mode::Submit => draw_submit(f, area, app),
    }
}

fn draw_disconnected(f: &mut Frame, area: Rect) {
    let text = Text::from(Line::from(vec![
        Span::styled("kxai Daemon Not Running\n\n", Style::default().fg(WARN).add_modifier(Modifier::BOLD)),
        Span::raw("Start the daemon with: "),
        Span::styled("kxaid", Style::default().fg(ACCENT)),
        Span::raw("\nThen press "),
        Span::styled("r", Style::default().fg(ACCENT)),
        Span::raw(" to retry, or "),
        Span::styled("q", Style::default().fg(ERROR)),
        Span::raw(" to quit."),
    ]));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(WARN))
        .title(" Disconnected ")
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    let area = centered_rect(area, 60, 30);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

fn draw_task_list(f: &mut Frame, area: Rect, app: &mut App) {
    let header_style = Style::default()
        .fg(MUTED)
        .bg(SURFACE)
        .add_modifier(Modifier::BOLD);

    let header = ["ID", "Description", "Kind", "State", "Created"]
        .iter()
        .map(|h| Cell::from(*h).style(header_style))
        .collect::<Row>()
        .height(1);

    let rows = app.tasks.iter().enumerate().map(|(i, task)| {
        let style = if i == app.selected {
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

fn draw_task_detail(f: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(1)])
        .margin(1)
        .split(area);

    // Info block
    let task = app.detail_task();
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
                Span::styled(&task.state, Style::default().fg(state_style).add_modifier(Modifier::BOLD)),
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
        f.render_widget(no_task.block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(BORDER)),
        ), chunks[0]);
    }

    // Events block
    let events: Vec<Line> = app
        .events
        .iter()
        .rev()
        .take(100)
        .map(|e| {
            let _event_type = e.split(' ').next().unwrap_or(e);
            let color = if e.contains("Completed") || e.contains("Passed") {
                SUCCESS
            } else if e.contains("Failed") || e.contains("Error") {
                ERROR
            } else if e.contains("Started") || e.contains("Spawned") {
                ACCENT
            } else {
                TEXT
            };
            Line::from(Span::styled(e.clone(), Style::default().fg(color)))
        })
        .collect();

    let events_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Events ")
        .title_style(Style::default().fg(ACCENT));

    f.render_widget(
        Paragraph::new(Text::from(events)).block(events_block),
        chunks[1],
    );
}

fn draw_submit(f: &mut Frame, area: Rect, _app: &mut App) {
    let text = Text::from(Line::from(Span::styled(
        "Submit form — coming soon.\nPress Esc to go back.",
        Style::default().fg(MUTED),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Submit Task ")
        .title_style(Style::default().fg(ACCENT));
    f.render_widget(Paragraph::new(text).block(block).centered(), area);
}

fn draw_status_bar(f: &mut Frame, area: Rect, app: &mut App) {
    let connected_color = if app.connected { SUCCESS } else { ERROR };
    let task_count = app.tasks.len();
    let running = app
        .tasks
        .iter()
        .filter(|t| t.state == "running" || t.state == "in_progress")
        .count();

    let mode_hint = match app.mode {
        Mode::TaskList => "[j/k] nav  [Enter] detail  [r] refresh  [c] cancel  [q] quit",
        Mode::TaskDetail(_) => "[Esc] back  [c] cancel  [t] retry  [q] quit",
        Mode::Submit => "[Esc] back",
    };

    let status = Line::from(vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(
            if app.connected { "Connected" } else { "Disconnected" },
            Style::default().fg(connected_color),
        ),
        Span::raw(" | "),
        Span::styled(
            format!("Tasks: {task_count}"),
            Style::default().fg(TEXT),
        ),
        Span::raw(" | "),
        Span::styled(
            format!("Running: {running}"),
            Style::default().fg(ACCENT),
        ),
        Span::raw("  "),
        Span::styled(mode_hint, Style::default().fg(MUTED)),
        Span::raw("  "),
        Span::styled(&app.status_message, Style::default().fg(MUTED)),
    ]);

    let block = Block::default()
        .style(Style::default().bg(SURFACE).fg(TEXT));
    f.render_widget(Paragraph::new(status).block(block), area);
}

fn state_color(state: &str) -> Color {
    match state {
        "running" | "in_progress" => ACCENT,
        "completed" | "success" => SUCCESS,
        "failed" => ERROR,
        "queued" | "pending" => WARN,
        "cancelled" => MUTED,
        _ => TEXT,
    }
}

fn centered_rect(r: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
        ])
        .split(popup[1])[1]
}
