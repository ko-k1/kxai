use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{ChatPaneRenderState, SessionCatalogView, SessionListItem, short_session_id};
use crate::model::chat::{ChatModel, SLASH_COMMANDS, displayed_slash_commands};
use crate::theme::*;

use super::shimmer::thinking_wave_spans;
use super::wrap_line_raw;
use crate::markdown::{ellipsize, pad_to_width, str_display_width};

/// Columns of padding before the composer's text.
const COMPOSER_TEXT_INDENT: u16 = 2;
const SLASH_COMMAND_VISIBLE_ROWS: usize = 11;
/// The widest the slash list's command column grows.
const SLASH_LABEL_COLUMN: usize = 16;
const MENTION_VISIBLE_ROWS: usize = 11;
const HISTORY_SEARCH_VISIBLE_ROWS: usize = 8;

fn styled_input_line(chat: &ChatModel) -> Line<'static> {
    let mut spans = Vec::new();
    let mut cursor = 0;
    for mention in chat.completed_mentions() {
        if mention.range.start < cursor
            || mention.range.end > chat.input.len()
            || !chat.input.is_char_boundary(mention.range.start)
            || !chat.input.is_char_boundary(mention.range.end)
        {
            continue;
        }
        if cursor < mention.range.start {
            spans.push(Span::raw(
                chat.input[cursor..mention.range.start].to_string(),
            ));
        }
        spans.push(Span::styled(
            chat.input[mention.range.clone()].to_string(),
            Style::default()
                .fg(theme().link)
                .add_modifier(Modifier::UNDERLINED),
        ));
        cursor = mention.range.end;
    }
    if cursor < chat.input.len() {
        spans.push(Span::raw(chat.input[cursor..].to_string()));
    }
    Line::from(spans)
}

fn chat_input_lines(
    chat: &ChatModel,
    thinking_wave_phase: f64,
    width: usize,
) -> Vec<Line<'static>> {
    // While the user answers an interactive `bash` prompt, the composer shows
    // the ephemeral input buffer instead of the chat draft.
    if chat.interactive_call_id.is_some() {
        let display = if chat.interactive_masked {
            "•".repeat(chat.interactive_buffer.chars().count())
        } else {
            chat.interactive_buffer.clone()
        };
        let line = if display.is_empty() {
            Line::from("")
        } else {
            Line::from(Span::raw(display))
        };
        return wrap_line_raw(&line, width);
    }
    if !chat.agent_busy {
        if chat.input.is_empty() {
            return vec![Line::from("")];
        }
        return wrap_line_raw(&styled_input_line(chat), width);
    }
    let spinner = chat
        .thinking_anim
        .as_ref()
        .map(|animation| animation.current())
        .unwrap_or("⠸⠉");
    let spinner_len = spinner.chars().count();
    if chat.input.is_empty() {
        // WHY: a turn held by the user's approval is not thinking (I-082
        // F15).
        let status = if chat.pending_confirmation.is_some() {
            "Waiting for your answer".to_owned()
        } else {
            chat.retry_status_text()
                .unwrap_or_else(|| "Thinking…".into())
        };
        let run_len = spinner_len + 1 + status.chars().count();
        let mut spans = thinking_wave_spans(spinner, thinking_wave_phase, 0, run_len);
        spans.push(Span::raw(" "));
        spans.extend(thinking_wave_spans(
            &status,
            thinking_wave_phase,
            spinner_len + 1,
            run_len,
        ));
        return wrap_line_raw(&Line::from(spans), width);
    }
    let mut spans = thinking_wave_spans(spinner, thinking_wave_phase, 0, spinner_len);
    spans.push(Span::raw(" "));
    spans.extend(styled_input_line(chat).spans);
    wrap_line_raw(&Line::from(spans), width)
}

fn visual_position(lines: &[Line<'_>], mut offset: usize) -> (usize, usize) {
    for (line_index, line) in lines.iter().enumerate() {
        let line_chars = line
            .spans
            .iter()
            .map(|span| span.content.chars().count())
            .sum::<usize>();
        if offset < line_chars {
            let prefix = line
                .spans
                .iter()
                .flat_map(|span| span.content.chars())
                .take(offset)
                .collect::<String>();
            return (line_index, Line::from(prefix).width());
        }
        offset = offset.saturating_sub(line_chars);
    }
    (
        lines.len().saturating_sub(1),
        lines.last().map(Line::width).unwrap_or(0),
    )
}

fn mention_anchor(chat: &ChatModel, thinking_wave_phase: f64, input_area: Rect) -> (u16, u16) {
    let input_lines = chat_input_lines(
        chat,
        thinking_wave_phase,
        input_area.width.saturating_sub(2).max(1) as usize,
    );
    let spinner_chars = usize::from(chat.agent_busy)
        * (chat
            .thinking_anim
            .as_ref()
            .map(|animation| animation.current().chars().count())
            .unwrap_or(0)
            + 1);
    let trigger = chat.mention_trigger.unwrap_or(chat.cursor);
    let visible_trigger = spinner_chars
        + chat.input[..trigger]
            .chars()
            .filter(|character| *character != '\n')
            .count();
    let (line, column) = visual_position(&input_lines, visible_trigger);
    (
        (input_area.x + COMPOSER_TEXT_INDENT + column as u16)
            .min(input_area.x + input_area.width.saturating_sub(1)),
        (input_area.y + 1 + line as u16).min(input_area.y + input_area.height.saturating_sub(2)),
    )
}

pub(super) fn render_chat_overlays(
    f: &mut Frame,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    sessions: &SessionCatalogView,
    area: Rect,
) {
    if chat.show_help {
        render_help_overlay(f, chat, &mut pane_render.help_area, area);
    }

    if chat.show_about {
        render_about_overlay(f, area);
    }

    if chat.show_agent_picker {
        render_agent_picker(f, chat, &mut pane_render.agent_picker_area, area);
    }

    if let Some(picker) = &chat.model_picker {
        render_model_picker(f, picker, &chat.model_choice, area);
    }

    if let Some(pane) = &chat.login_pane {
        render_login_pane(f, pane, area);
    }

    if chat.show_theme_picker {
        render_theme_picker(f, chat, area);
    }

    if chat.show_session_picker {
        render_session_picker(
            f,
            chat,
            &mut pane_render.session_picker_area,
            sessions,
            area,
        );
    }
}

pub(super) fn should_show_slash_pane(chat: &ChatModel) -> bool {
    !chat.mention_picker_active()
        && should_show_slash_pane_for_state(&chat.input, chat.pending_confirmation.is_some())
}

pub(super) fn should_show_mention_pane(chat: &ChatModel) -> bool {
    chat.pending_confirmation.is_none() && chat.mention_picker_active()
}

fn should_show_slash_pane_for_state(input: &str, pending_confirmation: bool) -> bool {
    !pending_confirmation && input.starts_with('/')
}

/// One row of the help pane before it is laid out to a width.
enum HelpRow {
    Blank,
    Header(&'static str),
    Key(&'static str, &'static str),
}

fn help_rows() -> Vec<HelpRow> {
    use HelpRow::{Blank, Header, Key};
    let mut rows = vec![
        Blank,
        Header(" Keyboard Shortcuts"),
        Key("F1", "Toggle this help"),
        Key("Esc", "Close help"),
        Key("↑ / ↓  PgUp / PgDn", "Scroll this help while it is open"),
        Key("Enter", "Send message or command"),
        Key("Shift+Enter", "New line"),
        Key("Tab", "Rotate agent (slash: complete command)"),
        Key("↑ / ↓", "Navigate history / command list"),
        Key("PgUp / PgDn", "Scroll chat"),
        Key("Ctrl+F", "Find in the transcript"),
        Key("Ctrl+O", "Transcript mode (keyboard)"),
        Blank,
        Header(" Composer"),
        Key("Ctrl+A / Ctrl+E", "Line start / end (also Home / End)"),
        Key("Alt+B / Alt+F", "Word back / forward (also Ctrl+← / →)"),
        Key("Ctrl+U", "Delete to line start (the whole line at its end)"),
        Key("Alt+⌫ / Alt+D", "Delete word back / forward"),
        Key("Ctrl+D / Delete", "Delete the character under the cursor"),
        Key(
            "Ctrl+Y / Ctrl+T",
            "Paste the last deletion / swap characters",
        ),
        Key(
            "Ctrl+R",
            "Search sent messages (again or ↑: older, ↓: newer)",
        ),
        Key("Ctrl+N / Ctrl+P", "Next / previous in the command list"),
        Blank,
        Header(" Transcript Mode"),
        Key("j / k", "Move the cursor row"),
        Key("g / G", "Top / bottom"),
        Key("Ctrl+D / U", "Half a page down / up"),
        Key("v / y", "Select rows / copy"),
        Key("/  n / N", "Find, next / previous match"),
        Key("Esc", "Clear selection, then close"),
        Blank,
        Header(" Terminal Pane"),
        Key("!", "Open and focus the terminal from empty input"),
        Key("Ctrl+X", "Hide the terminal (the shell keeps running)"),
        Key("Ctrl+J / Ctrl+K", "Focus the terminal / back to chat"),
        Key("Alt+Shift+↑ / ↓", "Grow / shrink the terminal"),
        Key("Drag a separator", "Resize the terminal or sidebar"),
        Blank,
        Header(" Sidebar"),
        Key("Ctrl+B", "Show / hide the sidebar"),
        Key("Ctrl+L / Ctrl+H", "Focus the sidebar / back to chat"),
        Key("Tab  1 / 2", "Next tab / Files / Changes"),
        Key("Enter", "Open a folder or diff; mention a file"),
        Key("r  Esc", "Reload / back to chat"),
        Key("Alt+Shift+← / →", "Widen / narrow the sidebar"),
        Blank,
        Header(" Slash Commands"),
    ];
    rows.extend(
        SLASH_COMMANDS
            .iter()
            .map(|command| Key(command.name, command.description)),
    );
    rows
}

/// Split `text` into lines of at most `width` columns at spaces; a word
/// longer than `width` gets a line of its own.
fn wrap_help_text(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let needed = if line.is_empty() {
            word.width()
        } else {
            line.width() + 1 + word.width()
        };
        if needed > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

/// The help laid out to `width` columns: the key column is as wide as the
/// longest key, and a description that does not fit wraps under itself.
fn help_lines(width: usize) -> Vec<Line<'static>> {
    use unicode_width::UnicodeWidthStr;
    const INDENT: usize = 2;
    const GAP: usize = 2;
    let rows = help_rows();
    let key_width = rows
        .iter()
        .filter_map(|row| match row {
            HelpRow::Key(key, _) => Some(key.width()),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    // WHY a floor: on a very narrow pane the description keeps some room,
    // and the key, not the text, is what wraps out of its column.
    let description_width = width.saturating_sub(INDENT + key_width + GAP).max(12);
    let hanging = " ".repeat(INDENT + key_width + GAP);
    let mut lines = Vec::new();
    for row in rows {
        match row {
            HelpRow::Blank => lines.push(Line::from("")),
            HelpRow::Header(text) => lines.push(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD),
            ))),
            HelpRow::Key(key, description) => {
                let pad = " ".repeat(key_width - key.width() + GAP);
                for (index, part) in wrap_help_text(description, description_width)
                    .into_iter()
                    .enumerate()
                {
                    let lead = if index == 0 {
                        Span::styled(
                            format!("{}{key}{pad}", " ".repeat(INDENT)),
                            Style::default().fg(theme().accent),
                        )
                    } else {
                        Span::raw(hanging.clone())
                    };
                    lines.push(Line::from(vec![
                        lead,
                        Span::styled(part, Style::default().fg(theme().text)),
                    ]));
                }
            }
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " ↑ / ↓ to scroll · click anywhere or press esc to close",
        Style::default().fg(theme().muted),
    )));
    lines
}

/// The help pane: most of the area, scrolled by `chat.help_scroll`, which
/// is clamped here to the last screenful.
fn render_help_overlay(f: &mut Frame, chat: &mut ChatModel, help_area: &mut Rect, area: Rect) {
    let width = area.width.saturating_sub(4).min(96);
    let height = area.height.saturating_sub(2);
    let popup_area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    *help_area = popup_area;

    let inner_width = width.saturating_sub(2) as usize;
    let inner_height = height.saturating_sub(2) as usize;
    let content = help_lines(inner_width);
    let last = content.len().saturating_sub(inner_height);
    chat.help_scroll = chat.help_scroll.min(last);
    let more = if chat.help_scroll < last {
        format!(" ↓ {} more ", last - chat.help_scroll)
    } else {
        String::new()
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Help ")
        .title_bottom(Line::from(more).right_aligned())
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .scroll((chat.help_scroll as u16, 0)),
        popup_area,
    );
}

const REPOSITORY_URL: &str = "https://github.com/ko-k1/kxai";
/// The workspace license; this crate's manifest does not inherit it.
const LICENSE: &str = "MIT";

/// The About pane: what Koteli is, which build is running, and where to get
/// help, centred in the pane.
fn render_about_overlay(f: &mut Frame, area: Rect) {
    fn row(label: &str, value: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {label:<10}"), Style::default().fg(theme().muted)),
            Span::styled(value.to_string(), Style::default().fg(theme().text)),
        ])
    }

    let content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Koteli",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "  AI orchestration runtime",
            Style::default().fg(theme().muted_light),
        )),
        Line::from(""),
        row("Version", env!("CARGO_PKG_VERSION")),
        row("License", LICENSE),
        Line::from(""),
        Line::from(Span::styled(
            "  Support",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        row("Source", REPOSITORY_URL),
        row("Issues", &format!("{REPOSITORY_URL}/issues")),
        row("Help", "Press F1 for shortcuts"),
        Line::from(""),
        Line::from(Span::styled(
            "  Click anywhere or press esc to close",
            Style::default().fg(theme().muted),
        )),
    ];

    let width = 60.min(area.width);
    let height = (content.len() as u16 + 2).min(area.height);
    let popup_area = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" About ")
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
}

/// The `/models` pane: a filter line, then the matching rows under their
/// headings (the agent, recent, profiles, each provider), the selected
/// row's levels beside it with the chosen one reversed, scrolled to keep the
/// selection in view (I-082 S8).
fn render_model_picker(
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
                spans.push(Span::styled(format!(" {level} "), style));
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
}

/// The `/login` and `/logout` panes: the providers to pick from, then the
/// chosen provider's fields, a key shown only as `•` (I-082 S8b).
fn render_login_pane(f: &mut Frame, pane: &crate::model::chat::LoginPane, area: Rect) {
    use crate::model::chat::{LoginPane, LoginStep};

    let accent = Style::default().fg(theme().accent);
    let muted = Style::default().fg(theme().muted);
    let text = Style::default().fg(theme().text);
    let title = if pane.logout { "Log out" } else { "Log in" };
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
            "  Enter next / log in · Tab field · Esc back"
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
}

fn render_agent_picker(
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
}

fn theme_picker_line(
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

fn render_theme_picker(f: &mut Frame, chat: &ChatModel, area: Rect) {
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
}

fn render_session_picker(
    f: &mut Frame,
    chat: &mut ChatModel,
    session_picker_area: &mut Rect,
    catalog: &SessionCatalogView,
    area: Rect,
) {
    use ratatui::widgets::Wrap;

    let popup_area = super::super::centered_rect(area, 70, 62);
    *session_picker_area = popup_area;
    let sessions = catalog.filtered(&chat.session_search);
    chat.clamp_session_picker_selection(sessions.len());

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().accent))
        .title(" Sessions ")
        .title_style(
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        );

    let (field_line, hint) = if let Some(rename) = chat.session_rename.as_ref() {
        (
            session_rename_line(&rename.input, popup_area.width.saturating_sub(4) as usize),
            "  Enter save · Esc cancel · ←/→ move · Home/End",
        )
    } else {
        (
            session_search_line(
                &chat.session_search,
                popup_area.width.saturating_sub(4) as usize,
            ),
            "  ↑/↓ move · Enter open · F2 rename · Ctrl+D delete · Esc close",
        )
    };
    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Session",
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        field_line,
        Line::from(Span::styled(hint, Style::default().fg(theme().muted))),
        Line::from(""),
    ];

    if catalog.sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No saved sessions",
            Style::default().fg(theme().muted),
        )));
    } else if sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No matching sessions",
            Style::default().fg(theme().muted),
        )));
    } else {
        let selected = chat.session_picker_selection;

        let list_height = popup_area.height.saturating_sub(12).max(1) as usize;
        let start = centered_window_start(sessions.len(), selected, list_height);
        let end = (start + list_height).min(sessions.len());

        for (idx, info) in sessions[start..end].iter().enumerate() {
            let actual_idx = start + idx;
            content.push(session_line(
                info,
                actual_idx == selected,
                Some(info.id) == catalog.current_id,
                popup_area.width.saturating_sub(6) as usize,
            ));
        }

        if sessions.len() > list_height {
            content.push(Line::from(Span::styled(
                format!("  {} of {}", selected + 1, sessions.len()),
                Style::default().fg(theme().muted),
            )));
        }

        let selected_info = sessions[selected];
        content.push(Line::from(""));
        content.push(Line::from(vec![
            Span::styled("  ID: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.id.to_string(),
                Style::default().fg(theme().text),
            ),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Model: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.model.clone(),
                Style::default().fg(theme().text),
            ),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Tokens: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.token_usage.to_string(),
                Style::default().fg(theme().text),
            ),
            Span::styled("  Updated: ", Style::default().fg(theme().muted)),
            Span::styled(
                selected_info.updated_label(),
                Style::default().fg(theme().text),
            ),
        ]));
    }

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );

    if let Some(session_id) = chat.pending_session_delete {
        render_session_delete_confirmation(f, session_id, catalog, area);
        return;
    }

    // The cells the text before each cursor fills: the rename cursor counts
    // `char`s, and a wide character fills two cells.
    let (prefix, cursor) = chat.session_rename.as_ref().map_or_else(
        || ("  Search: ", str_display_width(&chat.session_search)),
        |rename| {
            let end = rename
                .input
                .char_indices()
                .nth(rename.cursor)
                .map_or(rename.input.len(), |(at, _)| at);
            ("  Rename: ", str_display_width(&rename.input[..end]))
        },
    );
    let prefix_width = prefix.chars().count() as u16;
    let field_width = popup_area.width.saturating_sub(4 + prefix_width);
    let field_cursor = cursor.min(field_width as usize) as u16;
    let cursor_col = (popup_area.x + 1 + prefix_width + field_cursor)
        .min(popup_area.x + popup_area.width.saturating_sub(2));
    let cursor_row = (popup_area.y + 3).min(popup_area.y + popup_area.height.saturating_sub(2));
    f.set_cursor_position((cursor_col, cursor_row));
}

fn render_session_delete_confirmation(
    f: &mut Frame,
    session_id: uuid::Uuid,
    catalog: &SessionCatalogView,
    area: Rect,
) {
    let title = catalog
        .find(session_id)
        .map(SessionListItem::picker_title)
        .unwrap_or_else(|| session_id.to_string());
    let short_id = short_session_id(session_id);

    let popup_area = super::super::centered_rect(area, 56, 24);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(theme().warn))
        .title(" Delete session ")
        .title_style(
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        );

    let max_title_width = popup_area.width.saturating_sub(8) as usize;
    let content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Delete this session?",
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("  ", Style::default()),
            Span::styled(short_id, Style::default().fg(theme().muted)),
            Span::raw("  "),
            Span::styled(
                ellipsize(&title, max_title_width.max(12)),
                Style::default().fg(theme().text),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  y confirm · n/Esc cancel",
            Style::default().fg(theme().muted),
        )),
    ];

    clear(f, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn session_search_line(query: &str, max_width: usize) -> Line<'static> {
    let prefix = "  Search: ";
    let value_width = max_width.saturating_sub(prefix.chars().count());
    let value = ellipsize(query, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(theme().muted)),
        Span::styled(value, Style::default().fg(theme().text)),
    ])
}

fn session_rename_line(title: &str, max_width: usize) -> Line<'static> {
    let prefix = "  Rename: ";
    let value_width = max_width.saturating_sub(prefix.chars().count());
    let value = ellipsize(title, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(theme().muted)),
        Span::styled(value, Style::default().fg(theme().text)),
    ])
}

fn session_line(
    info: &SessionListItem,
    selected: bool,
    is_current: bool,
    max_width: usize,
) -> Line<'static> {
    let marker = if is_current { "*" } else { " " };
    let title = ellipsize(&info.picker_title(), max_width.saturating_sub(36).max(12));
    let updated = info.updated_label();
    let style = if selected {
        Style::default().bg(theme().selected)
    } else {
        Style::default()
    };
    let title_style = if selected {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD)
    };

    Line::from(vec![
        Span::styled(format!("  {marker} "), Style::default().fg(theme().muted)),
        Span::styled(
            format!("{:<8}", short_session_id(info.id)),
            Style::default().fg(theme().muted),
        ),
        Span::raw("  "),
        Span::styled(pad_to_width(title, 24), title_style),
        Span::raw("  "),
        Span::styled(
            format!("{:>3} msg", info.message_count),
            Style::default().fg(theme().text),
        ),
        Span::raw("  "),
        Span::styled(info.agent.clone(), Style::default().fg(theme().muted)),
        Span::raw("  "),
        Span::styled(updated, Style::default().fg(theme().muted)),
        Span::styled(
            awaiting_label(info.awaiting.as_deref()),
            Style::default()
                .fg(theme().warn)
                .add_modifier(Modifier::BOLD),
        ),
    ])
    .style(style)
}

/// A row's mark while its conversation waits on a prompt (ADR-0015).
fn awaiting_label(awaiting: Option<&str>) -> String {
    match awaiting {
        Some(prompt) => format!("  awaiting you: {prompt}"),
        None => String::new(),
    }
}

pub(super) fn render_slash_pane(
    f: &mut Frame,
    chat: &ChatModel,
    _thinking_wave_phase: f64,
    input_area: Rect,
) {
    let (display, no_match) = displayed_slash_commands(&chat.input);
    let room = (input_area.y as usize).saturating_sub(usize::from(no_match));
    let visible = SLASH_COMMAND_VISIBLE_ROWS.min(room);
    let sel = chat.slash_selection.min(display.len().saturating_sub(1));
    let start = centered_window_start(display.len(), sel, visible);
    let label = |name: &str, args: &str| match args.is_empty() {
        true => name.to_string(),
        false => format!("{name} {args}"),
    };
    // WHY over every command, not the shown ones: the description column
    // stays put while the list scrolls. WHY capped: one long label would
    // push every description toward the edge; a longer one runs past it.
    let label_width = display
        .iter()
        .map(|cmd| label(cmd.name, cmd.args).width())
        .max()
        .unwrap_or(0)
        .min(SLASH_LABEL_COLUMN);
    let thumb = (display.len() > visible).then(|| scroll_thumb(display.len(), start, visible));
    // WHY: a description stops one cell short of the edge, or of the
    // scroll bar's column and the gap before it.
    let text_room = (input_area.width as usize).saturating_sub(if thumb.is_some() { 3 } else { 1 });
    let mut rows: Vec<Line<'static>> = display
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(i, cmd)| {
            let chosen = i == sel;
            let name_style = suggestion_name_style(chosen);
            let rest_style = match chosen {
                true => chosen_row_style(),
                false => Style::default().fg(theme().muted),
            };
            let args = match cmd.args.is_empty() {
                true => String::new(),
                false => format!(" {}", cmd.args),
            };
            let pad = label_width.saturating_sub(label(cmd.name, cmd.args).width());
            let rest = format!("{args}{}  {}", " ".repeat(pad), cmd.description);
            let rest_room = text_room.saturating_sub(2 + cmd.name.width());
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled(cmd.name, name_style),
                Span::styled(ellipsize(&rest, rest_room), rest_style),
            ]);
            match chosen {
                true => line.style(chosen_row_style()),
                false => line,
            }
        })
        .collect();
    if no_match {
        rows.push(Line::from(Span::styled(
            "  Command not found",
            Style::default().fg(theme().error),
        )));
    }
    let Some(area) = render_suggestion_list(f, rows, input_area.x, input_area.width, input_area)
    else {
        return;
    };
    if let Some(thumb) = thumb {
        paint_scroll_thumb(f, area, thumb, visible);
    }
}

/// The rows a list scrolled to `start` of `total` marks as its thumb.
fn scroll_thumb(total: usize, start: usize, visible: usize) -> std::ops::Range<usize> {
    let height = (visible * visible / total.max(1)).clamp(1, visible.max(1));
    let position = start * (visible - height) / (total - visible).max(1);
    position..position + height
}

/// A thin, muted scroll thumb in the last column of a suggestion list's
/// first `visible` rows. WHY no track: a column of solid blocks down the
/// edge drew the eye more than the list did.
fn paint_scroll_thumb(f: &mut Frame, area: Rect, thumb: std::ops::Range<usize>, visible: usize) {
    let Some(x) = area.right().checked_sub(1) else {
        return;
    };
    let buffer = f.buffer_mut();
    for row in thumb.filter(|row| *row < visible.min(area.height as usize)) {
        buffer[(x, area.y + row as u16)]
            .set_symbol("▐")
            .set_fg(theme().muted);
    }
}

/// The surface of the composer and its suggestion lists: the colour of a
/// sent prompt, so a draft looks the same before and after it is sent.
fn panel_style() -> Style {
    Style::default().fg(theme().text).bg(theme().user_bg)
}

/// How far a chosen suggestion's background leans from the panel toward the
/// accent. WHY so little: a solid accent fill glared; this is enough to find
/// the row, and text stays readable on it in every built-in theme.
const CHOSEN_TINT_PERCENT: u32 = 15;

/// A chosen suggestion: the panel tinted toward the accent, its text in the
/// text colour.
fn chosen_row_style() -> Style {
    let tint = match (theme().user_bg, theme().accent) {
        (panel @ Color::Rgb(..), accent @ Color::Rgb(..)) => {
            mix_colors(panel, accent, CHOSEN_TINT_PERCENT)
        }
        // WHY: a palette theme cannot mix; its selection colour is the
        // softest fill it has.
        _ => theme().selected,
    };
    Style::default().fg(theme().text).bg(tint)
}

/// A suggestion's name: bold accent on the chosen row's tint, else plain
/// text. WHY the accent: the user wants the chosen name in the theme's
/// accent in every list. Bold keeps it legible where the accent sits dim on
/// the tint (solarized-dark: 2.8:1).
fn suggestion_name_style(chosen: bool) -> Style {
    match chosen {
        true => chosen_row_style()
            .fg(theme().accent)
            .add_modifier(Modifier::BOLD),
        false => Style::default().fg(theme().text),
    }
}

/// Paint `rows` as a borderless list on the panel colour, ending on the row
/// right above `input_area`, at `x` and `width` wide. WHY no frame: the
/// panel colour sets the list apart without costing two rows and columns.
/// Returns where it drew; `None` with no room above the composer.
fn render_suggestion_list(
    f: &mut Frame,
    mut rows: Vec<Line<'static>>,
    x: u16,
    width: u16,
    input_area: Rect,
) -> Option<Rect> {
    // INVARIANT: callers window their rows to the room; this only guards.
    rows.truncate(input_area.y as usize);
    let height = rows.len() as u16;
    if height == 0 || width == 0 {
        return None;
    }
    let area = Rect {
        x,
        y: input_area.y - height,
        width,
        height,
    };
    // WHY: `Paragraph` patches a line's style only over its text, so a
    // chosen row's fill would stop where its words do.
    let fills: Vec<Option<Color>> = rows.iter().map(|row| row.style.bg).collect();
    clear(f, area);
    f.render_widget(Paragraph::new(Text::from(rows)).style(panel_style()), area);
    for (row, fill) in fills.into_iter().enumerate() {
        if let Some(fill) = fill {
            let row = Rect::new(area.x, area.y + row as u16, area.width, 1);
            f.buffer_mut().set_style(row, Style::default().bg(fill));
        }
    }
    Some(area)
}

/// The `Ctrl+R` search's matches, in a list just above the composer: the
/// newest nearest it, the chosen one highlighted, the query marked in each.
/// WHY above, not over, the composer: the composer shows the chosen match
/// itself, with its cursor, as readline's reverse search does.
pub(super) fn render_history_search_pane(f: &mut Frame, chat: &ChatModel, input_area: Rect) {
    let Some(search) = chat.history_search.as_ref() else {
        return;
    };
    let matches = chat.history_matches();
    let visible = HISTORY_SEARCH_VISIBLE_ROWS.min(input_area.y as usize);
    let inner_w = input_area.width.saturating_sub(1) as usize;
    if visible == 0 || inner_w == 0 {
        return;
    }
    let chosen = search
        .matched
        .and_then(|matched| matches.iter().position(|index| *index == matched));
    // WHY a window over the newest-first list: older matches scroll in from
    // above as the choice moves past the top row.
    let start = chosen.map_or(0, |chosen| (chosen + 1).saturating_sub(visible));
    let mut lines: Vec<Line<'static>> = matches
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(position, index)| {
            let entry = &chat.input_history[chat.input_history.len() - 1 - index];
            history_search_line(entry, &search.query, inner_w, chosen == Some(position))
        })
        .collect();
    lines.reverse();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            " no match",
            Style::default().fg(theme().error),
        )));
    }
    render_suggestion_list(f, lines, input_area.x, input_area.width, input_area);
}

/// One sent message as a search row: on one line (`⏎` for each line
/// break), cut to `width` with `…`, every occurrence of `query` marked.
fn history_search_line(entry: &str, query: &str, width: usize, chosen: bool) -> Line<'static> {
    let flat = entry.trim_end().replace('\n', " ⏎ ");
    let shown = ellipsize(&format!(" {flat}"), width);
    let (base, marked) = match chosen {
        // WHY the accent: the chosen entry reads as a chosen name does in
        // the other lists, and the bold match still marks the query.
        true => (
            chosen_row_style().fg(theme().accent),
            suggestion_name_style(true),
        ),
        false => (
            Style::default().fg(theme().muted_light),
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        ),
    };
    let chars: Vec<char> = shown.chars().collect();
    let lower: Vec<char> = chars.iter().map(|ch| fold(*ch)).collect();
    let query: Vec<char> = query.chars().map(fold).collect();
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut at = 0;
    while at < chars.len() {
        if !query.is_empty() && lower[at..].starts_with(&query) {
            if !plain.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut plain), base));
            }
            let found: String = chars[at..at + query.len()].iter().collect();
            spans.push(Span::styled(found, marked));
            at += query.len();
        } else {
            plain.push(chars[at]);
            at += 1;
        }
    }
    if !plain.is_empty() {
        spans.push(Span::styled(plain, base));
    }
    let line = Line::from(spans);
    match chosen {
        true => line.style(chosen_row_style()),
        false => line,
    }
}

/// `ch` lower-cased one character for one, so positions in the folded
/// text are positions in the shown text.
fn fold(ch: char) -> char {
    let mut lower = ch.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => ch,
    }
}

pub(super) fn render_mention_pane(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    input_area: Rect,
) {
    let total = chat.mention_candidate_count();
    let no_match = total == 0;
    let room = (input_area.y as usize).saturating_sub(usize::from(no_match));
    let visible = MENTION_VISIBLE_ROWS.min(room);
    let selected = chat.mention_selection.min(total.saturating_sub(1));
    let start = centered_window_start(total, selected, visible);
    let thumb = (total > visible).then(|| scroll_thumb(total, start, visible));
    let scroll_column = usize::from(thumb.is_some()) * 2;
    let text_room = (input_area.width as usize).saturating_sub(scroll_column);
    let mut rows = (start..total.min(start + visible))
        .filter_map(|index| {
            let candidate = chat.mention_candidate_at(index)?;
            let chosen = index == selected;
            let name_style = suggestion_name_style(chosen);
            let detail_style = match chosen {
                true => chosen_row_style(),
                false => Style::default().fg(theme().muted),
            };
            let detail = if candidate.description.is_empty() {
                candidate.kind.label()
            } else {
                &candidate.description
            };
            let name = format!("@{}", candidate.target);
            let detail_room = text_room.saturating_sub(1 + name.width());
            let line = Line::from(vec![
                Span::raw(" "),
                Span::styled(name, name_style),
                Span::styled(
                    ellipsize(&format!("  {detail} "), detail_room),
                    detail_style,
                ),
            ]);
            Some(match chosen {
                true => line.style(chosen_row_style()),
                false => line,
            })
        })
        .collect::<Vec<Line<'static>>>();
    if no_match {
        rows.push(Line::from(Span::styled(
            " No mentions found ",
            Style::default().fg(theme().error),
        )));
    }

    // WHY at the `@`: the list reads as completing the word being typed.
    let (anchor_x, _) = mention_anchor(chat, thinking_wave_phase, input_area);
    let width = (rows.iter().map(Line::width).max().unwrap_or(0) + scroll_column)
        .min(input_area.width as usize) as u16;
    let x = anchor_x.saturating_sub(1).max(input_area.x).min(
        input_area
            .x
            .saturating_add(input_area.width)
            .saturating_sub(width),
    );
    let Some(area) = render_suggestion_list(f, rows, x, width, input_area) else {
        return;
    };
    if let Some(thumb) = thumb {
        paint_scroll_thumb(f, area, thumb, visible);
    }
}

fn centered_window_start(total: usize, selected: usize, visible_rows: usize) -> usize {
    selected
        .saturating_sub(visible_rows / 2)
        .min(total.saturating_sub(visible_rows))
}

pub(super) fn render_input_with_focus(
    f: &mut Frame,
    chat: &ChatModel,
    thinking_wave_phase: f64,
    area: Rect,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let agent_color = chat.current_agent.color();
    let panel = panel_style();
    f.render_widget(Block::default().style(panel), area);

    // WHY the old title's place: with no frame, the agent and model move to
    // the panel's last row, under the draft.
    let label_style = Style::default().fg(theme().muted);
    let label = if chat.interactive_call_id.is_some() {
        Line::from(Span::styled("bash input", label_style))
    } else if let Some(search) = &chat.history_search {
        // WHY here: the input shows the match itself, as readline's
        // reverse search does.
        let found = if search.query.is_empty() || search.matched.is_some() {
            ""
        } else {
            " (no match)"
        };
        Line::from(Span::styled(
            format!("history search: {}{found}", search.query),
            label_style,
        ))
    } else {
        // WHY: the name is the composer's only mark of focus.
        let name_color = if !focused || chat.agent_busy {
            theme().muted
        } else {
            agent_color
        };
        let mut spans = vec![Span::styled(
            chat.current_agent.name().to_string(),
            Style::default().fg(name_color).add_modifier(Modifier::BOLD),
        )];
        let model = chat.model_display();
        if !model.is_empty() {
            spans.push(Span::styled(format!(" · {model}"), label_style));
        }
        Line::from(spans)
    };
    let text_x = area
        .x
        .saturating_add(COMPOSER_TEXT_INDENT)
        .min(area.right());
    let text_width = area.right() - text_x;
    if area.height >= 2 {
        f.buffer_mut()
            .set_line(text_x, area.bottom() - 1, &label, text_width);
    }

    let input_inner = (area.width.saturating_sub(COMPOSER_TEXT_INDENT) as usize).max(1);
    let input_lines = chat_input_lines(chat, thinking_wave_phase, input_inner);
    let text_area = Rect {
        x: text_x,
        y: area.y.saturating_add(1).min(area.bottom()),
        width: text_width,
        height: area.height.saturating_sub(2),
    };
    f.render_widget(
        Paragraph::new(Text::from(input_lines.clone())).style(panel),
        text_area,
    );

    let interactive_active = chat.interactive_call_id.is_some();
    if focused && !(chat.agent_busy && chat.input.is_empty() && !interactive_active) {
        let prefix_chars = if chat.agent_busy && !interactive_active {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = if interactive_active {
            chat.interactive_buffer.chars().count()
        } else {
            chat.input[..chat.cursor]
                .chars()
                .filter(|&c| c != '\n')
                .count()
        } + prefix_chars;
        let (cursor_visual_line, cursor_visual_col) = visual_position(&input_lines, visible_cursor);
        let cursor_col = (text_x + cursor_visual_col as u16).min(area.right().saturating_sub(1));
        let cursor_row = area.y + 1 + cursor_visual_line as u16;
        f.set_cursor_position((cursor_col, cursor_row));
    }
}

/// The search bar drawn in place of the composer (ADR-0011 decision 7): the
/// query with its cursor, and `current/total` or `no matches` at the right.
pub(super) fn render_search_bar(
    f: &mut Frame,
    search: &crate::app::TranscriptSearch,
    area: Rect,
    focused: bool,
) {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(if focused {
            theme().accent
        } else {
            theme().border
        }))
        .title(" Find ")
        .title_style(Style::default().fg(if focused {
            theme().accent
        } else {
            theme().muted
        }));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    // While texts are still being built the total can grow: `…` says so.
    let more = if search.complete { "" } else { "…" };
    let (count, count_color) = match (search.query.is_empty(), search.current) {
        (true, _) => (String::new(), theme().muted),
        (false, Some(current)) => (
            format!("{}/{}{more}", current + 1, search.matches.len()),
            theme().muted,
        ),
        (false, None) if !search.complete => ("searching…".to_string(), theme().muted),
        (false, None) => ("no matches".to_string(), theme().warn),
    };
    let count_width = count.width() as u16;
    let query_width = inner.width.saturating_sub(count_width + 1).max(1) as usize;
    // Keep the cursor in view: drop leading graphemes of a long query.
    let mut start = 0;
    while search.query[start..search.cursor].width() >= query_width {
        let Some(first) = search.query[start..search.cursor].graphemes(true).next() else {
            break;
        };
        start += first.len();
    }
    let mut shown = String::new();
    for grapheme in search.query[start..].graphemes(true) {
        if shown.width() + grapheme.width() > query_width {
            break;
        }
        shown.push_str(grapheme);
    }
    let pad = (inner.width as usize).saturating_sub(shown.width() + count_width as usize);
    let line = Line::from(vec![
        Span::styled(shown, Style::default().fg(theme().text)),
        Span::raw(" ".repeat(pad)),
        Span::styled(count, Style::default().fg(count_color)),
    ]);
    f.buffer_mut()
        .set_line(inner.x, inner.y, &line, inner.width);
    if focused {
        let column = search.query[start..search.cursor].width() as u16;
        f.set_cursor_position((inner.x + column.min(inner.width - 1), inner.y));
    }
}

/// The transcript mode bar in the composer's place: its keys, then whether
/// rows are being selected and where a parked search stands.
pub(super) fn render_transcript_mode_bar(
    f: &mut Frame,
    mode: crate::app::TranscriptMode,
    search: Option<&crate::app::TranscriptSearch>,
    area: Rect,
    focused: bool,
) {
    use unicode_width::UnicodeWidthStr;

    let accent = if focused {
        theme().accent
    } else {
        theme().border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(accent))
        .title(" Transcript ")
        .title_style(Style::default().fg(if focused {
            theme().accent
        } else {
            theme().muted
        }));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    let mut state = Vec::new();
    if mode.mark.is_some() {
        state.push("selecting".to_string());
    }
    if let Some(search) = search.filter(|search| !search.query.is_empty()) {
        state.push(match search.current {
            Some(current) => format!("{}/{}", current + 1, search.matches.len()),
            None => "no matches".to_string(),
        });
    }
    let state = state.join(" · ");
    let hints = if mode.mark.is_some() {
        "j/k extend · y copy · esc cancel"
    } else {
        "j/k move · v select · y copy · / find · n/N match · esc close"
    };
    let room = (inner.width as usize).saturating_sub(state.width() + 1);
    let hints = ellipsize(hints, room);
    let pad = (inner.width as usize).saturating_sub(hints.width() + state.width());
    let line = Line::from(vec![
        Span::styled(hints, Style::default().fg(theme().muted)),
        Span::raw(" ".repeat(pad)),
        Span::styled(state, Style::default().fg(theme().text)),
    ]);
    f.buffer_mut()
        .set_line(inner.x, inner.y, &line, inner.width);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F15: while an approval prompt holds the turn the composer says it
    /// waits, not that the agent thinks.
    #[test]
    fn the_composer_waits_while_an_approval_is_open() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        let text = |chat: &ChatModel| {
            chat_input_lines(chat, 0.0, 60)
                .iter()
                .flat_map(|line| line.spans.iter().map(|span| span.content.to_string()))
                .collect::<String>()
        };
        assert!(text(&chat).contains("Thinking…"));

        let (response_tx, _rx) = tokio::sync::oneshot::channel();
        chat.pending_confirmation = Some(crate::model::chat::PendingConfirmation {
            id: "call-1".into(),
            details: String::new(),
            name: "run_coding_task".into(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode: false,
        });

        let waiting = text(&chat);
        assert!(waiting.contains("Waiting for your answer"), "{waiting}");
        assert!(!waiting.contains("Thinking"), "{waiting}");
    }

    fn picker_item(title: &str) -> SessionListItem {
        SessionListItem {
            id: uuid::Uuid::now_v7(),
            title: title.into(),
            updated_at: chrono::Utc::now(),
            token_usage: 0,
            message_count: 3,
            agent: "Ask".into(),
            model: String::new(),
            awaiting: None,
        }
    }

    /// A short title in wide characters is padded by cells like any other,
    /// so its message count lines up with the other rows'.
    #[test]
    fn a_wide_session_title_keeps_the_picker_columns_in_line() {
        let count_column = |title: &str| {
            let line = session_line(&picker_item(title), false, false, 100);
            let before: String = line
                .spans
                .iter()
                .take_while(|span| !span.content.contains("msg"))
                .map(|span| span.content.as_ref())
                .collect();
            crate::markdown::str_display_width(&before)
        };
        assert_eq!(count_column("設定を変更"), count_column("Deploy"));
    }

    /// The search and rename cursors sit just after the text before them,
    /// counted in cells: a wide character moves them two.
    #[test]
    fn the_session_picker_cursor_follows_wide_text() {
        use ratatui::{Terminal, backend::TestBackend};

        let item = picker_item("設定を変更");
        let session_id = item.id;
        let catalog = SessionCatalogView {
            sessions: vec![item],
            current_id: None,
        };
        // The cursor, and the cell just after the first `before` drawn on its
        // row, on a `width` x `height` screen.
        let cursor_and_end = |chat: &mut ChatModel, before: &str, (width, height)| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let buffer = terminal
                .draw(|frame| {
                    render_session_picker(frame, chat, &mut Rect::default(), &catalog, frame.area())
                })
                .unwrap()
                .buffer
                .clone();
            let cursor = terminal.get_cursor_position().unwrap();
            let x = (0..buffer.area.width)
                .find(|&x| buffer[(x, cursor.y)].symbol() == before)
                .unwrap_or_else(|| panic!("{before:?} is not on the cursor's row"));
            (
                cursor.x,
                x + crate::markdown::str_display_width(before) as u16,
            )
        };

        for size in [(80, 24), (140, 40)] {
            let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
            chat.show_session_picker = true;
            chat.session_search = "設定".into();
            let (cursor, end) = cursor_and_end(&mut chat, "定", size);
            assert_eq!(cursor, end, "search at {size:?}");

            chat.session_search.clear();
            chat.session_rename = Some(crate::model::chat::SessionRenameState {
                session_id,
                input: "設定を変更".into(),
                cursor: 2,
            });
            let (cursor, end) = cursor_and_end(&mut chat, "定", size);
            assert_eq!(cursor, end, "rename at {size:?}");
        }
    }

    /// The help pane rendered at `width` x `height`, scrolled to `scroll`,
    /// as rows of text.
    fn rendered_help(width: u16, height: u16, scroll: usize) -> (Vec<String>, usize) {
        use ratatui::{Terminal, backend::TestBackend};
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.show_help = true;
        chat.help_scroll = scroll;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut help_area = Rect::default();
        let frame = terminal
            .draw(|frame| {
                render_help_overlay(frame, &mut chat, &mut help_area, frame.area());
            })
            .unwrap();
        let rows = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        (rows, chat.help_scroll)
    }

    /// F4: every key stands apart from its description at 80 and 140
    /// columns, and scrolling reaches the last slash command.
    #[test]
    fn help_keys_stand_apart_from_their_descriptions_and_scroll_to_the_end() {
        for (width, height) in [(80, 24), (140, 40)] {
            let mut seen = Vec::new();
            let mut scroll = 0;
            loop {
                let (rows, clamped) = rendered_help(width, height, scroll);
                seen.extend(rows);
                if clamped < scroll {
                    break;
                }
                scroll += 1;
                assert!(scroll < 500, "help never reached its end");
            }
            let text = seen.join("\n");
            for row in help_rows() {
                let HelpRow::Key(key, description) = row else {
                    continue;
                };
                let first_word = description.split(' ').next().unwrap();
                assert!(
                    seen.iter().any(|line| line
                        .split_once(&format!(" {key}  "))
                        .is_some_and(|(_, rest)| rest.trim_start().starts_with(first_word))),
                    "at {width} columns `{key}` runs into or loses `{description}`:\n{text}"
                );
            }
            let last = SLASH_COMMANDS.last().unwrap().name;
            assert!(text.contains(last), "scrolling never shows {last}:\n{text}");
            assert!(text.contains("esc to close"), "{text}");
        }
        let (rows, _) = rendered_help(80, 24, 0);
        assert!(
            rows.iter().any(|row| row.contains("more ")),
            "the first screen does not say more follows:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn a_long_help_description_wraps_under_its_own_column() {
        let lines = wrap_help_text("Paste the last deletion / swap characters", 16);
        assert!(
            lines.iter().all(|line| line.chars().count() <= 16),
            "{lines:?}"
        );
        assert_eq!(lines.join(" "), "Paste the last deletion / swap characters");
    }

    /// A row says when its conversation waits on a prompt (ADR-0015).
    #[test]
    fn a_waiting_conversation_says_so_in_the_picker() {
        let mut info = crate::app::SessionListItem {
            id: uuid::Uuid::now_v7(),
            title: "Fix the parser".into(),
            updated_at: chrono::Utc::now(),
            token_usage: 0,
            message_count: 2,
            agent: "daemon".into(),
            model: String::new(),
            awaiting: Some("ask_human".into()),
        };
        let text = |info: &crate::app::SessionListItem| {
            session_line(info, false, false, 120)
                .spans
                .iter()
                .map(|span| span.content.to_string())
                .collect::<String>()
        };

        let waiting = text(&info);
        info.awaiting = None;
        let idle = text(&info);

        assert!(waiting.contains("awaiting you: ask_human"), "{waiting}");
        assert!(
            waiting.contains("daemon"),
            "only the daemon has it: {waiting}"
        );
        assert!(!idle.contains("awaiting"), "{idle}");
    }
    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use koteli_core::tool::{ChatMessage, ToolDef};
    use std::sync::Arc;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    #[test]
    fn slash_popup_is_hidden_while_confirmation_is_pending() {
        assert!(should_show_slash_pane_for_state("/ag", false));
        assert!(!should_show_slash_pane_for_state("/ag", true));
    }

    #[test]
    fn centered_window_clamps_in_both_directions_and_for_short_lists() {
        assert_eq!(
            [0, 5, 6, 10, 14, 15, 20].map(|selected| centered_window_start(21, selected, 11)),
            [0, 0, 1, 5, 9, 10, 10]
        );
        assert_eq!(
            [20, 15, 14, 10, 6, 5, 0].map(|selected| centered_window_start(21, selected, 11)),
            [10, 10, 9, 5, 1, 0, 0]
        );
        assert_eq!(
            [0, 2, 4].map(|selected| centered_window_start(5, selected, 11)),
            [0, 0, 0]
        );
    }

    #[test]
    fn completed_mentions_use_markdown_link_style() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.input = "see @src/lib.rs now".into();
        chat.input_mentions.push(crate::model::chat::InputMention {
            range: 4..15,
            kind: crate::model::chat::MentionKind::File,
            target: "src/lib.rs".into(),
            generated_separator: false,
        });

        let line = styled_input_line(&chat);
        let mention = line
            .spans
            .iter()
            .find(|span| span.content == "@src/lib.rs")
            .unwrap();
        assert_eq!(mention.style.fg, Some(theme().link));
        assert!(mention.style.add_modifier.contains(Modifier::UNDERLINED));
    }

    const BOX_GLYPHS: [&str; 6] = ["─", "│", "┌", "┐", "└", "┘"];

    fn assert_no_box_glyphs(buffer: &ratatui::buffer::Buffer, area: Rect) {
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let symbol = buffer[(x, y)].symbol();
                assert!(!BOX_GLYPHS.contains(&symbol), "{symbol:?} at ({x}, {y})");
            }
        }
    }

    /// The composer at `input_area` of a `width` x 24 screen, with the slash
    /// list over it when the draft asks for one: the frame and the cursor.
    fn draw_composer(
        chat: &ChatModel,
        width: u16,
        input_area: Rect,
        focused: bool,
    ) -> (ratatui::buffer::Buffer, ratatui::layout::Position) {
        use ratatui::{Terminal, backend::TestBackend};
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        let buffer = terminal
            .draw(|frame| {
                render_input_with_focus(frame, chat, 0.0, input_area, focused);
                if should_show_slash_pane(chat) {
                    render_slash_pane(frame, chat, 0.0, input_area);
                }
            })
            .unwrap()
            .buffer
            .clone();
        let cursor = terminal.get_cursor_position().unwrap();
        (buffer, cursor)
    }

    fn row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn the_composer_is_a_filled_panel_with_its_agent_and_model_below() {
        for width in [80, 140] {
            let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
            chat.model_name = "mock-model".into();
            chat.insert_str_at_cursor("hello");
            let area = Rect::new(0, 21, width, 3);
            let (buffer, cursor) = draw_composer(&chat, width, area, true);
            assert_no_box_glyphs(&buffer, area);
            for y in area.top()..area.bottom() {
                for x in 0..width {
                    assert_eq!(buffer[(x, y)].bg, theme().user_bg, "({x}, {y}) at {width}");
                    assert_ne!(buffer[(x, y)].symbol(), "▌", "no side bar at ({x}, {y})");
                }
            }
            assert!(
                row_text(&buffer, 21).trim().is_empty(),
                "a padding row first"
            );
            assert!(
                row_text(&buffer, 22).starts_with("  hello"),
                "{}",
                row_text(&buffer, 22)
            );
            let meta = row_text(&buffer, 23);
            let agent = chat.current_agent.name();
            assert!(
                meta.starts_with(&format!("  {agent}")) && meta.contains("mock-model"),
                "{meta}"
            );
            assert_eq!((cursor.x, cursor.y), (7, 22), "after the draft at {width}");
            // WHY: with no bar, the agent's name carries the focus.
            assert_eq!(buffer[(2, 23)].fg, chat.current_agent.color());
            let (buffer, _) = draw_composer(&chat, width, area, false);
            assert_eq!(buffer[(2, 23)].fg, theme().muted, "an unfocused composer");
        }
    }

    /// WCAG relative luminance of an RGB colour.
    fn luminance(color: Color) -> f64 {
        let Color::Rgb(r, g, b) = color else {
            panic!("{color:?} is not RGB");
        };
        let channel = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    /// WCAG contrast ratio: 1 for the same colour, 21 for black on white.
    fn contrast(a: Color, b: Color) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The user found the solid accent fill glaring: in every built-in RGB
    /// theme the chosen row stays a soft tint of the panel, yet shows, and
    /// its name is in bold accent. WHY no contrast floor for the name: the
    /// user wants the accent even where it reads under 3:1 on the tint
    /// (solarized-dark); bold carries it there.
    #[test]
    fn a_chosen_suggestion_is_a_soft_tint_in_every_theme() {
        let original = (active_theme_name(), theme());
        for name in builtin_theme_names() {
            set_theme_preview(name, preview_theme(name).unwrap());
            let (panel, accent) = (theme().user_bg, theme().accent);
            let tint = chosen_row_style().bg.unwrap();
            if ![panel, accent, tint]
                .iter()
                .all(|color| matches!(color, Color::Rgb(..)))
            {
                continue;
            }
            assert_ne!(tint, panel, "{name}: the chosen row shows");
            let soft = contrast(tint, panel);
            assert!(
                soft <= 1.5,
                "{name}: {tint:?} on {panel:?} glares ({soft:.2})"
            );
            let chosen_name = suggestion_name_style(true);
            assert_eq!(chosen_name.fg, Some(accent), "{name}: the chosen name");
            assert!(chosen_name.add_modifier.contains(Modifier::BOLD), "{name}");
        }
        set_theme_preview(&original.0, original.1);
    }

    #[test]
    fn the_slash_popup_is_a_filled_list_right_above_the_composer() {
        for width in [80, 140] {
            let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
            chat.insert_at_cursor('/');
            let (display, _) = displayed_slash_commands(&chat.input);
            let shown = display.len().min(SLASH_COMMAND_VISIBLE_ROWS) as u16;
            let area = Rect::new(0, 21, width, 3);
            let (buffer, cursor) = draw_composer(&chat, width, area, true);
            let text = (0..24)
                .map(|y| row_text(&buffer, y))
                .collect::<Vec<_>>()
                .join("\n");
            assert_no_box_glyphs(&buffer, Rect::new(0, 0, width, 24));
            let top = 21 - shown;
            assert!(row_text(&buffer, top - 1).trim().is_empty(), "{text}");
            let tint = chosen_row_style().bg.unwrap();
            for y in top..21 {
                let fill = if y == top { tint } else { theme().user_bg };
                for x in 0..width {
                    assert_eq!(buffer[(x, y)].bg, fill, "({x}, {y}) at {width}: {text}");
                }
            }
            for (offset, command) in display.iter().take(shown as usize).enumerate() {
                let row = row_text(&buffer, top + offset as u16);
                assert!(row[2..].starts_with(command.name), "{row}");
            }
            assert_eq!(buffer[(2, top)].fg, theme().accent, "the chosen command");
            assert!(buffer[(2, top)].modifier.contains(Modifier::BOLD));
            assert_eq!(buffer[(2, top + 1)].fg, theme().text, "another name");
            assert!(!buffer[(2, top + 1)].modifier.contains(Modifier::BOLD));
            // A thin thumb, with no track down the edge.
            let edge: Vec<&str> = (top..21).map(|y| buffer[(width - 1, y)].symbol()).collect();
            assert!(!edge.contains(&"█"), "{edge:?}");
            let thumb = edge.iter().filter(|symbol| **symbol == "▐").count();
            assert!(thumb > 0 && thumb < shown as usize, "{edge:?}");
            assert_eq!(buffer[(width - 1, top)].fg, theme().muted, "{edge:?}");
            assert!(
                row_text(&buffer, 22).starts_with("  /"),
                "the composer stays: {text}"
            );
            assert_eq!((cursor.x, cursor.y), (3, 22), "in the composer: {text}");
        }
    }

    #[test]
    fn a_narrow_slash_popup_cuts_descriptions_short_of_its_scroll_bar() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.insert_at_cursor('/');
        let width = 56;
        let (buffer, _) = draw_composer(&chat, width, Rect::new(0, 21, width, 3), true);
        let rows: Vec<String> = (21 - SLASH_COMMAND_VISIBLE_ROWS as u16..21)
            .map(|y| row_text(&buffer, y))
            .collect();
        let text = rows.join("\n");
        for row in &rows {
            let before_edge = row.chars().rev().nth(1);
            assert_eq!(
                before_edge,
                Some(' '),
                "a gap before the scroll bar: {text}"
            );
        }
        assert!(text.contains('…'), "a cut description says so: {text}");
        let agent = rows.iter().find(|row| row.contains("/agent")).expect(&text);
        let gap = agent.find("Choose").expect(&text) - agent.find("/agent").unwrap();
        assert!(
            gap <= 20,
            "a short label keeps its description near: {text}"
        );
    }

    #[test]
    fn a_slash_popup_without_room_keeps_its_chosen_row_and_says_when_nothing_matches() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.insert_at_cursor('/');
        chat.slash_selection = 6;
        let (display, _) = displayed_slash_commands(&chat.input);
        let area = Rect::new(0, 4, 80, 3);
        let (buffer, _) = draw_composer(&chat, 80, area, true);
        let text = (0..24)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        let chosen = (0..4)
            .find(|&y| buffer[(40, y)].bg == chosen_row_style().bg.unwrap())
            .expect(&text);
        assert!(
            row_text(&buffer, chosen)[2..].starts_with(display[6].name),
            "{text}"
        );
        assert!(row_text(&buffer, 5).starts_with("  /"), "{text}");

        chat.insert_str_at_cursor("zzz");
        let (buffer, _) = draw_composer(&chat, 80, Rect::new(0, 21, 80, 3), true);
        let text = (0..24)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            row_text(&buffer, 20).contains("Command not found"),
            "{text}"
        );
        assert_no_box_glyphs(&buffer, Rect::new(0, 0, 80, 24));
    }

    #[test]
    fn mention_pane_anchors_to_the_wrapped_at_character() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.insert_str_at_cursor("123456 ");
        chat.insert_at_cursor('@');
        chat.insert_at_cursor('x');

        assert_eq!(
            mention_anchor(&chat, 0.0, Rect::new(10, 20, 10, 4)),
            (12, 22)
        );

        chat.clear_input();
        chat.insert_str_at_cursor("123456789012345678901234 ");
        chat.insert_at_cursor('@');
        chat.insert_at_cursor('x');
        assert_eq!(
            mention_anchor(&chat, 0.0, Rect::new(0, 20, 30, 4)),
            (27, 21)
        );

        let mut terminal = Terminal::new(TestBackend::new(30, 24)).unwrap();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 20, 30, 4);
                render_input_with_focus(frame, &chat, 0.0, area, true);
                render_mention_pane(frame, &chat, 0.0, area);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(27, 21)].symbol(), "@");
        let row = |y: u16| (0..30).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        let rendered = (0..24).map(row).collect::<Vec<_>>().join("\n");
        assert_no_box_glyphs(buffer, Rect::new(0, 0, 30, 24));
        // The list sits on the row right above the composer, on its panel.
        assert!(row(19).contains("No mentions found"), "{rendered}");
        assert_eq!(buffer[(29, 19)].bg, theme().user_bg, "{rendered}");
        // The draft is drawn once, in the composer, not copied into the list.
        assert_eq!(rendered.matches("@x").count(), 1, "{rendered}");
    }

    #[test]
    fn the_chosen_mention_is_named_in_bold_accent() {
        use crate::model::chat::{MentionCandidate, MentionKind};
        use ratatui::{Terminal, backend::TestBackend};

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.insert_at_cursor('@');
        chat.set_mention_candidates(
            ["src/alpha.rs", "src/beta.rs"]
                .into_iter()
                .map(|target| MentionCandidate {
                    kind: MentionKind::File,
                    target: target.into(),
                    description: String::new(),
                })
                .collect(),
        );
        let area = Rect::new(0, 20, 40, 4);
        let mut terminal = Terminal::new(TestBackend::new(40, 24)).unwrap();
        let buffer = terminal
            .draw(|frame| {
                render_input_with_focus(frame, &chat, 0.0, area, true);
                render_mention_pane(frame, &chat, 0.0, area);
            })
            .unwrap()
            .buffer
            .clone();
        let rows: Vec<String> = (0..24)
            .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let text = rows.join("\n");
        let name_at = |needle: &str| {
            let y = rows
                .iter()
                .position(|row| row.contains(needle))
                .expect(&text);
            let x = rows[y][..rows[y].find(needle).unwrap()].chars().count() as u16;
            buffer[(x, y as u16)].clone()
        };
        let tint = chosen_row_style().bg.unwrap();
        let (alpha, beta) = (name_at("@src/alpha.rs"), name_at("@src/beta.rs"));
        let (chosen, other) = match alpha.bg == tint {
            true => (alpha, beta),
            false => (beta, alpha),
        };
        assert_eq!(chosen.bg, tint, "one mention is chosen: {text}");
        assert_eq!(chosen.fg, theme().accent, "the chosen name: {text}");
        assert!(chosen.modifier.contains(Modifier::BOLD), "{text}");
        assert_eq!(other.fg, theme().text, "another name stays plain: {text}");
        assert!(!other.modifier.contains(Modifier::BOLD), "{text}");
    }

    #[test]
    fn the_login_pane_shows_a_key_only_as_dots() {
        use crate::model::chat::{LoginChoice, LoginPane};
        use ratatui::{Terminal, backend::TestBackend};

        let mut pane = LoginPane::login(vec![LoginChoice {
            name: "groq".into(),
            needs_key: true,
            default_base_url: None,
            logged_in: true,
        }]);
        let render = |pane: &LoginPane| {
            let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
            let frame = terminal
                .draw(|frame| render_login_pane(frame, pane, frame.area()))
                .unwrap();
            let buffer = frame.buffer.clone();
            (0..20)
                .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let list = render(&pane);
        assert!(list.contains("groq  logged in"), "{list}");
        assert!(list.contains("another OpenAI-compatible server"), "{list}");

        pane.enter();
        "sk-secret"
            .chars()
            .for_each(|character| pane.type_char(character));
        let form = render(&pane);
        assert!(
            !form.contains("sk-secret"),
            "the key is shown in clear:\n{form}"
        );
        assert!(
            form.contains("API key") && form.contains("•••••••••"),
            "{form}"
        );
    }

    #[test]
    fn the_model_pane_lists_models_and_reverses_the_chosen_level() {
        use crate::model::chat::{ModelChoice, ModelPicker, picker_rows};
        use koteli_protocol::{ModelListOrigin, ModelListResult, ProviderModels, ProviderSource};
        use koteli_shared::reasoning::ReasoningEffort;
        use ratatui::{Terminal, backend::TestBackend};

        let current = ModelChoice::named("groq/llama-70b", Some(ReasoningEffort::High));
        let rows = picker_rows(
            "ask",
            "small",
            &std::collections::HashMap::new(),
            &["groq/qwen-32b".to_string()],
        );
        let mut picker = ModelPicker::new(rows, &current, true);
        let render = |picker: &ModelPicker, height: u16| {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
            let frame = terminal
                .draw(|frame| render_model_picker(frame, picker, &current, frame.area()))
                .unwrap();
            let buffer = frame.buffer.clone();
            let rows: Vec<String> = (0..height)
                .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            (buffer, rows)
        };

        let (_, loading) = render(&picker, 20);
        let loading = loading.join("\n");
        assert!(
            loading.contains("listing your providers' models"),
            "{loading}"
        );

        let providers: Vec<ProviderModels> = (0..30)
            .map(|index| ProviderModels {
                provider: format!("p{index:02}"),
                source: ProviderSource::Login,
                default: false,
                models: vec!["m".into()],
                origin: ModelListOrigin::Provider,
                error: None,
            })
            .chain([ProviderModels {
                provider: "groq".into(),
                source: ProviderSource::Login,
                default: false,
                models: vec!["llama-70b".into()],
                origin: ModelListOrigin::Provider,
                error: None,
            }])
            .collect();
        picker.add_catalog(&ModelListResult { providers }, &current);
        let (buffer, rows) = render(&picker, 20);
        let text = rows.join("\n");
        assert!(
            text.contains("Select Model") && text.contains("Filter:"),
            "{text}"
        );
        assert!(!text.contains("listing your providers"), "{text}");
        let chosen = rows
            .iter()
            .find(|row| row.contains("■ groq/llama-70b"))
            .unwrap_or_else(|| panic!("the chosen model is scrolled out of view:\n{text}"));
        assert!(
            chosen.contains(" off ") && chosen.contains(" high "),
            "{chosen}"
        );
        let y = rows
            .iter()
            .position(|row| row.contains("■ groq/llama-70b"))
            .unwrap() as u16;
        let col = chosen[..chosen.find(" high ").unwrap()].chars().count() as u16 + 1;
        assert!(
            buffer[(col, y)].modifier.contains(Modifier::REVERSED),
            "the chosen level is reversed"
        );
        assert!(text.contains("type to filter"), "{text}");
        assert!(rows.len() <= 20);
    }

    #[test]
    fn the_history_search_lists_its_matches_above_the_composer_newest_last() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.input_history = vec![
            format!("cargo check\nthen {}", "a long tail ".repeat(10)),
            "cargo test".into(),
            "git status".into(),
            "Cargo build".into(),
        ];
        let input_area = Rect::new(0, 16, 40, 4);
        let render = |chat: &ChatModel| {
            let mut terminal = Terminal::new(TestBackend::new(40, 20)).unwrap();
            let frame = terminal
                .draw(|frame| render_history_search_pane(frame, chat, input_area))
                .unwrap();
            let buffer = frame.buffer.clone();
            let rows: Vec<String> = (0..20)
                .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            (buffer, rows)
        };

        let (_, rows) = render(&chat);
        assert!(
            rows.iter().all(|row| row.trim().is_empty()),
            "no search, no pane"
        );

        chat.history_search_step();
        for ch in "cargo".chars() {
            chat.history_search_push(ch);
        }
        chat.history_search_step();
        let (buffer, rows) = render(&chat);
        let text = rows.join("\n");
        let row_of = |needle: &str| rows.iter().position(|row| row.contains(needle));
        assert_eq!(row_of("git status"), None, "only matches: {text}");
        let (build, test, check) = (
            row_of("Cargo build").expect(&text),
            row_of("cargo test").expect(&text),
            row_of("cargo check ⏎ then").expect(&text),
        );
        assert!(
            check < test && test < build,
            "newest nearest the composer: {text}"
        );
        assert!(build < 16, "above the composer: {text}");
        assert!(rows[check].contains('…'), "a long message is cut: {text}");
        let chosen = rows[test].find("cargo test").unwrap();
        let chosen = rows[test][..chosen].chars().count() as u16;
        assert_eq!(
            buffer[(chosen + 6, test as u16)].bg,
            chosen_row_style().bg.unwrap(),
            "the chosen match is tinted: {text}"
        );
        assert_eq!(
            buffer[(chosen, test as u16)].fg,
            theme().accent,
            "the chosen match is in the accent: {text}"
        );
        assert_eq!(
            buffer[(chosen + 6, test as u16)].fg,
            theme().accent,
            "so is the rest of the chosen entry: {text}"
        );
        let other = rows[build].find("Cargo build").unwrap();
        let other = rows[build][..other].chars().count() as u16;
        assert_eq!(
            (
                buffer[(other, build as u16)].fg,
                buffer[(other + 6, build as u16)].fg
            ),
            (theme().accent, theme().muted_light),
            "another entry keeps its muted text and accent match: {text}"
        );
        assert_eq!(
            buffer[(39, build as u16)].bg,
            theme().user_bg,
            "the other matches sit on the panel: {text}"
        );
        assert_eq!(test + 1, build, "no border row between matches: {text}");
        assert_eq!(build, 15, "the list ends right above the composer: {text}");
        assert_no_box_glyphs(&buffer, Rect::new(0, 0, 40, 20));
        assert!(
            buffer[(chosen, test as u16)]
                .modifier
                .contains(Modifier::BOLD)
                && !buffer[(chosen + 6, test as u16)]
                    .modifier
                    .contains(Modifier::BOLD),
            "the query, and only it, is marked: {text}"
        );

        for ch in "zz".chars() {
            chat.history_search_push(ch);
        }
        let (_, rows) = render(&chat);
        assert!(rows.join("\n").contains("no match"), "{}", rows.join("\n"));
    }

    #[test]
    fn theme_picker_uses_agent_picker_selection_style() {
        let colors = preview_theme("ayu").unwrap();
        let line = theme_picker_line("ayu", colors, true, true, false);
        let long_line =
            theme_picker_line("theme-name-that-does-not-fit", colors, false, false, true);

        assert_eq!(line.spans[0].content, "■");
        assert_eq!(line.spans[2].style.fg, Some(theme().accent));
        assert!(line.spans[2].style.add_modifier.contains(Modifier::BOLD));
        assert!(
            line.spans[2]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert!(line.spans[6..].iter().all(|span| span.content == "▄▄"));
        assert!(line.width() <= 36);
        assert!(long_line.width() <= 36);
        assert_eq!(long_line.spans[2].content, "theme-name-th…");
    }

    #[test]
    fn theme_picker_renders_shell_color_preference_and_explicit_escape_hint() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let colors = preview_theme("ayu").unwrap();
        chat.theme_picker_items.push(("ayu".into(), colors));
        chat.theme_picker_original = Some(("ayu".into(), colors));

        let render = |enabled| {
            set_shell_theme_colors_for_test(enabled);
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|frame| render_theme_picker(frame, &chat, frame.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let mut rendered = String::new();
            for y in 0..30 {
                for x in 0..100 {
                    rendered.push_str(buffer[(x, y)].symbol());
                }
                rendered.push('\n');
            }
            rendered
        };

        let checked = render(true);
        assert!(checked.contains("[x] Apply theme colors to shell"));
        assert!(checked.contains("Off uses native terminal colors"));
        assert!(checked.contains("Space toggle"));
        assert!(checked.contains("Esc restores theme preview only"));

        let unchecked = render(false);
        assert!(unchecked.contains("[ ] Apply theme colors to shell"));
        set_shell_theme_colors_for_test(true);
    }
}
