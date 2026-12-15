use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    widgets::{Block, BorderType, Borders, Cell, Row, Table},
};

use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::theme::*;

/// The width from which the list shows `Created`.
const SHOW_CREATED_FROM: u16 = 110;

pub fn draw_task_list(f: &mut Frame, area: Rect, app: &App) {
    let header_style = Style::default()
        .fg(theme().muted)
        .bg(theme().surface)
        .add_modifier(Modifier::BOLD);

    // WHY: below this width `Created` gives its 16 columns to the
    // description, which would otherwise shrink to nothing at 80 columns.
    let show_created = area.width >= SHOW_CREATED_FROM;
    let mut headers = vec!["ID", "Session", "Description", "Kind", "State", "Verified"];
    if show_created {
        headers.push("Created");
    }
    let header = headers
        .iter()
        .map(|h| Cell::from(*h).style(header_style))
        .collect::<Row>()
        .height(1);
    // WHY measured: a fixed width cut `implementer` to `implemen` (I-082 F5).
    let widest = |header: &str, value: fn(&koteli_protocol::TaskSummary) -> &str| {
        app.task
            .list
            .tasks
            .iter()
            .map(|task| value(task).width())
            .chain([header.width()])
            .max()
            .unwrap_or(0) as u16
    };
    let kind_width = widest("Kind", |task| &task.kind);
    let state_width = widest("State", |task| &task.state);
    // The description's share: the inner width less the fixed columns and
    // the one-cell gap between each pair of columns.
    let fixed = 10 + 9 + kind_width + state_width + 10 + if show_created { 16 } else { 0 };
    let gaps = headers.len() as u16 - 1;
    let description_width = area.width.saturating_sub(2 + fixed + gaps) as usize;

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
        let description = crate::markdown::ellipsize(&description, description_width);
        let mut cells = vec![
            Cell::from(task.id_label()),
            Cell::from(task.session_label()).style(Style::default().fg(theme().muted)),
            Cell::from(description),
            Cell::from(task.kind.clone()),
            Cell::from(task.state.clone()).style(Style::default().fg(state_style)),
            Cell::from(task.verification_label().to_owned()),
        ];
        if show_created {
            cells.push(Cell::from(task.created_at.clone()));
        }
        Row::new(cells).style(style).height(1)
    });

    let mut widths = vec![
        Constraint::Length(10),
        Constraint::Length(9),
        Constraint::Fill(1),
        Constraint::Length(kind_width),
        Constraint::Length(state_width),
        // WHY 10: the longest verification, `UNVERIFIED`.
        Constraint::Length(10),
    ];
    if show_created {
        widths.push(Constraint::Length(16));
    }
    let table = Table::new(rows, widths).header(header).block(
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
    // The table starts at its first row: below the border and the header.
    let tasks = app.task.list.tasks.len();
    if app.task.list.selected < tasks {
        let inner = area.inner(ratatui::layout::Margin::new(1, 1));
        let top = inner.y.saturating_add(1);
        let rows = Rect {
            y: top,
            height: inner.bottom().saturating_sub(top).min(tasks as u16),
            ..inner
        };
        let chosen = top.saturating_add(app.task.list.selected as u16);
        crate::view::row_fade::fade_rows(f.buffer_mut(), rows, chosen);
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::TaskSummary;
    use koteli_shared::id::TaskId;
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    fn rendered(app: &App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
        let frame = terminal.draw(|f| draw_task_list(f, f.area(), app)).unwrap();
        (0..8)
            .map(|y| {
                (0..width)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// btop's process list: the rows recede with their distance from the
    /// chosen task, which keeps its colours, and the header stays.
    #[test]
    fn the_rows_fade_around_the_chosen_task() {
        let mut app = App::new_disconnected();
        app.task.list.tasks = ["first", "second", "third", "fourth", "fifth"]
            .map(|description| TaskSummary {
                id: TaskId::new().to_string(),
                description: description.into(),
                kind: "implementer".into(),
                state: "Running".into(),
                ..Default::default()
            })
            .to_vec();
        app.task.list.selected = 2;
        let draw = || {
            let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
            let frame = terminal
                .draw(|f| draw_task_list(f, f.area(), &app))
                .unwrap();
            frame.buffer.clone()
        };
        let plain = crate::view::row_fade::without_row_fade(draw);
        let shown = draw();
        let receded =
            crate::view::row_fade::assert_faded_around(&plain, &shown, "third", &["Description"]);
        assert_eq!(receded, 4, "every other task");
    }

    /// F5: the kind and state are whole at 80 and 140 columns, and the
    /// description keeps room at 80.
    #[test]
    fn kind_and_state_are_never_cut() {
        let mut app = App::new_disconnected();
        app.task.list.tasks = vec![TaskSummary {
            id: TaskId::new().to_string(),
            description: "add a sub function".into(),
            kind: "implementer".into(),
            state: "AwaitingApproval".into(),
            ..Default::default()
        }];
        for width in [80, 140] {
            let text = rendered(&app, width);
            assert!(text.contains("implementer"), "at {width}:\n{text}");
            assert!(text.contains("AwaitingApproval"), "at {width}:\n{text}");
            assert!(text.contains("add a sub"), "at {width}:\n{text}");
        }
        app.task.list.tasks[0].description =
            "append a marker comment to each target and keep the module documented".into();
        let text = rendered(&app, 80);
        assert!(
            text.contains("…"),
            "a cut description does not say so:\n{text}"
        );
        assert!(text.contains("implementer"), "{text}");
        assert!(rendered(&app, 140).contains("Created"));
        assert!(!rendered(&app, 80).contains("Created"));
    }

    /// A description led by an emoji drawn two cells wide (`⚠️`, an emoji
    /// with its presentation selector) is cut inside its column, so the `…`
    /// that says it was cut is drawn, just before the kind.
    #[test]
    fn a_cut_description_with_an_emoji_still_ends_in_an_ellipsis() {
        let mut app = App::new_disconnected();
        app.task.list.tasks = vec![TaskSummary {
            id: TaskId::new().to_string(),
            description: "⚠\u{fe0f} append a marker comment to each target and keep it documented"
                .into(),
            kind: "implementer".into(),
            state: "Running".into(),
            ..Default::default()
        }];
        let text = rendered(&app, 80);
        let row = text
            .lines()
            .find(|line| line.contains("append"))
            .unwrap_or_else(|| panic!("no task row:\n{text}"));
        let description = &row[..row.find("implementer").expect("the kind is drawn")];
        assert!(
            description.trim_end().ends_with('…'),
            "a cut description does not say so:\n{text}"
        );
    }

    /// F26: a task and its retry, made within a minute, share the leading
    /// digits of their UUIDv7 ids; the list tells them apart.
    #[test]
    fn tasks_made_together_have_distinct_short_ids() {
        let mut app = App::new_disconnected();
        app.task.list.tasks = vec![
            TaskSummary {
                id: "task-01a23026-00ea-7dd3-941c-bb5eadb6b942".into(),
                description: "add rem".into(),
                state: "Failed".into(),
                ..Default::default()
            },
            TaskSummary {
                id: "task-01a23026-b6e2-7722-9ac0-dab93cd2abc9".into(),
                description: "add rem".into(),
                state: "Merged".into(),
                ..Default::default()
            },
        ];
        let text = rendered(&app, 140);
        assert!(text.contains("…adb6b942"), "{text}");
        assert!(text.contains("…3cd2abc9"), "{text}");
        assert!(
            !text.contains("01a23026"),
            "the time prefix is shown:\n{text}"
        );
    }
}
