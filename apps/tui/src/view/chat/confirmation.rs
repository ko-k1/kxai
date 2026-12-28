use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::app::Motion;
use crate::model::chat::{ChatModel, PendingConfirmation};
use crate::theme::*;

use super::motion::{bar_name, fade, faded_in};
use super::overlays::chosen_tint;
use super::wrap_line_raw;

/// What moves on an approval prompt: its intro as it opens, and the chosen
/// answer's tint sliding from the button it left.
#[derive(Clone, Copy, Default)]
pub(super) struct PromptMotion {
    pub(super) intro: Option<Motion>,
    pub(super) slide: Option<(usize, Motion)>,
}

pub(super) fn confirmation_pane_height(chat: &ChatModel, area: Rect, input_height: u16) -> u16 {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return 0;
    };

    let available = area.height.saturating_sub(input_height).saturating_sub(1);
    if available < 3 {
        return 0;
    }

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    // WHY up to half the room: what is allowed must be read first, and the
    // transcript above says why the agent asks.
    let tallest = (available / 2).clamp(9, 18);
    let mut rows = confirmation_lines(pc, content_width, usize::from(tallest) - 2).len();
    if !pc.is_question() {
        // The question, a blank row, the buttons, and the keys.
        const AROUND: usize = 4;
        // WHY no more of the description: it is the same at every prompt, so
        // it gets a blank row and the two its warning needs.
        const DESCRIPTION: usize = 3;
        let does = koteli_core::tool::what_the_call_does(&pc.details, &pc.name);
        // WHY a part: a written file can be long, and a row holds no more
        // characters than its width.
        let part: String = does
            .chars()
            .take(usize::from(tallest) * content_width)
            .collect();
        let does = wrapped_confirmation_text(part, Style::default(), content_width).len();
        rows = rows.min(AROUND + usize::from(is_delegation(pc)) + does + DESCRIPTION);
    }
    (rows as u16 + 2).clamp(3, tallest).min(available)
}

/// Whether `pc` asks to hand work to a worker, which validates and commits
/// it (I-082 F15).
fn is_delegation(pc: &PendingConfirmation) -> bool {
    matches!(pc.name.as_str(), "run_coding_task" | "run_agent_task")
}

pub(super) fn render_confirmation_pane(
    f: &mut Frame,
    chat: &ChatModel,
    area: Rect,
    motion: PromptMotion,
) {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return;
    };

    let title = if pc.is_question() {
        " A worker asks "
    } else if pc.ask_mode {
        " Ask agent "
    } else {
        // WHY not "destructive": every command and every write asks, `ls`
        // too, and a warning on each says nothing about any (T-499).
        " Approval required "
    };
    // WHY: a prompt that needs the user should be seen arriving: its frame
    // and text fade in over the first third of its intro while one shimmer
    // sweeps its title, as the composer's bars open.
    let under = panel_under();
    let border = match motion.intro {
        Some(intro) => fade(under, theme().warn, intro.eased_until(INTRO_FADE_SHARE)),
        None => theme().warn,
    };
    let title_style = Style::default()
        .fg(theme().warn)
        .add_modifier(Modifier::BOLD);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(border))
        .title(bar_name(title, title_style, motion.intro));

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    let content_height = area.height.saturating_sub(2) as usize;
    let lines = confirmation_lines_moving(pc, content_width, content_height, motion.slide)
        .into_iter()
        .map(|line| faded_in(line, under, motion.intro))
        .collect::<Vec<_>>();

    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

/// Share of a prompt's intro its frame and text take to fade in.
const INTRO_FADE_SHARE: f64 = 1.0 / 3.0;

/// The colour under the prompt, which its intro fades in from and its
/// chosen button is tinted from.
///
/// WHY the surface last: on a transparent theme whose terminal did not say
/// its colour, it is the nearest the theme knows.
fn panel_under() -> ratatui::style::Color {
    crate::theme::ground().unwrap_or(theme().surface)
}

/// `line` cut to at most `max_width` terminal cells.
///
/// WHY cells: a wide (CJK) character fills two, so a cut counted in `char`s
/// kept up to twice the room and pushed the `...` that marks a cut command
/// past the pane's edge.
fn clip_line(line: Line<'static>, max_width: usize) -> Line<'static> {
    use unicode_segmentation::UnicodeSegmentation;

    let mut remaining = max_width.max(1);
    let mut spans = Vec::new();
    for span in line.spans {
        let mut clipped = String::new();
        let mut cut = false;
        for grapheme in span.content.graphemes(true) {
            let width = crate::markdown::grapheme_width(grapheme);
            if remaining == 0 || width > remaining {
                cut = true;
                break;
            }
            clipped.push_str(grapheme);
            remaining -= width;
        }
        if !clipped.is_empty() {
            spans.push(Span::styled(clipped, span.style));
        }
        if cut {
            break;
        }
    }
    Line::from(spans)
}

fn truncated_line_marker(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    let marker = if max_width >= 3 { "..." } else { "." };
    let marker_width = marker.chars().count().min(max_width);
    let prefix_width = max_width.saturating_sub(marker_width);
    let mut spans = if prefix_width > 0 {
        clip_line(line, prefix_width).spans
    } else {
        Vec::new()
    };
    spans.push(Span::styled(
        marker.chars().take(marker_width).collect::<String>(),
        Style::default().fg(theme().muted),
    ));
    Line::from(spans)
}

fn truncate_lines(
    mut lines: Vec<Line<'static>>,
    max_lines: usize,
    max_width: usize,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }
    if lines.len() > max_lines {
        let last = truncated_line_marker(lines[max_lines - 1].clone(), max_width);
        lines.truncate(max_lines);
        lines[max_lines - 1] = last;
    }
    lines
}

fn wrapped_confirmation_text(text: String, style: Style, max_width: usize) -> Vec<Line<'static>> {
    let max_width = max_width.max(1);
    wrap_line_raw(&Line::from(Span::styled(text, style)), max_width)
        .into_iter()
        .map(|line| clip_line(line, max_width))
        .collect()
}

fn confirmation_help_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    let help = if pc.is_question() {
        "Enter to answer · Enter alone or Esc declines · Ctrl+Q quit"
    } else if pc.ask_mode {
        "Enter to send · Esc back · Ctrl+Q quit"
    } else {
        "hjkl/Tab · Enter confirm · Esc deny · Ctrl+Q quit"
    };
    clip_line(
        Line::from(Span::styled(help, Style::default().fg(theme().muted))),
        max_width,
    )
}

fn confirmation_tool_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    clip_line(
        Line::from(Span::styled(
            format!("Tool: {}", pc.name),
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD),
        )),
        max_width,
    )
}

/// The answers on one row: the chosen one in bold accent on a soft tint of
/// the prompt (never a solid accent fill, which glared), the others in the
/// text colour. While `slide` plays, the tint leaves the button it names as
/// it reaches the chosen one.
fn confirmation_button_line(
    pc: &PendingConfirmation,
    max_width: usize,
    slide: Option<(usize, Motion)>,
) -> Line<'static> {
    let buttons = [" Allow once ", " This session ", " Ask agent ", " Deny "];
    let under = panel_under();
    let tint = chosen_tint(under);
    let blends = matches!(
        (under, tint),
        (
            ratatui::style::Color::Rgb(..),
            ratatui::style::Color::Rgb(..)
        )
    );

    let mut button_line = Vec::new();
    for (i, label) in buttons.iter().enumerate() {
        let is_sel = i == pc.selection;
        // How much of the tint this button holds: all of it on the chosen
        // one, unless the slide is still carrying it over.
        let share = match slide.filter(|_| blends) {
            Some((_, slide)) if is_sel => slide.eased(),
            Some((from, slide)) if i == from => 1.0 - slide.eased(),
            _ => f64::from(u8::from(is_sel)),
        };
        let bg = if share >= 1.0 {
            tint
        } else if share > 0.0 {
            fade(under, tint, share)
        } else {
            theme().background
        };
        let style = if is_sel {
            Style::default()
                .fg(theme().accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme().text)
        };
        button_line.push(Span::styled(label.to_string(), style.bg(bg)));
        if i + 1 < buttons.len() {
            button_line.push(Span::raw("  "));
        }
    }

    clip_line(Line::from(button_line), max_width)
}

fn confirmation_lines(
    pc: &PendingConfirmation,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    confirmation_lines_moving(pc, max_width, max_lines, None)
}

/// The prompt's rows, its buttons as far as `slide` has moved the choice.
fn confirmation_lines_moving(
    pc: &PendingConfirmation,
    max_width: usize,
    max_lines: usize,
    slide: Option<(usize, Motion)>,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }

    let max_width = max_width.max(1);

    if pc.is_question() {
        return question_lines(pc, max_width, max_lines);
    }

    if pc.ask_mode {
        let text = if pc.ask_text.is_empty() {
            "Message agent:".to_string()
        } else {
            pc.ask_text.clone()
        };

        let controls = if max_lines == 1 {
            vec![confirmation_help_line(pc, max_width)]
        } else if max_lines == 2 {
            let text_line =
                wrapped_confirmation_text(text, Style::default().fg(theme().text), max_width)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Line::from(""));
            vec![text_line, confirmation_help_line(pc, max_width)]
        } else {
            let text_line =
                wrapped_confirmation_text(text, Style::default().fg(theme().text), max_width)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Line::from(""));
            vec![
                clip_line(
                    Line::from(Span::styled(
                        "Ask agent:",
                        Style::default()
                            .fg(theme().warn)
                            .add_modifier(Modifier::BOLD),
                    )),
                    max_width,
                ),
                text_line,
                confirmation_help_line(pc, max_width),
            ]
        };

        let mut body = Vec::new();
        let body_limit = max_lines.saturating_sub(controls.len());
        if body_limit > 0 {
            body.push(confirmation_tool_line(pc, max_width));
        }
        let details_limit = body_limit.saturating_sub(body.len());
        body.extend(truncate_lines(
            wrapped_confirmation_text(
                pc.details.clone(),
                Style::default().fg(theme().text),
                max_width,
            ),
            details_limit,
            max_width,
        ));

        body.extend(controls);
        return body;
    }

    let controls = if max_lines == 1 {
        vec![confirmation_button_line(pc, max_width, slide)]
    } else {
        vec![
            confirmation_button_line(pc, max_width, slide),
            confirmation_help_line(pc, max_width),
        ]
    };

    let body_limit = max_lines.saturating_sub(controls.len());
    let mut lines = Vec::new();
    if body_limit > 0 {
        lines.push(clip_line(
            Line::from(Span::styled(
                if is_delegation(pc) {
                    "Hand this change to a validated worker?".to_owned()
                } else {
                    format!("Allow {}?", pc.name)
                },
                Style::default()
                    .fg(theme().warn)
                    .add_modifier(Modifier::BOLD),
            )),
            max_width,
        ));
    }
    if is_delegation(pc) && lines.len() < body_limit {
        lines.push(confirmation_tool_line(pc, max_width));
    }
    let details_limit = body_limit.saturating_sub(lines.len());
    lines.extend(truncate_lines(
        wrapped_confirmation_text(
            pc.details.clone(),
            Style::default().fg(theme().text),
            max_width,
        ),
        details_limit,
        max_width,
    ));
    if lines.len() < body_limit {
        lines.push(Line::from(""));
    }
    lines.extend(controls);
    lines
}

/// A worker's question: the question first, then the answer being typed,
/// then the keys; the question is clipped before the answer or the keys.
fn question_lines(
    pc: &PendingConfirmation,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    let answer = if pc.ask_text.is_empty() {
        Span::styled("Type your answer", Style::default().fg(theme().muted))
    } else {
        Span::styled(pc.ask_text.clone(), Style::default().fg(theme().text))
    };
    let answer_line = clip_line(
        Line::from(vec![
            Span::styled(
                "Answer: ",
                Style::default()
                    .fg(theme().warn)
                    .add_modifier(Modifier::BOLD),
            ),
            answer,
        ]),
        max_width,
    );
    let controls = match max_lines {
        1 => vec![answer_line],
        _ => vec![answer_line, confirmation_help_line(pc, max_width)],
    };
    let mut lines = truncate_lines(
        wrapped_confirmation_text(
            pc.details.clone(),
            Style::default()
                .fg(theme().text)
                .add_modifier(Modifier::BOLD),
            max_width,
        ),
        max_lines.saturating_sub(controls.len()),
        max_width,
    );
    lines.extend(controls);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("")
    }

    fn lines_text(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    fn pending_confirmation_for_test(details: &str, ask_mode: bool) -> PendingConfirmation {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        PendingConfirmation {
            id: "c1".to_string(),
            details: details.to_string(),
            name: "run_command".to_string(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode,
        }
    }

    struct NoopBackend;

    #[async_trait::async_trait]
    impl koteli_core::chat::ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[koteli_core::tool::ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[koteli_core::tool::ToolDef],
        ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(koteli_core::chat::ChatResponse {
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

    /// The pane rendered at 80 columns, as text.
    fn rendered_pane(pc: PendingConfirmation) -> String {
        use ratatui::{Terminal, backend::TestBackend};
        let mut chat = ChatModel::new(
            std::sync::Arc::new(NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        );
        chat.pending_confirmation = Some(pc);
        let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
        let frame = terminal
            .draw(|f| render_confirmation_pane(f, &chat, f.area(), PromptMotion::default()))
            .unwrap();
        (0..9)
            .map(|y| {
                (0..80)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// F15: handing work to a validated worker is an approval. So is a
    /// command: `ls` was called destructive too (T-499).
    #[test]
    fn a_delegation_and_a_command_ask_for_approval_each_in_its_words() {
        let mut delegation = pending_confirmation_for_test("add a sub function", false);
        delegation.name = "run_coding_task".into();
        let text = rendered_pane(delegation);
        assert!(text.contains(" Approval required "), "{text}");
        assert!(
            text.contains("Hand this change to a validated worker?"),
            "{text}"
        );
        assert!(!text.to_lowercase().contains("destructive"), "{text}");

        let text = rendered_pane(pending_confirmation_for_test("rm -rf target", false));
        assert!(text.contains(" Approval required "), "{text}");
        assert!(text.contains("Allow run_command?"), "{text}");
        assert!(text.contains("rm -rf target"), "{text}");
        assert!(!text.to_lowercase().contains("destructive"), "{text}");
    }

    /// The box grows for what is to be read, up to half the room, and always
    /// keeps the buttons (T-499).
    #[test]
    fn the_box_grows_with_the_command_up_to_half_the_room() {
        let height_of = |text: &str, screen: u16| {
            let mut chat = ChatModel::new(
                std::sync::Arc::new(NoopBackend),
                Vec::new(),
                koteli_core::chat::ChatConfig::default(),
            );
            chat.pending_confirmation = Some(pending_confirmation_for_test(text, false));
            confirmation_pane_height(&chat, Rect::new(0, 0, 80, screen), 3)
        };
        let height = |rows, screen| height_of(&vec!["echo one"; rows].join("\n"), screen);
        // The frame, the question, the command, a blank row, buttons, keys.
        assert_eq!(height(1, 40), 7);
        assert_eq!(height(8, 40), 14);
        assert_eq!(height(50, 40), 18);
        assert_eq!(height(50, 24), 10);
        assert_eq!(height(50, 10), 6);

        // A long description does not make it grow further.
        let about = format!("ls\n\nAbout run_command: {}", "words ".repeat(200));
        assert_eq!(height_of(&about, 40), 10);
        assert_eq!(height_of("ls\n\nAbout run_command: Lists.", 40), 9);
    }

    /// The command stands before the tool's warning, and both in the box of a
    /// small terminal (T-499).
    #[test]
    fn a_command_and_the_warning_on_it_are_both_read() {
        let text = rendered_pane(pending_confirmation_for_test(
            "rm -rf src\n\nAbout run_command: WARNING: UNTRUSTED HOST COMMAND. This runs with \
             your operating-system permissions and may access or modify files, credentials, \
             processes, or network resources outside the transactional workspace.",
            false,
        ));
        let at = |part: &str| text.find(part).unwrap_or_else(|| panic!("{part}\n{text}"));
        assert!(
            at("rm -rf src") < at("WARNING: UNTRUSTED HOST COMMAND"),
            "{text}"
        );
        assert!(at("credentials") < at("Allow once"), "{text}");
    }

    #[test]
    fn confirmation_lines_keep_buttons_visible_for_long_multiline_command() {
        let pc = pending_confirmation_for_test(
            "powershell -NoProfile -Command \"Remove-Item -Recurse -Force C:\\very\\long\\directory\\name\\with\\many\\segments\"\nsecond destructive line that should be clipped",
            false,
        );

        let lines = confirmation_lines(&pc, 32, 5);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 5);
        assert!(lines.iter().all(|line| line.width() <= 32));
        assert!(text.contains("Allow once"));
        // T-510: no answer for the directory.
        let wide = lines_text(&confirmation_lines(&pc, 100, 5)).join("\n");
        assert!(
            wide.contains(" Allow once    This session    Ask agent    Deny "),
            "{wide}"
        );
        assert!(text.contains("Enter confirm"));
    }

    /// A command in wide characters is cut by terminal cells, so the `...`
    /// that says it was cut lands inside the pane instead of past its edge.
    #[test]
    fn a_wide_command_cut_short_still_shows_it_was_cut() {
        let command = "ビルド成果物と一時ファイルとキャッシュを削除します。".repeat(12);

        let lines = confirmation_lines(&pending_confirmation_for_test(&command, false), 32, 5);
        let texts = lines_text(&lines);
        assert!(
            texts
                .iter()
                .all(|text| crate::markdown::str_display_width(text) <= 32),
            "{texts:#?}"
        );
        assert!(texts.iter().any(|text| text.ends_with("...")), "{texts:#?}");

        let pane = rendered_pane(pending_confirmation_for_test(&command, false));
        assert!(pane.contains("..."), "{pane}");
    }

    /// A worker's question shows the question and an answer box, not the
    /// tool buttons, and keeps the keys visible.
    #[test]
    fn a_question_shows_the_question_and_an_answer_box() {
        let mut pc = pending_confirmation_for_test("Which marker text should I append?", true);
        pc.name = "ask_human".into();

        let text = lines_text(&confirmation_lines(&pc, 80, 7)).join("\n");
        assert!(
            text.contains("Which marker text should I append?"),
            "{text}"
        );
        assert!(text.contains("Answer: Type your answer"), "{text}");
        assert!(text.contains("Ctrl+Q quit"), "{text}");
        assert!(
            !text.contains("Allow once") && !text.contains("Tool:"),
            "{text}"
        );

        pc.ask_text = "the word koteli".into();
        let tight = confirmation_lines(&pc, 30, 3);
        let tight_text = lines_text(&tight).join("\n");
        assert!(tight.len() <= 3 && tight.iter().all(|line| line.width() <= 30));
        assert!(
            tight_text.contains("Answer: the word koteli"),
            "{tight_text}"
        );
    }

    #[test]
    fn ask_confirmation_lines_keep_send_hint_visible_for_long_command() {
        let pc = pending_confirmation_for_test(
            "rm -rf target/some/really/long/path/that/wraps\nand another line",
            true,
        );

        let lines = confirmation_lines(&pc, 28, 4);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 4);
        assert!(lines.iter().all(|line| line.width() <= 28));
        assert!(text.contains("Enter to send"));
    }
}
