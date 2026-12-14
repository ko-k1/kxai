//! The turn's motions on real frames: a call landing, the footer fading
//! in, a thought folding, the tab marks, and the approval prompt.

use std::time::Duration;

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect, style::Color};

use super::tests::{chat, draw_pane};
use super::*;
use crate::app::{ChatPaneRenderState, ChatWorkspaceRenderState, Motion, motion};
use crate::model::chat::{ChatEntry, ChatWorkspace, ToolActionState, TurnMark};

/// A motion of `length` that has run `ran` past its first frame.
fn ran(length: Duration, ran: Duration) -> Motion {
    let mut motion = Motion::new(length);
    motion.advance(Duration::ZERO);
    motion.advance(ran);
    motion
}

/// The colour the default theme fades from: it leaves the background to
/// the terminal, so the surface stands in.
fn under() -> Color {
    match theme().background {
        Color::Reset => theme().surface,
        background => background,
    }
}

fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

/// The first row holding `needle`, and the column it starts at.
fn find(buffer: &Buffer, needle: &str) -> Option<(u16, u16)> {
    (0..buffer.area.height).find_map(|y| {
        let cells: Vec<&str> = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        let row: String = cells.concat();
        let at = row.find(needle)?;
        let column = cells
            .iter()
            .scan(0, |bytes, cell| {
                let start = *bytes;
                *bytes += cell.len();
                Some(start)
            })
            .position(|start| start == at)?;
        Some((column as u16, y))
    })
}

fn call(succeeded: bool) -> ChatEntry {
    ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: "[read_file] {\n  \"path\": \"notes.md\"\n}".into(),
        action: Some(ToolActionState::Finished {
            duration: Some(Duration::from_secs(2)),
            succeeded,
            output: "three notes".into(),
            expanded: false,
        }),
    }
}

/// A finished `bash` call showing its output rows under its heading.
fn expanded_call(succeeded: bool) -> ChatEntry {
    ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: "[bash] {\n  \"command\": \"ls\"\n}".into(),
        action: Some(ToolActionState::Finished {
            duration: Some(Duration::from_secs(2)),
            succeeded,
            output: "alpha\nbeta\ngamma".into(),
            expanded: true,
        }),
    }
}

fn draw(chat: &mut ChatModel, pane: &mut ChatPaneRenderState) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    draw_pane(&mut terminal, chat, pane, Rect::new(0, 0, 80, 24))
}

#[test]
fn a_settled_call_lands_in_its_outcome_tint_and_its_mark_settles() {
    for (succeeded, mark, tint, color) in [
        (
            true,
            "✓",
            mix_colors(theme().diff_add_bg, theme().success, 30),
            theme().success,
        ),
        (
            false,
            "✗",
            mix_colors(theme().diff_remove_bg, theme().error, 30),
            theme().error,
        ),
    ] {
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries.push(expanded_call(succeeded));
        let mut at = |landing: Option<Motion>| {
            let mut pane = ChatPaneRenderState::default();
            if let Some(motion) = landing {
                pane.motion.land(0, succeeded);
                pane.motion.landings[0].motion = motion;
            }
            draw(&mut chat, &mut pane)
        };

        let start = at(Some(ran(motion::CALL_LANDING, Duration::ZERO)));
        let (x, y) = find(&start, mark).expect("the heading's mark");
        assert_eq!(start[(70, y)].bg, tint, "the row lands in the tint");
        assert_eq!(start[(x, y)].fg, theme().text, "the mark lands bright");
        let (_, output) = find(&start, "beta").expect("the call's output");
        assert!(output > y);
        assert_ne!(start[(70, output)].bg, tint, "only the heading row");

        let middle = at(Some(ran(motion::CALL_LANDING, Duration::from_millis(150))));
        assert!(
            ![tint, Color::Reset].contains(&middle[(70, y)].bg),
            "settling: {:?}",
            middle[(70, y)].bg
        );
        assert!(![theme().text, color].contains(&middle[(x, y)].fg));

        let end = at(None);
        assert_eq!(end[(70, y)].bg, Color::Reset, "settled to none");
        assert_eq!(end[(x, y)].fg, color, "the mark in its own colour");
    }
}

#[test]
fn the_footer_of_an_ended_turn_fades_in_where_it_closed() {
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "All three are still open.".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::ResponseFooter,
        text: crate::model::chat::format_turn_footer("Auto", "stub", "4s", None),
        action: None,
    });
    let mut at = |settle: Option<Motion>| {
        let mut pane = ChatPaneRenderState::default();
        pane.motion.turn_settle = settle.map(|motion| (1, motion));
        draw(&mut chat, &mut pane)
    };
    let end = at(None);
    let (x, y) = find(&end, "stub").expect("the footer");
    let settled = end[(x, y)].fg;
    assert_ne!(settled, under());

    let start = at(Some(ran(motion::TURN_SETTLE, Duration::ZERO)));
    assert_eq!(start[(x, y)].fg, under(), "hidden as the turn ends");
    let (answer_x, answer_y) = find(&start, "open").expect("the answer");
    assert_eq!(
        start[(answer_x, answer_y)].fg,
        end[(answer_x, answer_y)].fg,
        "only the footer fades"
    );
    let middle = at(Some(ran(motion::TURN_SETTLE, Duration::from_millis(100))));
    assert!(![under(), settled].contains(&middle[(x, y)].fg));
}

#[test]
fn a_folding_thought_lets_the_rows_below_rise_instead_of_jumping() {
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Thought {
            duration: Some(Duration::from_secs(1)),
            expanded: false,
        },
        text: "checking the notes".into(),
        action: None,
    });
    chat.entries.push(call(true));
    let body: Vec<_> = (0..6)
        .map(|row| ratatui::text::Line::from(format!("│  reasoning {row}")))
        .collect();
    let mut at = |fold: Option<Motion>| {
        let mut pane = ChatPaneRenderState::default();
        pane.motion.thought_fold = fold.map(|motion| motion::ThoughtFold {
            entry: 0,
            rows: body.clone(),
            motion,
        });
        draw(&mut chat, &mut pane)
    };
    let call_row = |buffer: &Buffer| find(buffer, "Read").expect("the call").1;

    let end = at(None);
    let heading = find(&end, "Thought").expect("the heading").1;
    assert_eq!(
        call_row(&end),
        heading + 2,
        "folded: a blank, then the call"
    );
    assert!(find(&end, "reasoning").is_none());

    let start = at(Some(ran(motion::THOUGHT_FOLD, Duration::ZERO)));
    assert_eq!(call_row(&start), heading + 8, "the whole body still there");
    let first = find(&start, "reasoning 0").expect("the body's first row").1;
    assert_eq!(first, heading + 1, "right under the heading");

    let mut rows = vec![call_row(&start)];
    for ms in [40, 80, 120, 160, 200] {
        let frame = at(Some(ran(motion::THOUGHT_FOLD, Duration::from_millis(ms))));
        rows.push(call_row(&frame));
    }
    rows.push(call_row(&end));
    assert!(
        rows.windows(2).all(|pair| pair[1] <= pair[0]),
        "the call only rises: {rows:?}"
    );
    assert!(
        rows[1..rows.len() - 1]
            .iter()
            .any(|row| (heading + 3..heading + 8).contains(row)),
        "it passes through rows between: {rows:?}"
    );

    let middle = at(Some(ran(motion::THOUGHT_FOLD, Duration::from_millis(60))));
    let (x, y) = find(&middle, "reasoning 0").expect("still shown");
    let (_, start_y) = find(&start, "reasoning 0").unwrap();
    assert_eq!(y, start_y);
    assert_ne!(
        middle[(x, y)].fg,
        start[(x, y)].fg,
        "the body fades as it folds"
    );
}

/// At the end of a long transcript the view follows the newest row: the
/// rows a fold still shows count in the layout, so the call under it stays
/// in the transcript and rises as the fold ends.
#[test]
fn a_fold_at_the_end_of_a_long_transcript_keeps_the_newest_row_in_view() {
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: (0..40)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n\n"),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Thought {
            duration: Some(Duration::from_secs(1)),
            expanded: false,
        },
        text: "checking the notes".into(),
        action: None,
    });
    chat.entries.push(call(true));
    chat.auto_scroll = true;
    let body: Vec<_> = (0..6)
        .map(|row| ratatui::text::Line::from(format!("│  reasoning {row}")))
        .collect();
    for ms in [0, 100, 200] {
        let mut pane = ChatPaneRenderState::default();
        pane.motion.thought_fold = Some(motion::ThoughtFold {
            entry: 1,
            rows: body.clone(),
            motion: ran(motion::THOUGHT_FOLD, Duration::from_millis(ms)),
        });
        let buffer = draw(&mut chat, &mut pane);
        let (_, call_row) = find(&buffer, "Read").expect("the call");
        assert_eq!(
            call_row as usize + 1,
            chat.viewport_rows,
            "the newest row ends the transcript at {ms} ms"
        );
    }
}

#[test]
fn motions_for_an_entry_that_changed_under_them_are_dropped() {
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "no call here".into(),
        action: None,
    });
    let mut pane = ChatPaneRenderState::default();
    pane.motion.land(0, true);
    pane.motion.turn_settle = Some((0, Motion::new(motion::TURN_SETTLE)));
    pane.motion.thought_fold = Some(motion::ThoughtFold {
        entry: 0,
        rows: vec![ratatui::text::Line::from("stale")],
        motion: Motion::new(motion::THOUGHT_FOLD),
    });
    let buffer = draw(&mut chat, &mut pane);
    assert!(pane.motion.landings.is_empty());
    assert!(pane.motion.turn_settle.is_none());
    assert!(pane.motion.thought_fold.is_none());
    assert!(find(&buffer, "stale").is_none());
}

fn tab_bar(
    workspace: &ChatWorkspace,
    panes: &std::collections::HashMap<crate::model::chat::ChatTabId, ChatPaneRenderState>,
    phase: f64,
) -> Buffer {
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut workspace_render = ChatWorkspaceRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 80, 1),
                workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion {
                    phase,
                    panes: Some(panes),
                },
            );
        })
        .unwrap()
        .buffer
        .clone()
}

#[test]
fn a_tab_whose_turn_ended_out_of_sight_shows_its_mark_until_shown() {
    let mut workspace = ChatWorkspace::new(chat());
    let shown = workspace.focused_tab_id();
    let mut done = chat();
    done.unseen_turn = Some(TurnMark::Completed);
    let mut failed = chat();
    failed.unseen_turn = Some(TurnMark::Failed);
    let done_tab = workspace.add_tab(Some(uuid::Uuid::now_v7()), done);
    let failed_tab = workspace.add_tab(Some(uuid::Uuid::now_v7()), failed);
    workspace.tab_mut(shown).unwrap().chat.unseen_turn = Some(TurnMark::Completed);
    let mut panes = std::collections::HashMap::new();

    let buffer = tab_bar(&workspace, &panes, 0.0);
    let marks: Vec<_> = (0..80)
        .filter(|&x| buffer[(x, 0)].symbol() == "●")
        .collect();
    assert_eq!(marks.len(), 2, "{}", row_text(&buffer, 0));
    assert_eq!(buffer[(marks[0], 0)].fg, theme().success);
    assert_eq!(buffer[(marks[1], 0)].fg, theme().error);
    assert!(
        buffer[(marks[0], 0)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );

    panes.entry(done_tab).or_default().motion.mark_pop =
        Some(ran(motion::MARK_POP, Duration::ZERO));
    let popping = tab_bar(&workspace, &panes, 0.0);
    assert_eq!(popping[(marks[0], 0)].fg, theme().text, "lands bright");
    assert_eq!(
        popping[(marks[1], 0)].fg,
        theme().error,
        "the other is still"
    );

    assert!(workspace.focus_tab(failed_tab));
    let buffer = tab_bar(&workspace, &panes, 0.0);
    assert!(
        (0..80)
            .filter(|&x| buffer[(x, 0)].symbol() == "●")
            .all(|x| buffer[(x, 0)].fg != theme().error),
        "the tab on screen shows no mark: {}",
        row_text(&buffer, 0)
    );
}

#[test]
fn the_approval_mark_breathes_instead_of_blinking() {
    let mut confirm = chat();
    confirm.agent_busy = true;
    let (response_tx, _answer) = tokio::sync::oneshot::channel();
    confirm.pending_confirmation = Some(crate::model::chat::PendingConfirmation {
        id: "c1".into(),
        details: "rm -r build".into(),
        name: "bash".into(),
        response_tx,
        selection: 0,
        ask_text: String::new(),
        ask_mode: false,
    });
    let mut workspace = ChatWorkspace::new(chat());
    workspace.add_tab(Some(uuid::Uuid::now_v7()), confirm);
    let panes = std::collections::HashMap::new();
    let colour = |phase: f64| {
        let buffer = tab_bar(&workspace, &panes, phase);
        let x = (0..80)
            .find(|&x| buffer[(x, 0)].symbol() == "?")
            .expect("the mark");
        let cell = &buffer[(x, 0)];
        assert!(!cell.modifier.contains(ratatui::style::Modifier::SLOW_BLINK));
        cell.fg
    };
    let breathed_in = colour(0.0);
    let breathed_out = colour(std::f64::consts::PI);
    assert_eq!(breathed_in, theme().warn);
    assert_ne!(breathed_out, theme().warn, "fainter halfway through");
    assert_ne!(breathed_out, theme().surface, "never gone");
    assert_eq!(colour(std::f64::consts::TAU), theme().warn, "and back");
}

fn prompt_pane(selection: usize, motion: PromptMotion) -> Buffer {
    let mut chat = chat();
    let (response_tx, _answer) = tokio::sync::oneshot::channel();
    chat.pending_confirmation = Some(crate::model::chat::PendingConfirmation {
        id: "c1".into(),
        details: "rm -r build".into(),
        name: "bash".into(),
        response_tx,
        selection,
        ask_text: String::new(),
        ask_mode: false,
    });
    let mut terminal = Terminal::new(TestBackend::new(80, 9)).unwrap();
    terminal
        .draw(|frame| render_confirmation_pane(frame, &chat, frame.area(), motion))
        .unwrap()
        .buffer
        .clone()
}

/// WCAG contrast of two RGB colours.
fn contrast(a: Color, b: Color) -> f64 {
    let luminance = |color: Color| {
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
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn the_chosen_answer_sits_on_a_soft_tint_not_an_accent_fill() {
    let buffer = prompt_pane(1, PromptMotion::default());
    let (x, y) = find(&buffer, "This session").expect("the chosen button");
    let tint = super::overlays::chosen_tint(under());
    let chosen = &buffer[(x, y)];
    assert_eq!(chosen.bg, tint);
    assert_ne!(chosen.bg, theme().accent, "never the solid accent");
    assert!(
        contrast(tint, under()) <= 1.5,
        "{}",
        contrast(tint, under())
    );
    assert_eq!(chosen.fg, theme().accent);
    assert!(chosen.modifier.contains(ratatui::style::Modifier::BOLD));

    let (other, _) = find(&buffer, "Allow once").expect("another button");
    assert_eq!(buffer[(other, y)].bg, theme().background);
    assert_eq!(buffer[(other, y)].fg, theme().text);
}

#[test]
fn the_choice_slides_from_the_button_it_left() {
    let tint = super::overlays::chosen_tint(under());
    let bg = |buffer: &Buffer, label: &str| {
        let (x, y) = find(buffer, label).expect(label);
        buffer[(x, y)].bg
    };
    let slide = |ms| {
        prompt_pane(
            1,
            PromptMotion {
                slide: Some((0, ran(motion::CHOICE_SLIDE, Duration::from_millis(ms)))),
                ..PromptMotion::default()
            },
        )
    };

    let start = slide(0);
    assert_eq!(
        bg(&start, "Allow once"),
        tint,
        "still on the button it left"
    );
    assert_eq!(
        bg(&start, "This session"),
        theme().background,
        "not there yet"
    );

    let middle = slide(40);
    for label in ["Allow once", "This session"] {
        let colour = bg(&middle, label);
        assert!(![tint, under(), Color::Reset].contains(&colour), "{label}");
    }
    assert_eq!(bg(&middle, "Deny"), theme().background, "others untouched");

    let end = prompt_pane(1, PromptMotion::default());
    assert_eq!(bg(&end, "Allow once"), theme().background);
    assert_eq!(bg(&end, "This session"), tint);
}

#[test]
fn an_opening_prompt_fades_in_and_sweeps_its_title_once() {
    let intro = |ms| {
        prompt_pane(
            0,
            PromptMotion {
                intro: Some(ran(motion::PROMPT_INTRO, Duration::from_millis(ms))),
                ..PromptMotion::default()
            },
        )
    };
    let title = |buffer: &Buffer| {
        let (x, y) = find(buffer, "Destructive").expect("the title");
        (x..x + 11).map(|x| buffer[(x, y)].fg).collect::<Vec<_>>()
    };

    let start = intro(0);
    assert_eq!(start[(0, 0)].fg, under(), "the frame starts hidden");
    let (x, y) = find(&start, "rm -r build").expect("the command");
    assert_eq!(start[(x, y)].fg, under(), "and its text");
    assert!(title(&start).iter().all(|fg| *fg == theme().warn));

    let sweeping = intro(60);
    assert!(
        title(&sweeping).iter().any(|fg| *fg != theme().warn),
        "the shimmer is on the title"
    );
    let middle = intro(200);
    assert_eq!(middle[(0, 0)].fg, theme().warn, "faded in within a third");

    let settled = prompt_pane(0, PromptMotion::default());
    assert_eq!(settled[(0, 0)].fg, theme().warn);
    assert!(title(&settled).iter().all(|fg| *fg == theme().warn));
}
