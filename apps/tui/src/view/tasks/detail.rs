use koteli_shared::event::{EventLineTone, event_line_tone};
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

/// The most check lines the info block shows; the rest are counted.
const MAX_CHECK_LINES: usize = 8;

pub fn draw_task_detail(f: &mut Frame, area: Rect, app: &App) {
    let task = match &app.mode {
        Mode::TaskDetail(id) => app.task.list.detail_task(id),
        _ => None,
    };
    let info_lines = task.as_ref().map_or(1, |task| {
        6 + task.checks.len().min(MAX_CHECK_LINES)
            + usize::from(task.checks.len() > MAX_CHECK_LINES)
    });
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(info_lines as u16 + 2),
            Constraint::Min(1),
        ])
        .margin(1)
        .split(area);

    if let Some(ref task) = task {
        let state_style = state_color(&task.state);
        let mut info = vec![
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
            // WHY: the system's evidence, as `koteli-cli task status` shows
            // it (ADR-0013, AO5).
            Line::from(vec![
                Span::styled("Risk: ", Style::default().fg(theme().muted)),
                Span::raw(task.risk_label()),
                Span::raw("  "),
                Span::styled("Verification: ", Style::default().fg(theme().muted)),
                Span::styled(
                    task.verification_label(),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
            ]),
            // WHY: the system's decision, as `task status` shows it (AO2).
            Line::from(vec![
                Span::styled("Plan: ", Style::default().fg(theme().muted)),
                Span::raw(
                    task.plan
                        .as_ref()
                        .map_or_else(|| "-".into(), |plan| plan.line()),
                ),
            ]),
        ];
        info.extend(task.checks.iter().take(MAX_CHECK_LINES).map(|check| {
            let color = match check.status.as_str() {
                "passed" => theme().success,
                "failed" => theme().error,
                _ => theme().muted,
            };
            Line::from(vec![
                Span::styled(
                    format!("  {}: ", check.name),
                    Style::default().fg(theme().muted),
                ),
                Span::styled(check.line(), Style::default().fg(color)),
            ])
        }));
        if task.checks.len() > MAX_CHECK_LINES {
            info.push(Line::from(Span::styled(
                format!("  … {} more checks", task.checks.len() - MAX_CHECK_LINES),
                Style::default().fg(theme().muted),
            )));
        }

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
        let color = match event_line_tone(e) {
            EventLineTone::Success => theme().success,
            EventLineTone::Failure => theme().error,
            EventLineTone::Thinking | EventLineTone::Attention => theme().warn,
            EventLineTone::Progress => theme().accent,
            EventLineTone::Neutral => theme().text,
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

#[cfg(test)]
mod tests {
    use koteli_protocol::{TaskCheck, TaskPlan, TaskSummary};
    use koteli_shared::id::TaskId;
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    #[test]
    fn the_detail_shows_the_system_evidence() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        let check = |name: &str, status: &str, message: Option<&str>| TaskCheck {
            name: name.into(),
            status: status.into(),
            message: message.map(Into::into),
        };
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: "Merged".into(),
            risk: Some("high".into()),
            verification: Some("PARTIAL".into()),
            checks: vec![
                check("Syntax", "passed", None),
                check(
                    "TypeCheck",
                    "skipped",
                    Some("no materialized project checkout"),
                ),
            ],
            plan: Some(TaskPlan {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: vec![vec!["src/auth/session.rs".into()]],
                reasons: vec!["one writable target".into()],
                unresolved: Vec::new(),
            }),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

        // WHY the returned frame: the backend buffer can keep stale
        // symbols a real diff would resend (L4).
        let frame = terminal
            .draw(|f| draw_task_detail(f, f.area(), &app))
            .unwrap();
        let text: String = (0..24)
            .map(|y| {
                (0..100)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();

        assert!(text.contains("Risk: high  Verification: PARTIAL"), "{text}");
        assert!(
            text.contains("Plan: single (worker), 1 step: [src/auth/session.rs]"),
            "{text}"
        );
        assert!(text.contains("Syntax: passed"), "{text}");
        assert!(
            text.contains("TypeCheck: skipped (no materialized project checkout)"),
            "{text}"
        );
        assert!(text.contains(" Events "), "{text}");
    }
}
