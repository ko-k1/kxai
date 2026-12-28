//! A pane's surfaces fading on real frames: each faded frame is compared
//! with the same state drawn without the frame clock, which shows every
//! surface settled.

use std::time::Duration;

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect};

use super::tests::chat;
use super::*;
use crate::app::fade::{LAYER_FADE_IN, LAYER_FADE_OUT};
use crate::app::{ChatPaneRenderState, Motion, motion};
use crate::model::chat::ChatEntry;

const AREA: Rect = Rect::new(0, 0, 60, 16);

/// Draw the pane as frame `frame` (0 draws without the clock).
fn draw(chat: &mut ChatModel, pane: &mut ChatPaneRenderState, frame: u64) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(AREA.width, AREA.height)).unwrap();
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    terminal
        .draw(|f| {
            draw_chat_pane(
                f,
                chat,
                pane,
                ChatPaneRenderInput {
                    area: AREA,
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame,
                },
            );
        })
        .unwrap()
        .buffer
        .clone()
}

/// The pane as it settles, drawn without the frame clock.
fn settled(chat: &mut ChatModel) -> Buffer {
    draw(chat, &mut ChatPaneRenderState::default(), 0)
}

/// Run the pane's fades `ms` further, after the step a fresh fade skips.
fn run(pane: &mut ChatPaneRenderState, ms: u64) {
    pane.fades.advance(Duration::ZERO);
    pane.fades.advance(Duration::from_millis(ms));
}

/// A chat with a few rows of transcript under where surfaces open.
fn talking() -> ChatModel {
    let mut chat = chat();
    chat.notifications.clear();
    for text in [
        "first question",
        "an answer that runs on",
        "second question",
    ] {
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: text.into(),
            action: None,
        });
    }
    chat
}

fn differing_cells(a: &Buffer, b: &Buffer) -> usize {
    a.content
        .iter()
        .zip(&b.content)
        .filter(|(a, b)| a != b)
        .count()
}

#[test]
fn an_overlay_fades_in_as_it_opens_and_out_as_it_closes() {
    let mut chat = talking();
    let mut pane = ChatPaneRenderState::default();
    let closed = draw(&mut chat, &mut pane, 1);
    assert_eq!(closed, settled(&mut chat));

    chat.show_help = true;
    let open = settled(&mut chat);
    assert!(
        differing_cells(&closed, &open) > 100,
        "help covers the pane"
    );
    let opening = draw(&mut chat, &mut pane, 2);
    assert_eq!(opening, closed, "it opens from what was under it");
    assert!(pane.fades.overlays.is_running());
    run(&mut pane, 50);
    let midway = draw(&mut chat, &mut pane, 3);
    assert!(differing_cells(&midway, &closed) > 0 && differing_cells(&midway, &open) > 0);
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 4), open);
    assert!(!pane.fades.overlays.is_running());

    chat.show_help = false;
    let closing = draw(&mut chat, &mut pane, 5);
    assert_eq!(closing, open, "it closes from what it showed");
    run(&mut pane, 40);
    let fading = draw(&mut chat, &mut pane, 6);
    assert!(differing_cells(&fading, &closed) > 0 && differing_cells(&fading, &open) > 0);
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 7), closed);
}

#[test]
fn a_frame_without_the_clock_shows_every_surface_settled() {
    let mut chat = talking();
    chat.show_help = true;
    let mut pane = ChatPaneRenderState::default();
    let first = draw(&mut chat, &mut pane, 0);
    assert!(row_has(&first, "Help"), "drawn at once");
    assert!(!pane.fades.is_running(), "no fade without the clock");
}

fn row_has(buffer: &Buffer, needle: &str) -> bool {
    (0..buffer.area.height).any(|y| {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect::<String>()
            .contains(needle)
    })
}

#[test]
fn a_list_fades_as_it_opens_but_not_as_its_matches_change() {
    let mut chat = talking();
    let mut pane = ChatPaneRenderState::default();
    let closed = draw(&mut chat, &mut pane, 1);
    chat.input = "/".into();
    chat.cursor = 1;
    let typed = settled(&mut chat);
    let opening = draw(&mut chat, &mut pane, 2);
    assert!(pane.fades.lists.is_running(), "the slash list fades in");
    assert_ne!(opening, typed, "not at once");
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 3), typed);

    chat.input = "/he".into();
    chat.cursor = 3;
    let narrowed = draw(&mut chat, &mut pane, 4);
    assert!(
        !pane.fades.lists.is_running(),
        "typing in an open list never fades"
    );
    assert_eq!(narrowed, settled(&mut chat));

    chat.input.clear();
    chat.cursor = 0;
    draw(&mut chat, &mut pane, 5);
    assert!(pane.fades.lists.is_running(), "closing fades it out");
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 6), closed);
}

#[test]
fn the_busy_row_fades_out_as_the_turn_ends() {
    let mut chat = talking();
    chat.agent_busy = true;
    let mut pane = ChatPaneRenderState::default();
    draw(&mut chat, &mut pane, 1);
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    let busy = draw(&mut chat, &mut pane, 2);
    assert!(row_has(&busy, "esc to interrupt"));

    chat.agent_busy = false;
    let ending = draw(&mut chat, &mut pane, 3);
    assert!(
        row_has(&ending, "esc to interrupt"),
        "it lingers as it fades"
    );
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    let ended = draw(&mut chat, &mut pane, 4);
    assert!(!row_has(&ended, "esc to interrupt"));
    assert_eq!(ended, settled(&mut chat));
}

/// The row of `buffer` that holds `needle`.
fn row_of(buffer: &Buffer, needle: &str) -> Option<u16> {
    (0..buffer.area.height).find(|&y| {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect::<String>()
            .contains(needle)
    })
}

#[test]
fn queued_messages_wait_between_the_busy_row_and_the_composer() {
    let mut chat = talking();
    chat.agent_busy = true;
    for message in ["run the tests", "then fix them"] {
        chat.input = message.into();
        chat.queue_input();
    }
    let shown = settled(&mut chat);
    let busy = row_of(&shown, "esc to interrupt").expect("the busy row");
    let first = row_of(&shown, "queued  run the tests").expect("the oldest");
    let newest = row_of(&shown, "queued  then fix them").expect("the newest");
    assert_eq!(
        (first, newest),
        (busy + 1, busy + 2),
        "in order, under the busy row"
    );
    assert!(row_has(&shown, "↑ edit"));
    // Below it only the transcript's bottom gutter, then the composer's
    // three rows.
    assert_eq!(newest, AREA.height - 5, "right above the composer");
}

/// T-521: a compaction can take minutes on a slow server; the window shows
/// that it runs, for how long, and the message that waits for it.
#[test]
fn a_compaction_shows_its_row_and_clock_and_the_message_it_holds() {
    let mut chat = talking();
    chat.begin_compacting(Some("and now the last step".into()));
    let shown = settled(&mut chat);
    let row = row_of(&shown, "Compacting the conversation…").expect("the compaction's row");
    assert!(row_has(&shown, "00:00"), "its clock");
    let held = row_of(&shown, "queued  and now the last step").expect("the held message");
    assert_eq!(held, row + 1);
    assert_eq!(held, AREA.height - 5, "right above the composer");
    assert!(!row_has(&shown, "↑ edit"));
    assert!(!row_has(&shown, "esc to interrupt"), "Esc stops a turn");

    chat.end_compacting();
    let ended = settled(&mut chat);
    assert!(!row_has(&ended, "Compacting"));
    assert!(!row_has(&ended, "queued"));
}

#[test]
fn the_queued_strip_fades_in_and_out() {
    let mut chat = talking();
    chat.agent_busy = true;
    let mut pane = ChatPaneRenderState::default();
    draw(&mut chat, &mut pane, 1);
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    chat.input = "later".into();
    chat.queue_input();
    let opening = draw(&mut chat, &mut pane, 2);
    assert!(pane.fades.queue.is_running(), "a new strip fades in");
    assert_ne!(opening, settled(&mut chat));
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 3), settled(&mut chat));

    chat.take_next_queued();
    draw(&mut chat, &mut pane, 4);
    assert!(pane.fades.queue.is_running(), "the sent message fades out");
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    let gone = draw(&mut chat, &mut pane, 5);
    assert!(!row_has(&gone, "queued"));
    assert_eq!(gone, settled(&mut chat));
}

#[test]
fn the_latest_button_fades_in_as_the_transcript_leaves_its_end_and_out_on_return() {
    let mut chat = talking();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: (0..40)
            .map(|row| format!("- row {row}"))
            .collect::<Vec<_>>()
            .join("\n"),
        action: None,
    });
    let mut pane = ChatPaneRenderState::default();
    draw(&mut chat, &mut pane, 1);
    chat.page_up();
    let opening = draw(&mut chat, &mut pane, 2);
    assert!(pane.fades.jump.is_running(), "it fades in");
    assert!(!row_has(&opening, "↓ latest"), "not at once");
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    let shown = draw(&mut chat, &mut pane, 3);
    assert!(row_has(&shown, "↓ latest"));
    assert_eq!(shown, settled(&mut chat));

    chat.jump_to_latest();
    draw(&mut chat, &mut pane, 4);
    assert!(pane.fades.jump.is_running(), "it fades out");
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    let gone = draw(&mut chat, &mut pane, 5);
    assert!(!row_has(&gone, "↓ latest"));
    assert_eq!(gone, settled(&mut chat));
}

#[test]
fn a_prompt_fades_out_but_leaves_its_opening_to_its_intro() {
    let mut chat = talking();
    let mut pane = ChatPaneRenderState::default();
    draw(&mut chat, &mut pane, 1);
    let (response_tx, _answer) = tokio::sync::oneshot::channel();
    chat.pending_confirmation = Some(crate::model::chat::PendingConfirmation {
        id: "c1".into(),
        details: "rm -r build".into(),
        name: "bash".into(),
        response_tx,
        selection: 0,
        ask_text: String::new(),
        ask_mode: false,
    });
    let asked = settled(&mut chat);
    assert_eq!(draw(&mut chat, &mut pane, 2), asked, "no second fade in");
    assert!(!pane.fades.prompt.is_running());

    chat.pending_confirmation = None;
    let answering = draw(&mut chat, &mut pane, 3);
    assert!(row_has(&answering, "Allow once"), "it lingers as it fades");
    assert!(pane.fades.prompt.is_running());
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 4), settled(&mut chat));
}

#[test]
fn a_closing_bar_fades_into_the_composer_that_returns() {
    let mut chat = talking();
    let mut pane = ChatPaneRenderState {
        transcript_mode: Some(crate::app::TranscriptMode::default()),
        ..Default::default()
    };
    let barred = draw(&mut chat, &mut pane, 1);
    assert!(row_has(&barred, "Transcript"));
    assert!(
        !pane.fades.bar.is_running(),
        "its intro fades it in, not a layer"
    );

    pane.transcript_mode = None;
    let closing = draw(&mut chat, &mut pane, 2);
    assert!(row_has(&closing, "Transcript"), "it lingers as it fades");
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    let composer = draw(&mut chat, &mut pane, 3);
    assert!(!row_has(&composer, "Transcript"));
    assert_eq!(composer, settled(&mut chat));
}

#[test]
fn a_toast_fades_in_and_out() {
    let mut chat = talking();
    let mut pane = ChatPaneRenderState::default();
    let quiet = draw(&mut chat, &mut pane, 1);
    chat.notify_error("disk full".to_string());
    assert_eq!(
        draw(&mut chat, &mut pane, 2),
        quiet,
        "it fades in from nothing"
    );
    run(&mut pane, LAYER_FADE_IN.as_millis() as u64);
    let shown = draw(&mut chat, &mut pane, 3);
    assert!(row_has(&shown, "disk full"));

    chat.notifications.clear();
    let leaving = draw(&mut chat, &mut pane, 4);
    assert!(row_has(&leaving, "disk full"), "it lingers as it fades");
    run(&mut pane, LAYER_FADE_OUT.as_millis() as u64);
    assert_eq!(draw(&mut chat, &mut pane, 5), quiet);
}

#[test]
fn a_row_that_arrives_fades_in_with_its_panel_and_settles() {
    let mut chat = talking();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "a new prompt".into(),
        action: None,
    });
    let entry = chat.entries.len() - 1;
    let full = settled(&mut chat);
    let (_, row) = find_row(&full, "a new prompt");
    let at = |ms: u64| {
        let mut motion = Motion::new(motion::ENTRY_ARRIVAL);
        motion.advance(Duration::ZERO);
        motion.advance(Duration::from_millis(ms));
        let mut pane = ChatPaneRenderState::default();
        pane.motion.arrivals.push((entry, motion));
        let mut chat = talking();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "a new prompt".into(),
            action: None,
        });
        draw(&mut chat, &mut pane, 0)
    };
    // The terminal reported its background: the panel blends in from it.
    crate::theme::set_backdrop(Some(ratatui::style::Color::Rgb(5, 5, 5)));
    let start = at(0);
    assert!(!row_has(&start, "a new prompt"), "it starts hidden");
    assert_ne!(start[(2, row)].bg, full[(2, row)].bg, "its panel too");
    let midway = at(60);
    assert_ne!(midway[(2, row)].bg, start[(2, row)].bg);
    assert_ne!(midway[(2, row)].bg, full[(2, row)].bg);
    assert_eq!(at(motion::ENTRY_ARRIVAL.as_millis() as u64), full);
    // It did not: the transparent cell gets no guessed colour, and the panel
    // takes its own at the midpoint.
    crate::theme::set_backdrop(None);
    assert_eq!(at(10)[(2, row)].bg, start[(2, row)].bg, "still transparent");
    assert_eq!(at(60)[(2, row)].bg, full[(2, row)].bg, "the panel's own");
    assert_eq!(at(motion::ENTRY_ARRIVAL.as_millis() as u64), full);
    let older = (0..row).find(|y| {
        (0..AREA.width)
            .map(|x| full[(x, *y)].symbol())
            .collect::<String>()
            .contains("second question")
    });
    let older = older.expect("an older row");
    assert_eq!(
        (0..AREA.width)
            .map(|x| start[(x, older)].clone())
            .collect::<Vec<_>>(),
        (0..AREA.width)
            .map(|x| full[(x, older)].clone())
            .collect::<Vec<_>>(),
        "older rows never fade"
    );
}

fn find_row(buffer: &Buffer, needle: &str) -> (u16, u16) {
    (0..buffer.area.height)
        .find_map(|y| {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            row.find(needle).map(|_| (0, y))
        })
        .expect("the row is drawn")
}
