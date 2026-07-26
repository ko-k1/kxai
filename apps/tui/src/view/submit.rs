use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::App;
use crate::model::FocusField;
use crate::theme::*;

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Length(3),
        ])
        .margin(2)
        .split(area);

    let desc_focus = app.task.submit.focus_field == FocusField::Description;
    let desc_border = if desc_focus {
        theme().accent
    } else {
        theme().border
    };
    let desc_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(desc_border))
        .title(" Description ")
        .title_style(Style::default().fg(if desc_focus {
            theme().accent
        } else {
            theme().muted
        }));
    let desc_text = if app.task.submit.description.is_empty() && !desc_focus {
        Span::styled(
            "Describe what you want to accomplish...",
            Style::default().fg(theme().muted),
        )
    } else {
        Span::raw(&app.task.submit.description)
    };
    f.render_widget(
        Paragraph::new(Text::from(Line::from(desc_text))).block(desc_block),
        chunks[0],
    );

    let targets_focus = app.task.submit.focus_field == FocusField::Targets;
    let targets_border = if targets_focus {
        theme().accent
    } else {
        theme().border
    };
    let targets_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(targets_border))
        .title(" Targets (one per line) ")
        .title_style(Style::default().fg(if targets_focus {
            theme().accent
        } else {
            theme().muted
        }));
    let targets_text = if app.task.submit.targets.is_empty() && !targets_focus {
        Span::styled(
            "file1.rs\nfile2.rs\n...",
            Style::default().fg(theme().muted),
        )
    } else {
        Span::raw(&app.task.submit.targets)
    };
    f.render_widget(
        Paragraph::new(Text::from(Line::from(targets_text))).block(targets_block),
        chunks[1],
    );

    let actions = Line::from(vec![
        Span::styled(
            "  [Enter] Submit  ",
            Style::default().fg(if !app.task.submit.description.is_empty() {
                theme().success
            } else {
                theme().muted
            }),
        ),
        Span::styled("[Esc] Cancel", Style::default().fg(theme().error)),
    ]);
    let actions_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().border))
        .title(" Actions ")
        .title_style(Style::default().fg(theme().muted));
    f.render_widget(
        Paragraph::new(actions).block(actions_block).centered(),
        chunks[2],
    );
}
