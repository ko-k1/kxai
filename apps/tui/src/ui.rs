use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, Wrap},
};

use crate::app::{App, FocusField, Mode};
use crate::chat_ui::{ChatEntryKind, ChatUi};
use crate::markdown;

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
        Mode::Chat => draw_chat(f, area, app),
    }
}

fn draw_disconnected(f: &mut Frame, area: Rect) {
    let text = Text::from(Line::from(vec![
        Span::styled(
            "kxai Daemon Not Running\n\n",
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        ),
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

    if app.is_thinking() {
        let spinner = app.thinking_animation.as_ref().map_or("⠿", |a| a.current());
        event_lines.push(Line::from(Span::styled(
            format!("{spinner} Agent thinking..."),
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        )));
        event_lines.push(Line::from(Span::styled(
            "━".repeat(40),
            Style::default().fg(BORDER),
        )));
    }

    event_lines.extend(app.events.iter().rev().take(100).map(|e| {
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

fn draw_submit(f: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Length(3),
        ])
        .margin(2)
        .split(area);

    let desc_focus = app.focus_field == FocusField::Description;
    let desc_border = if desc_focus { ACCENT } else { BORDER };
    let desc_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(desc_border))
        .title(" Description ")
        .title_style(Style::default().fg(if desc_focus { ACCENT } else { MUTED }));
    let desc_text = if app.description.is_empty() && !desc_focus {
        Span::styled(
            "Describe what you want to accomplish...",
            Style::default().fg(MUTED),
        )
    } else {
        Span::raw(&app.description)
    };
    f.render_widget(
        Paragraph::new(Text::from(Line::from(desc_text))).block(desc_block),
        chunks[0],
    );

    let targets_focus = app.focus_field == FocusField::Targets;
    let targets_border = if targets_focus { ACCENT } else { BORDER };
    let targets_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(targets_border))
        .title(" Targets (one per line) ")
        .title_style(Style::default().fg(if targets_focus { ACCENT } else { MUTED }));
    let targets_text = if app.targets.is_empty() && !targets_focus {
        Span::styled("file1.rs\nfile2.rs\n...", Style::default().fg(MUTED))
    } else {
        Span::raw(&app.targets)
    };
    f.render_widget(
        Paragraph::new(Text::from(Line::from(targets_text))).block(targets_block),
        chunks[1],
    );

    let actions = Line::from(vec![
        Span::styled(
            "  [Enter] Submit  ",
            Style::default().fg(if !app.description.is_empty() {
                SUCCESS
            } else {
                MUTED
            }),
        ),
        Span::styled("[Esc] Cancel", Style::default().fg(ERROR)),
    ]);
    let actions_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Actions ")
        .title_style(Style::default().fg(MUTED));
    f.render_widget(
        Paragraph::new(actions).block(actions_block).centered(),
        chunks[2],
    );
}

fn draw_chat(f: &mut Frame, area: Rect, app: &mut App) {
    let chat = match app.chat_ui.as_mut() {
        Some(c) => c,
        None => return,
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(3)])
        .split(area);

    let mut lines: Vec<Line> = Vec::new();
    let mut line_offsets: Vec<usize> = Vec::new();

    for (_entry_idx, entry) in chat.entries.iter().enumerate() {
        line_offsets.push(lines.len());
        let (prefix, color) = match entry.kind {
            ChatEntryKind::UserMessage => ("You", ACCENT),
            ChatEntryKind::AssistantToken => ("AI", SUCCESS),
            ChatEntryKind::ToolCall => ("Tool", WARN),
            ChatEntryKind::ToolSuccess => ("  OK", SUCCESS),
            ChatEntryKind::ToolError => ("  ERR", ERROR),
            ChatEntryKind::System => ("", MUTED),
        };

        if entry.kind == ChatEntryKind::AssistantToken {
            lines.push(Line::from(Span::styled(
                format!("[{prefix}] "),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )));
            let avail = chunks[0].width.saturating_sub(2) as usize;
            markdown::render_markdown_into(&mut lines, &entry.text, Some(avail));
        } else if prefix.is_empty() {
            lines.push(Line::from(Span::styled(&entry.text, Style::default().fg(color))));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("[{prefix}] "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(&entry.text, Style::default().fg(TEXT)),
            ]));
        }
    }

    if line_offsets.is_empty() {
        let msg_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(BORDER))
            .title(" Chat ")
            .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));
        f.render_widget(Paragraph::new(Text::from("")).block(msg_block), chunks[0]);
        render_chat_input(f, chat, app.thinking_wave_phase, chunks[1]);
        return;
    }

    let widget_lines = (chunks[0].height.saturating_sub(2)) as usize;
    let max_scroll = lines.len().saturating_sub(widget_lines).max(0);
    if chat.auto_scroll {
        chat.scroll = max_scroll;
    } else {
        chat.scroll = chat.scroll.min(max_scroll);
    }
    if chat.scroll >= max_scroll {
        chat.auto_scroll = true;
    }
    let scroll_pos = chat.scroll;
    let entry_idx = line_offsets
        .iter()
        .rposition(|&o| o <= scroll_pos)
        .unwrap_or(0);
    let scroll_line = line_offsets[entry_idx];
    let scroll_line_end = line_offsets
        .get(entry_idx + 1)
        .copied()
        .unwrap_or(lines.len());
    let styled_lines: Vec<Line> = lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            if i >= scroll_line && i < scroll_line_end {
                line.style(Style::default().bg(SELECTED))
            } else {
                line
            }
        })
        .collect();

    let msg_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .title(" Chat ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    let msg_para = Paragraph::new(Text::from(styled_lines))
        .block(msg_block)
        .scroll((scroll_pos as u16, 0))
        .wrap(Wrap { trim: false });
    f.render_widget(msg_para, chunks[0]);

    render_chat_input(f, chat, app.thinking_wave_phase, chunks[1]);
}

fn render_chat_input(f: &mut Frame, chat: &ChatUi, thinking_wave_phase: f64, area: Rect) {
    let input_border = if chat.agent_busy { MUTED } else { ACCENT };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(input_border))
        .title(" Input ")
        .title_style(Style::default().fg(if chat.agent_busy { MUTED } else { ACCENT }));
    let input_line = if chat.agent_busy {
        let spinner = chat.thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner.chars().enumerate().map(|(i, c)| {
            let angle = phase + i as f64 * 0.2;
            let shaped = angle + 0.35 * (2.0 * angle).sin();
            let w = (shaped.sin() + 1.0) * 0.5;
            let r = (90.0 + (245.0 - 90.0) * w) as u8;
            let g = (95.0 + (248.0 - 95.0) * w) as u8;
            let b = (105.0 + (250.0 - 105.0) * w) as u8;
            Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
        }).collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text.chars().enumerate().map(|(i, c)| {
                let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            }).collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            Line::from(spans)
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(&chat.input));
            Line::from(spans)
        }
    } else {
        Line::from(Span::raw(&chat.input))
    };
    f.render_widget(
        Paragraph::new(Text::from(input_line)).block(input_block),
        area,
    );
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
        Mode::TaskList => {
            "[j/k] nav  [Enter] detail  [n] new  [c] cancel  [r] refresh  [i] chat  [q] quit"
        }
        Mode::TaskDetail(_) => "[Esc] back  [c] cancel  [t] retry  [q] quit",
        Mode::Submit => "[Tab] switch  [Enter] submit  [Esc] back",
        Mode::Chat => "[Enter] send  [Esc] back  [/] commands  [q] quit",
    };

    let status = Line::from(vec![
        Span::styled("●", Style::default().fg(connected_color)),
        Span::raw(" "),
        Span::styled(
            if app.connected {
                "Connected"
            } else {
                "Disconnected"
            },
            Style::default().fg(connected_color),
        ),
        Span::raw(" | "),
        Span::styled(format!("Tasks: {task_count}"), Style::default().fg(TEXT)),
        Span::raw(" | "),
        Span::styled(format!("Running: {running}"), Style::default().fg(ACCENT)),
        Span::raw("  "),
        Span::styled(mode_hint, Style::default().fg(MUTED)),
        Span::raw("  "),
        Span::styled(&app.status_message, Style::default().fg(MUTED)),
    ]);

    let block = Block::default().style(Style::default().bg(SURFACE).fg(TEXT));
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
