use super::composer::{chat_input_lines, styled_input_line};
use super::help::{HelpRow, help_rows, render_help_overlay, wrap_help_text};
use super::pickers::{
    render_login_pane, render_model_picker, render_theme_picker, theme_picker_line,
};
use super::session_picker::{render_session_picker, session_line};
use super::suggestions::{
    SLASH_COMMAND_VISIBLE_ROWS, chosen_row_style, mention_anchor, should_show_slash_pane_for_state,
    suggestion_name_style,
};
use super::*;
use crate::app::SessionListItem;
use crate::model::chat::{SLASH_COMMANDS, displayed_slash_commands};
use ratatui::style::{Color, Modifier};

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
        running: false,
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
        running: false,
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
    // T-508: a running turn's row looked like any other, with "0 msg".
    info.running = true;
    let running = text(&info);
    info.awaiting = Some("ask_human".into());
    let running_waiting = text(&info);

    assert!(waiting.contains("awaiting you: ask_human"), "{waiting}");
    assert!(
        waiting.contains("daemon"),
        "only the daemon has it: {waiting}"
    );
    assert!(!idle.contains("awaiting"), "{idle}");
    assert!(!idle.contains("running"), "{idle}");
    assert!(running.contains("  running  "), "{running}");
    assert_eq!(running_waiting, waiting, "what it waits on says more");

    // On a 100-column terminal the list shows 64 columns of a row, and the
    // mark stood behind its date.
    info.title = "A title longer than the column the list has for it".into();
    for (awaiting, mark) in [(None, "running"), (Some("bash".to_owned()), "awaiting you")] {
        info.awaiting = awaiting;
        let row: String = session_line(&info, false, false, 64)
            .spans
            .iter()
            .map(|span| span.content.to_string())
            .collect();
        let shown: String = row.chars().take(64).collect();
        assert!(shown.contains(mark), "{shown}");
    }
}
use async_trait::async_trait;
use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
use koteli_core::tool::{ChatMessage, ToolDef};
use std::sync::Arc;

pub(super) struct NoopBackend;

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

/// A bar in the composer's place at `area` of a `width` x 24 screen: the
/// frame and the cursor.
fn draw_bar(
    width: u16,
    draw: impl FnOnce(&mut Frame),
) -> (ratatui::buffer::Buffer, ratatui::layout::Position) {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
    let buffer = terminal.draw(draw).unwrap().buffer.clone();
    let cursor = terminal.get_cursor_position().unwrap();
    (buffer, cursor)
}

/// The composer's panel at `area`: filled, unframed, a padding row first,
/// and `label` where the composer names its agent, at its text column.
fn assert_composer_panel(buffer: &ratatui::buffer::Buffer, area: Rect, label: &str) {
    assert_no_box_glyphs(buffer, area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            assert_eq!(buffer[(x, y)].bg, theme().user_bg, "({x}, {y})");
        }
    }
    assert!(
        row_text(buffer, area.top()).trim().is_empty(),
        "a padding row first: {:?}",
        row_text(buffer, area.top())
    );
    let name = row_text(buffer, area.bottom() - 1);
    assert_eq!(name.trim_end(), format!("  {label}"), "{name}");
}

#[test]
fn the_transcript_mode_bar_draws_on_the_composer_panel() {
    for width in [80, 140] {
        let area = Rect::new(0, 21, width, 3);
        let mode = crate::app::TranscriptMode::default();
        let (buffer, _) = draw_bar(width, |frame| {
            render_transcript_mode_bar(frame, mode, None, area, true, BarMotion::default());
        });
        assert_composer_panel(&buffer, area, "Transcript");
        let hints = row_text(&buffer, 22);
        assert!(hints.starts_with("  j/k move · v select"), "{hints}");
        // A key reads at a glance in the text colour; its action is muted.
        assert_eq!(buffer[(2, 22)].fg, theme().text, "the key j/k");
        assert_eq!(buffer[(6, 22)].fg, theme().muted, "its action, move");
        // WHY: as with the agent's name, the name carries the focus.
        assert_eq!(buffer[(2, 23)].fg, theme().accent, "at {width}");
        assert!(buffer[(2, 23)].modifier.contains(Modifier::BOLD));
        let (buffer, _) = draw_bar(width, |frame| {
            render_transcript_mode_bar(frame, mode, None, area, false, BarMotion::default());
        });
        assert_eq!(buffer[(2, 23)].fg, theme().muted, "an unfocused bar");

        // Its state stands at the right, a column in, as the agent tabs do.
        let selecting = crate::app::TranscriptMode {
            mark: Some(crate::app::TranscriptRow::default()),
            ..mode
        };
        let search = crate::app::TranscriptSearch {
            query: "needle".into(),
            matches: vec![
                crate::app::SearchMatch {
                    entry: 0,
                    range: 0..6,
                };
                5
            ],
            current: Some(1),
            parked: true,
            ..Default::default()
        };
        let (buffer, _) = draw_bar(width, |frame| {
            render_transcript_mode_bar(
                frame,
                selecting,
                Some(&search),
                area,
                true,
                BarMotion::default(),
            );
        });
        assert_composer_panel(&buffer, area, "Transcript");
        let row = row_text(&buffer, 22);
        assert!(row.starts_with("  j/k extend"), "{row}");
        assert!(row.ends_with("selecting · 2/5 "), "{row:?} at {width}");
    }
}

#[test]
fn the_find_bar_draws_on_the_composer_panel() {
    for width in [80, 140] {
        let area = Rect::new(0, 21, width, 3);
        let search = crate::app::TranscriptSearch {
            query: "needle".into(),
            cursor: 6,
            matches: vec![
                crate::app::SearchMatch {
                    entry: 0,
                    range: 0..6,
                };
                3
            ],
            current: Some(0),
            complete: true,
            ..Default::default()
        };
        let (buffer, cursor) = draw_bar(width, |frame| {
            render_search_bar(frame, &search, area, true, BarMotion::default());
        });
        assert_composer_panel(&buffer, area, "Find");
        let row = row_text(&buffer, 22);
        assert!(row.starts_with("  needle "), "{row}");
        assert!(row.ends_with("1/3 "), "{row:?} at {width}");
        assert_eq!((cursor.x, cursor.y), (8, 22), "after the query at {width}");
        assert_eq!(buffer[(2, 23)].fg, theme().accent, "at {width}");
        assert!(buffer[(2, 23)].modifier.contains(Modifier::BOLD));

        let (buffer, _) = draw_bar(width, |frame| {
            render_search_bar(frame, &search, area, false, BarMotion::default());
        });
        assert_eq!(buffer[(2, 23)].fg, theme().muted, "an unfocused bar");

        // A query wider than the bar keeps its cursor in view.
        let long = crate::app::TranscriptSearch {
            query: "x".repeat(width as usize * 2),
            cursor: width as usize * 2,
            complete: true,
            ..Default::default()
        };
        let (buffer, cursor) = draw_bar(width, |frame| {
            render_search_bar(frame, &long, area, true, BarMotion::default());
        });
        assert_composer_panel(&buffer, area, "Find");
        assert_eq!(cursor.y, 22);
        assert!(cursor.x < width - 1, "{} at {width}", cursor.x);
        assert!(row_text(&buffer, 22).ends_with("no matches "));
    }
}

/// A motion of `length` that has run `ran` past the frame it started in.
fn ran(length: std::time::Duration, ran: std::time::Duration) -> crate::app::Motion {
    let mut motion = crate::app::Motion::new(length);
    motion.advance(std::time::Duration::ZERO);
    motion.advance(ran);
    motion
}

fn search_for(query: &str, found: usize, complete: bool) -> crate::app::TranscriptSearch {
    crate::app::TranscriptSearch {
        query: query.into(),
        cursor: query.len(),
        matches: vec![
            crate::app::SearchMatch {
                entry: 0,
                range: 0..1,
            };
            found
        ],
        current: (found > 0).then_some(0),
        complete,
        ..Default::default()
    }
}

#[test]
fn a_narrow_bar_drops_whole_hints_for_an_ellipsis() {
    let area = Rect::new(0, 21, 40, 3);
    let (buffer, _) = draw_bar(40, |frame| {
        let mode = crate::app::TranscriptMode::default();
        render_transcript_mode_bar(frame, mode, None, area, true, BarMotion::default());
    });
    let row = row_text(&buffer, 22);
    assert_eq!(
        row.trim_end(),
        "  j/k move · v select · y copy …",
        "{row:?}"
    );
}

#[test]
fn an_empty_find_bar_says_what_it_does_until_a_character_is_typed() {
    for width in [80, 140] {
        let area = Rect::new(0, 21, width, 3);
        let empty = crate::app::TranscriptSearch::default();
        let (buffer, cursor) = draw_bar(width, |frame| {
            render_search_bar(frame, &empty, area, true, BarMotion::default());
        });
        assert_composer_panel(&buffer, area, "Find");
        let row = row_text(&buffer, 22);
        assert_eq!(
            row.trim_end(),
            "  type to find · ↵ next · ⇧↵ previous · esc close",
            "at {width}"
        );
        assert_eq!(buffer[(2, 22)].fg, theme().muted, "the hint is not a query");
        assert_eq!(buffer[(17, 22)].fg, theme().text, "the key ↵");
        assert_eq!(
            (cursor.x, cursor.y),
            (2, 22),
            "the cursor where typing starts"
        );

        let typed = search_for("a", 1, true);
        let (buffer, _) = draw_bar(width, |frame| {
            render_search_bar(frame, &typed, area, true, BarMotion::default());
        });
        assert!(!row_text(&buffer, 22).contains("type to find"));
    }
}

#[test]
fn an_opening_bar_fades_its_line_in_and_sweeps_its_name_once() {
    use crate::app::motion::BAR_INTRO;
    use std::time::Duration;
    let area = Rect::new(0, 21, 80, 3);
    let mode = crate::app::TranscriptMode::default();
    let draw = |intro: Option<crate::app::Motion>| {
        draw_bar(80, |frame| {
            let motion = BarMotion {
                intro,
                ..BarMotion::default()
            };
            render_transcript_mode_bar(frame, mode, None, area, true, motion);
        })
        .0
    };
    let name =
        |buffer: &ratatui::buffer::Buffer| (2..12).map(|x| buffer[(x, 23)].fg).collect::<Vec<_>>();

    let start = draw(Some(ran(BAR_INTRO, Duration::ZERO)));
    assert_composer_panel(&start, area, "Transcript");
    assert_eq!(start[(2, 22)].fg, theme().user_bg, "the keys start hidden");
    assert!(
        name(&start).iter().all(|fg| *fg == theme().accent),
        "the band waits off the left"
    );

    let middle = draw(Some(ran(BAR_INTRO, Duration::from_millis(160))));
    assert_eq!(middle[(2, 22)].fg, theme().text, "faded in within a third");
    assert!(
        name(&middle).iter().any(|fg| *fg != theme().accent),
        "the band is on the name"
    );

    let end = draw(None);
    assert_eq!(end[(2, 22)].fg, theme().text);
    assert!(name(&end).iter().all(|fg| *fg == theme().accent));
}

#[test]
fn a_query_that_finds_nothing_turns_the_warning_colour_and_its_count_flashes() {
    use crate::app::motion::NO_MATCH_FLASH;
    use std::time::Duration;
    let area = Rect::new(0, 21, 80, 3);
    let draw = |search: &crate::app::TranscriptSearch, no_match| {
        draw_bar(80, |frame| {
            let motion = BarMotion {
                no_match,
                ..BarMotion::default()
            };
            render_search_bar(frame, search, area, true, motion);
        })
        .0
    };
    // "no matches" ends a column in: its first cell is at 80 - 1 - 10.
    let count = 69;

    let found = draw(&search_for("zz", 2, true), None);
    assert_eq!(found[(2, 22)].fg, theme().text, "a query that matches");

    let nothing = search_for("zzz", 0, true);
    let settled = draw(&nothing, None);
    assert!(row_text(&settled, 22).ends_with("no matches "));
    assert_eq!(settled[(2, 22)].fg, theme().warn, "the query");
    assert_eq!(settled[(count, 22)].fg, theme().warn, "the count");
    assert_eq!(settled[(count, 22)].bg, theme().user_bg);

    let flashing = draw(&nothing, Some(ran(NO_MATCH_FLASH, Duration::ZERO)));
    assert_eq!(flashing[(count, 22)].fg, theme().text, "lit at the start");
    assert_ne!(flashing[(count, 22)].bg, theme().user_bg);
    assert_eq!(row_text(&flashing, 23).trim_end(), "  Find");
}

#[test]
fn a_search_still_reading_entries_shimmers_its_count() {
    let area = Rect::new(0, 21, 80, 3);
    let draw = |search: &crate::app::TranscriptSearch, phase: f64| {
        let buffer = draw_bar(80, |frame| {
            let motion = BarMotion {
                phase,
                ..BarMotion::default()
            };
            render_search_bar(frame, search, area, true, motion);
        })
        .0;
        (68..79).map(|x| buffer[(x, 22)].fg).collect::<Vec<_>>()
    };
    let reading = search_for("zzz", 0, false);
    let early = draw(&reading, 1.0);
    let later = draw(&reading, 3.0);
    assert_ne!(early, later, "the band moves with the phase");

    let done = search_for("zzz", 3, true);
    assert_eq!(
        draw(&done, 1.0),
        draw(&done, 3.0),
        "a finished count is still"
    );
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
        assert_eq!(
            buffer[(2, top + 1)].fg,
            crate::view::row_fade::faded(theme().text, theme().user_bg, 1),
            "another name, a row from the choice, recedes a step"
        );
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
    assert_eq!(
        other.fg,
        crate::view::row_fade::faded(theme().text, other.bg, 1),
        "another name stays plain, a row from the choice: {text}"
    );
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

    pane.checking = true;
    let checking = render(&pane);
    assert!(
        checking.contains("Checking with the server… · Esc cancel"),
        "{checking}"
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
        chosen.contains(" default ") && chosen.contains(" high "),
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
    let away = build.abs_diff(test) as u16;
    let bg = buffer[(other, build as u16)].bg;
    assert_eq!(
        (
            buffer[(other, build as u16)].fg,
            buffer[(other + 6, build as u16)].fg
        ),
        (
            crate::view::row_fade::faded(theme().accent, bg, away),
            crate::view::row_fade::faded(theme().muted_light, bg, away)
        ),
        "another entry keeps its muted text and accent match, receding: {text}"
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
    let long_line = theme_picker_line("theme-name-that-does-not-fit", colors, false, false, true);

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
