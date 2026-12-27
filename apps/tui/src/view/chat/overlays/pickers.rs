//! The model, agent, and theme pickers and the login pane.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use crate::model::chat::ChatModel;
use crate::theme::*;

use super::centered_window_start;

/// The `/models` pane: a filter line, then the matching rows under their
/// headings (the agent, recent, profiles, each provider), the selected
/// row's levels beside it with the chosen one reversed, scrolled to keep the
/// selection in view (I-082 S8).
pub(super) fn render_model_picker(
    f: &mut Frame,
    picker: &crate::model::chat::ModelPicker,
    current: &crate::model::chat::ModelChoice,
    area: Rect,
) {
    use crate::model::chat::ModelRowKind;

    let accent = Style::default().fg(theme().accent);
    let muted = Style::default().fg(theme().muted);
    let text = Style::default().fg(theme().text);
    let current_kind = match (&current.model_id, &current.profile) {
        (Some(id), _) => ModelRowKind::Model(id.clone()),
        (None, Some(name)) => ModelRowKind::Profile(name.clone()),
        (None, None) => ModelRowKind::Agent,
    };

    let mut head = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Model",
            accent.add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("  Filter: ", muted),
            if picker.query.is_empty() {
                Span::styled("type a provider or model name", muted)
            } else {
                Span::styled(format!("{}▏", picker.query), text)
            },
        ]),
        Line::from(""),
    ];

    // Rows with their headings; `selected_line` indexes `body`.
    let visible = picker.visible();
    let mut body: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut group: Option<&str> = None;
    for (index, row) in visible.iter().enumerate() {
        if group != Some(row.group.as_str()) {
            group = Some(row.group.as_str());
            body.push(Line::from(Span::styled(
                format!("  {}", row.group),
                muted.add_modifier(Modifier::BOLD),
            )));
        }
        let selected = index == picker.selection;
        if selected {
            selected_line = body.len();
        }
        let mut spans = vec![
            Span::styled(
                if row.kind == current_kind {
                    "  ■ "
                } else {
                    "    "
                },
                accent.add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                row.label.clone(),
                if selected {
                    accent.add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else {
                    text
                },
            ),
        ];
        if selected && !row.levels.is_empty() {
            spans.push(Span::raw("  "));
            for level in picker.offered() {
                let style = if level == picker.effort {
                    accent.add_modifier(Modifier::REVERSED)
                } else {
                    muted
                };
                let name = level.map_or("default", |level| level.as_str());
                spans.push(Span::styled(format!(" {name} "), style));
            }
        }
        body.push(Line::from(spans));
    }
    if visible.is_empty() {
        body.push(Line::from(Span::styled(
            "    no model matches the filter",
            muted,
        )));
    }

    let mut foot = vec![Line::from("")];
    if picker.loading {
        foot.push(Line::from(Span::styled(
            "  listing your providers' models…",
            muted,
        )));
    }
    for problem in &picker.problems {
        foot.push(Line::from(Span::styled(format!("  ! {problem}"), muted)));
    }
    foot.push(Line::from(Span::styled(
        "  type to filter · ↑/↓ model · ←/→ thinking · Enter apply · Esc cancel",
        muted,
    )));

    // WHY a window: every provider's models can be hundreds of rows; the
    // pane keeps its frame and scrolls the rows around the selection.
    let frame_rows = usize::from(area.height.saturating_sub(4));
    let room = frame_rows.saturating_sub(head.len() + foot.len()).max(1);
    let first = selected_line
        .saturating_sub(room / 2)
        .min(body.len().saturating_sub(room));
    let shown: Vec<Line> = body.into_iter().skip(first).take(room).collect();
    let (head_rows, shown_rows) = (head.len(), shown.len());

    let mut content = Vec::new();
    content.append(&mut head);
    content.extend(shown);
    content.append(&mut foot);

    let max_content_w = content.iter().map(|line| line.width()).max().unwrap_or(40);
    let popup_w = (max_content_w as u16 + 4)
        .max(48)
        .min(area.width.saturating_sub(2));
    let popup_h = (content.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(accent)
        .title(" Model ")
        .title_style(accent.add_modifier(Modifier::BOLD));
    clear(f, popup_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup_area);
    // WHY width 0: lines too wide for the popup are cut here, not wrapped.
    let chosen = selected_line.saturating_sub(first);
    super::fade_picker_rows(f, popup_area, 0, head_rows, shown_rows, chosen);
}

/// The `/login` and `/logout` panes: the providers to pick from, then the
/// chosen provider's fields, a key shown only as `•` (I-082 S8b).
pub(super) fn render_login_pane(f: &mut Frame, pane: &crate::model::chat::LoginPane, area: Rect) {
    use crate::model::chat::{LoginPane, LoginStep};

    let accent = Style::default().fg(theme().accent);
    let muted = Style::default().fg(theme().muted);
    let text = Style::default().fg(theme().text);
    let title = if pane.logout { "Log out" } else { "Log in" };
    // The provider list's first line and length, on the step that has one.
    let mut list = None;
    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("  {title}"),
            accent.add_modifier(Modifier::BOLD),
        )),
    ];
    let hint = match &pane.step {
        LoginStep::Choose => {
            content.push(Line::from(vec![
                Span::styled("  Provider: ", muted),
                if pane.query.is_empty() {
                    Span::styled("type to filter", muted)
                } else {
                    Span::styled(format!("{}▏", pane.query), text)
                },
            ]));
            content.push(Line::from(""));
            let visible = pane.visible();
            list = Some((content.len(), visible.len()));
            for (index, choice) in visible.iter().enumerate() {
                let selected = index == pane.selection;
                let mut spans = vec![
                    Span::raw("    "),
                    Span::styled(
                        LoginPane::label(choice).to_owned(),
                        if selected {
                            accent.add_modifier(Modifier::BOLD | Modifier::REVERSED)
                        } else {
                            text
                        },
                    ),
                ];
                if choice.logged_in && !pane.logout {
                    spans.push(Span::styled("  logged in", muted));
                }
                content.push(Line::from(spans));
            }
            if visible.is_empty() {
                content.push(Line::from(Span::styled("    no provider matches", muted)));
            }
            if pane.logout {
                "  ↑/↓ provider · Enter log out · Esc cancel"
            } else {
                "  type to filter · ↑/↓ provider · Enter choose · Esc cancel"
            }
        }
        LoginStep::Fill {
            choice,
            fields,
            focus,
        } => {
            content.push(Line::from(Span::styled(
                format!("  {}", LoginPane::label(choice)),
                text.add_modifier(Modifier::BOLD),
            )));
            content.push(Line::from(""));
            for (index, field) in fields.iter().enumerate() {
                let shown = if field.secret {
                    "•".repeat(field.value.chars().count())
                } else {
                    field.value.clone()
                };
                let cursor = if index == *focus { "▏" } else { "" };
                content.push(Line::from(vec![
                    Span::styled(format!("  {:<14}", field.label), muted),
                    Span::styled(
                        format!("{shown}{cursor}"),
                        if index == *focus {
                            accent.add_modifier(Modifier::BOLD)
                        } else {
                            text
                        },
                    ),
                ]));
            }
            if pane.checking {
                "  Checking with the server… · Esc cancel"
            } else {
                "  Enter next / log in · Tab field · Esc back"
            }
        }
    };
    content.push(Line::from(""));
    if let Some(error) = &pane.error {
        content.push(Line::from(Span::styled(
            format!("  ! {error}"),
            Style::default().fg(theme().error),
        )));
    }
    if let Some(note) = &pane.note {
        content.push(Line::from(Span::styled(format!("  {note}"), muted)));
    }
    content.push(Line::from(Span::styled(hint, muted)));

    let frame_rows = usize::from(area.height.saturating_sub(2));
    content.truncate(frame_rows.max(1));
    let max_content_w = content.iter().map(|line| line.width()).max().unwrap_or(40);
    let popup_w = (max_content_w as u16 + 4)
        .max(48)
        .min(area.width.saturating_sub(2));
    let popup_h = (content.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(accent)
        .title(format!(" {title} "))
        .title_style(accent.add_modifier(Modifier::BOLD));
    clear(f, popup_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup_area);
    if let Some((head, rows)) = list {
        super::fade_picker_rows(f, popup_area, 0, head, rows, pane.selection);
    }
}

pub(super) fn render_agent_picker(
    f: &mut Frame,
    chat: &mut ChatModel,
    agent_picker_area: &mut Rect,
    area: Rect,
) {
    use crate::model::chat::AgentType;
    use ratatui::widgets::Wrap;

    fn agent_line(agent: &AgentType, selected: bool, is_current: bool) -> Line<'static> {
        let name_style = if selected {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
                .add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
        };
        let desc_style = Style::default().fg(theme().muted);
        let indicator = if is_current {
            Span::styled(
                "■",
                Style::default()
                    .fg(agent.color())
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(" ")
        };
        Line::from(vec![
            indicator,
            Span::raw(" "),
            Span::styled(format!("{:>8}", agent.name()), name_style),
            Span::styled("  ", Style::default()),
            Span::styled(agent.description(), desc_style),
        ])
    }

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Agent",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    let head_rows = content.len();
    for (i, agent) in AgentType::list().iter().enumerate() {
        content.push(agent_line(
            agent,
            i == chat.agent_picker_selection,
            *agent == chat.current_agent,
        ));
    }
    content.push(Line::from(""));
    content.push(Line::from(Span::styled(
        "  ↑/↓ or j/k select · Enter confirm · Esc cancel",
        Style::default().fg(theme().muted),
    )));

    let max_content_w = content.iter().map(|l| l.width()).max().unwrap_or(40);
    let popup_w = (max_content_w as u16 + 4).min(area.width.saturating_sub(2));
    let content_h = content.len() as u16 + 2;
    let popup_h = content_h.min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };
    *agent_picker_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Agent ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
    let rows = AgentType::list().len();
    let chosen = chat.agent_picker_selection;
    super::fade_picker_rows(f, popup_area, max_content_w, head_rows, rows, chosen);
}

pub(super) fn theme_picker_line(
    name: &str,
    colors: Theme,
    selected: bool,
    is_current: bool,
    is_custom: bool,
) -> Line<'static> {
    let display_name = if name.len() > 14 {
        format!("{}…", &name[..13])
    } else {
        name.to_string()
    };
    let name_style = if selected {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
    };
    let indicator = if is_current {
        Span::styled(
            "■",
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::raw(" ")
    };

    Line::from(vec![
        indicator,
        Span::raw(" "),
        Span::styled(format!("{display_name:>14}"), name_style),
        Span::raw("  "),
        Span::styled(
            if is_custom { "custom  " } else { "built-in" },
            Style::default().fg(theme().muted),
        ),
        Span::raw("  "),
        Span::styled("▄▄", Style::default().fg(colors.accent)),
        Span::styled("▄▄", Style::default().fg(colors.success)),
        Span::styled("▄▄", Style::default().fg(colors.warn)),
        Span::styled("▄▄", Style::default().fg(colors.error)),
    ])
}

pub(super) fn render_theme_picker(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let selected = chat
        .theme_picker_selection
        .min(chat.theme_picker_items.len().saturating_sub(1));
    let visible_rows = area.height.saturating_sub(11).max(1) as usize;
    let start = centered_window_start(chat.theme_picker_items.len(), selected, visible_rows);
    let end = (start + visible_rows).min(chat.theme_picker_items.len());
    let active = chat
        .theme_picker_original
        .as_ref()
        .map(|(name, _)| name.clone())
        .unwrap_or_else(active_theme_name);
    let builtins = builtin_theme_names();

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Theme",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    let head_rows = content.len();
    for (index, (name, colors)) in chat.theme_picker_items[start..end].iter().enumerate() {
        content.push(theme_picker_line(
            name,
            *colors,
            start + index == selected,
            name == &active,
            !builtins.contains(&name.as_str()),
        ));
    }
    content.push(Line::from(""));
    content.push(Line::from(vec![
        Span::raw("  ["),
        Span::styled(
            if shell_theme_colors() { "x" } else { " " },
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("] Apply theme colors to shell"),
    ]));
    content.push(Line::from(Span::styled(
        "      Off uses native terminal colors",
        Style::default().fg(theme().muted),
    )));
    content.push(Line::from(Span::styled(
        if chat.theme_picker_items.len() > visible_rows {
            format!(
                "  ↑/↓ j/k · Enter apply · Space toggle · Esc restores theme preview only  {}/{}",
                selected.saturating_add(1),
                chat.theme_picker_items.len()
            )
        } else {
            "  ↑/↓ j/k · Enter apply · Space toggle · Esc restores theme preview only".to_string()
        },
        Style::default().fg(theme().muted),
    )));

    let max_content_width = content.iter().map(Line::width).max().unwrap_or(40);
    let popup_width = (max_content_width as u16 + 4).min(area.width.saturating_sub(2));
    let popup_height = (content.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + area.width.saturating_sub(popup_width) / 2,
        y: area.y + area.height.saturating_sub(popup_height) / 2,
        width: popup_width,
        height: popup_height,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Theme ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
    let chosen = selected - start;
    super::fade_picker_rows(
        f,
        popup_area,
        max_content_width,
        head_rows,
        end - start,
        chosen,
    );
}
