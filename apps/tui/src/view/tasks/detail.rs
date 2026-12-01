use koteli_protocol::TaskSummary;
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

/// The most attempt lines the info block shows; earlier ones are counted.
const MAX_ATTEMPT_LINES: usize = 4;

/// Where the task's time went, as `koteli-cli task status` shows it (S1):
/// `Queued`, the latest attempts after a count of earlier ones, and `Cost`.
fn timing_lines(task: &TaskSummary) -> Vec<Line<'static>> {
    let Some(timing) = &task.timing else {
        return Vec::new();
    };
    let attempts = timing.attempts.len();
    let hidden = attempts.saturating_sub(MAX_ATTEMPT_LINES);
    let field =
        |name: String| Span::styled(format!("{name}: "), Style::default().fg(theme().muted));
    let mut lines = Vec::new();
    for (index, (name, value)) in timing.rows().into_iter().enumerate() {
        // Row 0 is `Queued`, rows 1..=attempts the attempts, then `Cost`.
        let attempt = (1..=attempts)
            .contains(&index)
            .then(|| &timing.attempts[index - 1]);
        if attempt.is_some() && index <= hidden {
            if index == 1 {
                lines.push(Line::from(Span::styled(
                    format!("… {hidden} earlier attempts"),
                    Style::default().fg(theme().muted),
                )));
            }
            continue;
        }
        let color = match attempt.map(|attempt| attempt.outcome.as_str()) {
            Some("committed") => theme().success,
            Some("failed") => theme().error,
            Some("retried" | "cancelled") => theme().warn,
            _ => theme().text,
        };
        lines.push(Line::from(vec![
            field(name),
            Span::styled(value, Style::default().fg(color)),
        ]));
    }
    lines
}

/// The task's fields, checks, and timing, one line each before wrapping.
/// With `compact`, the checks take one line of counts instead of a line
/// each.
fn info_lines<'a>(task: &'a TaskSummary, timing: Vec<Line<'a>>, compact: bool) -> Vec<Line<'a>> {
    let state_style = state_color(&task.state);
    let mut info = vec![
        Line::from(vec![
            Span::styled("ID: ", Style::default().fg(theme().muted)),
            Span::raw(task.id.clone()),
        ]),
        Line::from(vec![
            Span::styled("Description: ", Style::default().fg(theme().muted)),
            Span::raw(task.description.clone()),
        ]),
        Line::from(vec![
            Span::styled("Kind: ", Style::default().fg(theme().muted)),
            Span::raw(task.kind.clone()),
            Span::raw("  "),
            Span::styled("State: ", Style::default().fg(theme().muted)),
            Span::styled(
                task.state.clone(),
                Style::default()
                    .fg(state_style)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Created: ", Style::default().fg(theme().muted)),
            Span::raw(task.created_at.clone()),
        ]),
        // WHY: the system's evidence, as `koteli-cli task status` shows
        // it (ADR-0013, AO5).
        Line::from(vec![
            Span::styled("Risk: ", Style::default().fg(theme().muted)),
            Span::raw(task.risk_label()),
            Span::raw("  "),
            Span::styled("Verification: ", Style::default().fg(theme().muted)),
            Span::styled(
                task.verification_line(),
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
        // WHY: the score tier routing picks the model by, as `task
        // status` shows it (model router).
        Line::from(vec![
            Span::styled("Complexity: ", Style::default().fg(theme().muted)),
            Span::raw(
                task.plan
                    .as_ref()
                    .and_then(|plan| plan.complexity.as_ref())
                    .map_or_else(|| "-".into(), |complexity| complexity.line()),
            ),
        ]),
        // WHY: why the attempt ran on a cheaper model than it was routed
        // to, as `task status` shows it (I-040).
        Line::from(vec![
            Span::styled("Routed: ", Style::default().fg(theme().muted)),
            Span::raw(
                task.plan
                    .as_ref()
                    .and_then(|plan| plan.routed.as_ref())
                    .map_or_else(|| "-".into(), |route| route.line()),
            ),
        ]),
    ];
    if compact {
        compact_fields(&mut info, task);
        if !task.checks.is_empty() {
            info.push(check_counts_line(task));
        }
        info.extend(timing);
        return info;
    }
    info.extend(task.checks.iter().take(MAX_CHECK_LINES).map(|check| {
        let color = match check.status_word() {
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
    info.extend(timing);
    info
}

/// Fold the fields for a short screen: drop the ones with nothing to say
/// (`-`), and put `Created` to the minute on the kind and state line.
fn compact_fields(info: &mut Vec<Line<'_>>, task: &TaskSummary) {
    let label = |line: &Line| line.spans.first().map(|span| span.content.to_string());
    info.retain(|line| {
        let empty = line.spans.len() == 2 && line.spans[1].content == "-";
        !empty && label(line).as_deref() != Some("Created: ")
    });
    if let Some(kind) = info
        .iter_mut()
        .find(|line| label(line).as_deref() == Some("Kind: "))
    {
        let created = task.created_at.get(..16).unwrap_or(&task.created_at);
        kind.spans.push(Span::raw("  "));
        kind.spans.push(Span::styled(
            "Created: ",
            Style::default().fg(theme().muted),
        ));
        kind.spans.push(Span::raw(created.to_owned()));
    }
}

/// `Checks: 3 passed, 3 skipped, 1 recorded`, counted by the shown status
/// in the order first seen, with a failure in the error colour.
fn check_counts_line(task: &TaskSummary) -> Line<'static> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for check in &task.checks {
        // WHY the shown word: a claims check is stored as passed but judges
        // nothing, so it is counted as recorded (I-082 F7).
        let word = check.status_word();
        match counts.iter_mut().find(|(status, _)| *status == word) {
            Some((_, count)) => *count += 1,
            None => counts.push((word, 1)),
        }
    }
    let failed = counts.iter().any(|(status, _)| *status == "failed");
    let text = counts
        .iter()
        .map(|(status, count)| format!("{count} {status}"))
        .collect::<Vec<_>>()
        .join(", ");
    Line::from(vec![
        Span::styled("Checks: ", Style::default().fg(theme().muted)),
        Span::styled(
            text,
            Style::default().fg(if failed { theme().error } else { theme().text }),
        ),
    ])
}

/// The rows `line` takes when word-wrapped to `width`, as
/// `Wrap { trim: false }` lays it out: greedy at spaces, a word longer
/// than the width broken across rows.
fn wrapped_rows(line: &Line, width: usize) -> usize {
    use unicode_width::UnicodeWidthStr;
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    let mut rows = 1;
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let word_width = word.trim_end_matches(' ').width();
        if used > 0 && used + word_width > width {
            rows += 1;
            used = 0;
        }
        if word_width > width {
            rows += (word_width - 1) / width;
            used = word_width % width;
        } else {
            used += word_width;
        }
        used += word.width() - word_width;
    }
    rows
}

/// Rows the Events pane keeps however long the task's fields are.
const MIN_EVENT_ROWS: usize = 5;

pub fn draw_task_detail(f: &mut Frame, area: Rect, app: &App) {
    let task = match &app.mode {
        Mode::TaskDetail(id) => app.task.list.detail_task(id),
        _ => None,
    };
    // WHY measured after wrapping: a fixed count of rows cut a long
    // attempt line at `read at world v` (I-082 F5). Margin and borders
    // take four columns.
    let inner_width = area.width.saturating_sub(4).max(1) as usize;
    let height_of = |info: &[Line]| {
        info.iter()
            .map(|line| wrapped_rows(line, inner_width))
            .sum::<usize>()
            .max(1)
    };
    // WHY compact on a short screen: the Events pane keeps its rows, and
    // the timing lines below the checks stay whole (I-082 F5 at 80x24).
    let room = (area.height as usize).saturating_sub(2 + 2 + 2 + MIN_EVENT_ROWS);
    let timing = || task.as_ref().map(timing_lines).unwrap_or_default();
    let mut info = task
        .as_ref()
        .map(|task| info_lines(task, timing(), false))
        .unwrap_or_default();
    if height_of(&info) > room
        && let Some(task) = task.as_ref()
    {
        info = info_lines(task, timing(), true);
    }
    let info_height = height_of(&info).min(room.max(1));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(info_height as u16 + 2),
            Constraint::Min(1),
        ])
        .margin(1)
        .split(area);

    if task.is_some() {
        let info_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme().border))
            .title(" Task Detail ")
            .title_style(Style::default().fg(theme().accent));

        f.render_widget(
            Paragraph::new(info)
                .block(info_block)
                .wrap(ratatui::widgets::Wrap { trim: false }),
            chunks[0],
        );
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

    // WHY the open task's own: one list of every live event showed other
    // tasks' events, and none from before the TUI connected (I-082 F5).
    let task_events = app.task.list.detail_events.as_ref().filter(|events| {
        task.as_ref()
            .is_some_and(|task| task.id == events.task_id.to_string())
    });
    if task_events.is_none_or(|events| events.by_cursor.is_empty()) {
        let note = if task_events.is_some_and(|events| events.loaded) {
            "No events kept for this task"
        } else {
            "Loading events…"
        };
        event_lines.push(Line::from(Span::styled(
            note,
            Style::default().fg(theme().muted),
        )));
    }
    let texts = task_events
        .into_iter()
        .flat_map(|events| events.by_cursor.values());
    event_lines.extend(texts.rev().take(100).map(|e| {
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
    use koteli_protocol::{
        TaskAttempt, TaskCheck, TaskComplexity, TaskCost, TaskPlan, TaskRoute, TaskSummary,
        TaskTiming, TaskUsage,
    };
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
                complexity: None,
                routed: None,
                after: Vec::new(),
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
        assert!(text.contains("Complexity: -"), "{text}");
        assert!(text.contains("Syntax: passed"), "{text}");
        assert!(
            text.contains("TypeCheck: skipped (no materialized project checkout)"),
            "{text}"
        );
        assert!(text.contains(" Events "), "{text}");
    }

    #[test]
    fn a_stale_task_shows_what_it_earned_and_what_changed_since() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: "Merged".into(),
            verification: Some("STALE".into()),
            verification_detail: Some("was VERIFIED; changed since: src/a.rs".into()),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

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

        assert!(
            text.contains("Verification: STALE (was VERIFIED; changed since: src/a.rs)"),
            "{text}"
        );
    }

    #[test]
    fn the_detail_shows_the_complexity_score_its_tier_and_factors() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: "Merged".into(),
            plan: Some(TaskPlan {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: vec![vec!["src/auth/session.rs".into()]],
                reasons: vec!["one writable target".into()],
                unresolved: Vec::new(),
                complexity: Some(TaskComplexity {
                    score: "0.23".into(),
                    tier: "fast".into(),
                    factors: vec!["files 1 (+0.03)".into(), "security 1 (+0.15)".into()],
                }),
                routed: Some(TaskRoute {
                    profile: "fast".into(),
                    from: "powerful".into(),
                    reason: "$0.25 left".into(),
                }),
                after: Vec::new(),
            }),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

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

        assert!(
            text.contains("Complexity: 0.23 fast: files 1 (+0.03), security 1 (+0.15)"),
            "{text}"
        );
        assert!(
            text.contains("Routed: fast, routed from powerful: $0.25 left"),
            "{text}"
        );
    }

    /// F5 at 80x24: a task with many checks counts them on one line, so
    /// its attempt stays whole and the Events pane keeps its rows.
    #[test]
    fn a_short_screen_counts_the_checks_and_keeps_the_events() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        let check = |name: &str, status: &str| TaskCheck {
            name: name.into(),
            status: status.into(),
            message: None,
        };
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "Append a marker comment to each target.".into(),
            kind: "implement".into(),
            state: "Merged".into(),
            created_at: "2026-12-01T00:58:11.357594641+00:00".into(),
            plan: Some(TaskPlan {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: vec![vec!["src/util.rs".into()]],
                reasons: vec!["one writable target".into()],
                unresolved: Vec::new(),
                complexity: Some(TaskComplexity {
                    score: "0.08".into(),
                    tier: "fast".into(),
                    factors: vec![
                        "files 1 (+0.02)".into(),
                        "new work 1 (+0.05)".into(),
                        "coverage gap 1 (+0.01)".into(),
                    ],
                }),
                routed: None,
                after: Vec::new(),
            }),
            checks: vec![
                check("UTF-8", "passed"),
                check("TypeCheck", "skipped"),
                check("Lint", "skipped"),
                check("SourcePolicy", "passed"),
                check("Tests", "skipped"),
                check("Semantic", "passed"),
                check("Claims", "passed"),
            ],
            timing: Some(TaskTiming {
                queued_ms: Some(1),
                attempts: vec![TaskAttempt {
                    outcome: "committed".into(),
                    agent_ms: Some(14),
                    workflow_ms: Some(3),
                    world_version: Some(0),
                    usage: Some(TaskUsage {
                        model: Some("stub".into()),
                        model_calls: 2,
                        input_tokens: 20,
                        output_tokens: 10,
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        app.task.list.open_detail(id);
        app.task
            .list
            .load_task_events(id, vec![(1, "Task created".into())]);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let frame = terminal
            .draw(|f| draw_task_detail(f, f.area(), &app))
            .unwrap();
        let text: String = (0..24)
            .map(|y| {
                (0..80)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();

        // WHY recorded: the claims check judges nothing (I-082 F7).
        assert!(
            text.contains("Checks: 3 passed, 3 skipped, 1 recorded"),
            "{text}"
        );
        assert!(text.contains("Created: 2026-12-01T00:58"), "{text}");
        assert!(!text.contains("Routed: -"), "{text}");
        assert!(text.contains("read at world v0"), "{text}");
        assert!(text.contains("Task created"), "{text}");
    }

    /// F5: the Events pane shows the open task's own events, newest
    /// first, and says so when the daemon kept none.
    #[test]
    fn the_events_pane_shows_only_the_open_tasks_events() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "expire sessions".into(),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        app.task.list.push_event("another task's event");
        let render = |app: &App| {
            let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
            let frame = terminal
                .draw(|f| draw_task_detail(f, f.area(), app))
                .unwrap();
            (0..30)
                .map(|y| {
                    (0..80)
                        .map(|x| frame.buffer[(x, y)].symbol())
                        .collect::<String>()
                        + "\n"
                })
                .collect::<String>()
        };

        app.task.list.open_detail(id);
        assert!(render(&app).contains("Loading events…"));
        app.task.list.load_task_events(id, Vec::new());
        assert!(render(&app).contains("No events kept for this task"));
        app.task.list.load_task_events(
            id,
            vec![(2, "Task created".into()), (3, "Task started".into())],
        );

        let text = render(&app);
        assert!(!text.contains("another task's event"), "{text}");
        let created = text.find("Task created").expect(&text);
        let started = text.find("Task started").expect(&text);
        assert!(started < created, "newest first:\n{text}");
    }

    /// F5: at 80 columns a long attempt line wraps whole, with the
    /// pane grown to hold it, instead of ending at `read at world v`.
    #[test]
    fn a_long_attempt_line_wraps_whole_at_80_columns() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        let attempt = TaskAttempt {
            outcome: "committed".into(),
            agent_ms: Some(83_400),
            human_wait_ms: 12_000,
            workflow_ms: Some(9_100),
            world_version: Some(37),
            ..Default::default()
        };
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "add a public function sub with a unit test, next to add, and keep the module documented".into(),
            kind: "implementer".into(),
            state: "Merged".into(),
            timing: Some(TaskTiming {
                queued_ms: Some(1_200),
                attempts: vec![attempt],
                ..Default::default()
            }),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        for width in [80u16, 140] {
            let mut terminal = Terminal::new(TestBackend::new(width, 40)).unwrap();
            let frame = terminal
                .draw(|f| draw_task_detail(f, f.area(), &app))
                .unwrap();
            let text: String = (0..40)
                .map(|y| {
                    (0..width)
                        .map(|x| frame.buffer[(x, y)].symbol())
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            let flat = text
                .replace('│', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let line = app.task.list.tasks[0].timing.as_ref().unwrap().rows()[1]
                .1
                .clone();
            assert!(
                flat.contains(&line.split_whitespace().collect::<Vec<_>>().join(" ")),
                "at {width} the attempt line `{line}` is cut:\n{text}"
            );
            assert!(
                flat.contains("keep the module documented"),
                "at {width}:\n{text}"
            );
            assert!(text.contains(" Events "), "at {width}:\n{text}");
        }
    }

    #[test]
    fn the_detail_shows_where_the_time_went_latest_attempts_first_counted() {
        let mut app = App::new_disconnected();
        let id = TaskId::new();
        let attempt = |outcome: &str, failure: Option<&str>, agent_ms: u64| TaskAttempt {
            outcome: outcome.into(),
            failure: failure.map(Into::into),
            agent_ms: Some(agent_ms),
            ..Default::default()
        };
        let mut attempts: Vec<TaskAttempt> = (0..5)
            .map(|n| attempt("retried", Some("checks"), 1_000 + n * 100))
            .collect();
        attempts.push(attempt("committed", None, 2_500));
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "expire sessions".into(),
            kind: "implement".into(),
            state: "Merged".into(),
            timing: Some(TaskTiming {
                queued_ms: Some(1_200),
                attempts,
                cost: Some(TaskCost {
                    micro_usd: 183_000,
                    unpriced_tokens: 0,
                }),
                prices_as_of: Some("2026-11-01".into()),
                tree_cost: None,
            }),
            ..Default::default()
        }];
        app.mode = Mode::TaskDetail(id);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        let frame = terminal
            .draw(|f| draw_task_detail(f, f.area(), &app))
            .unwrap();
        let text: String = (0..30)
            .map(|y| {
                (0..100)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();

        assert!(text.contains("Queued: 1.2s"), "{text}");
        assert!(text.contains("… 2 earlier attempts"), "{text}");
        assert!(!text.contains("Attempt 2:"), "{text}");
        assert!(
            text.contains("Attempt 3: retried (checks); agent 1.2s"),
            "{text}"
        );
        assert!(
            text.contains("Attempt 6: applied to the working tree; agent 2.5s"),
            "{text}"
        );
        assert!(
            text.contains("Cost: $0.1830 (prices as of 2026-11-01)"),
            "{text}"
        );
        assert!(
            text.contains(" Events "),
            "the events block still fits: {text}"
        );
    }
}
