use super::entry_cache::{
    RenderKeyHasher, TOOL_RUN_INDENT, entry_agents, entry_render_inputs, render_cache_key,
    render_entry,
};
use super::*;
use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};
use async_trait::async_trait;
use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
use koteli_core::tool::{ChatMessage, ToolDef};
use std::hash::Hasher;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::app::{ChatEntryRenderCache, ChatWorkspaceRenderState};
use crate::model::chat::{AgentType, ChatEntry, ChatWorkspace, ToolActionState};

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

pub(super) fn chat() -> ChatModel {
    ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
}

fn row_texts(rows: &[Line<'static>]) -> Vec<String> {
    rows.iter()
        .map(|row| row.spans.iter().map(|span| span.content.as_ref()).collect())
        .collect()
}

#[test]
fn a_line_that_fits_wraps_to_itself() {
    let red = Style::default().fg(ratatui::style::Color::Red);
    let line = Line::from(vec![Span::styled("ab ", red), Span::raw("日本")]);

    for rows in [wrap_line(&line, 7), wrap_line_raw(&line, 7)] {
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].spans, line.spans,
            "spans and styles are kept as they are"
        );
    }
}

#[test]
fn a_line_with_a_newline_splits_even_when_it_fits() {
    let line = Line::from(vec![Span::raw("ab\ncd"), Span::raw("\r\nef\n")]);

    assert_eq!(
        row_texts(&wrap_line_raw(&line, 40)),
        ["ab", "cd\r", "ef", ""]
    );
    assert_eq!(
        row_texts(&wrap_line(&Line::from("one two three"), 7)),
        ["one ", "two ", "three"]
    );
    assert_eq!(
        row_texts(&wrap_line(&Line::from("日本語"), 4)),
        ["日本", "語"]
    );
}

fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
    ChatEntry {
        kind,
        text: text.into(),
        action: None,
    }
}

fn session_info(id: Uuid, title: &str) -> crate::app::SessionListItem {
    let now = chrono::Utc::now();
    crate::app::SessionListItem {
        id,
        title: title.to_string(),
        updated_at: now,
        token_usage: 0,
        message_count: 1,
        agent: "Ask".to_string(),
        model: "unit-model".to_string(),
        awaiting: None,
        running: false,
    }
}

fn terminal_text(
    terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
    width: u16,
    height: u16,
) -> String {
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        for x in 0..width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

#[test]
fn render_key_hasher_tells_close_inputs_apart() {
    let hash = |bytes: &[u8]| {
        let mut hasher = RenderKeyHasher::default();
        hasher.write(bytes);
        hasher.finish()
    };
    assert_eq!(hash(b"same text"), hash(b"same text"));
    assert_ne!(hash(b"ab"), hash(b"ab\0"), "zero padding is not a byte");
    assert_ne!(hash(b""), hash(b"\0"));
    // 78 bytes: two 32-byte lane blocks, one whole word, a 6-byte tail.
    let base = (0..78_u8).collect::<Vec<_>>();
    for index in 0..base.len() {
        let mut changed = base.clone();
        changed[index] ^= 1;
        assert_ne!(hash(&base), hash(&changed), "byte {index} changed");
    }
}

#[test]
fn render_cache_key_tracks_every_rendered_input() {
    use markdown::MarkdownRenderMode::{Final, Streaming};
    let key = |entry: &ChatEntry| render_cache_key(entry, Final, false);
    let finished = |output: &str, expanded: bool| ToolActionState::Finished {
        duration: Some(Duration::from_millis(5)),
        succeeded: true,
        output: output.into(),
        expanded,
    };
    let base = entry(ChatEntryKind::AssistantToken, "abcd");
    let mut tool = entry(ChatEntryKind::ToolCall, "bash");
    tool.action = Some(finished("out-1", false));
    let thought = |duration: Option<u64>, expanded: bool| ChatEntry {
        kind: ChatEntryKind::Thought {
            duration: duration.map(Duration::from_secs),
            expanded,
        },
        text: "abcd".into(),
        action: None,
    };

    assert_eq!(
        key(&base),
        key(&entry(ChatEntryKind::AssistantToken, "abcd"))
    );
    assert_ne!(
        key(&base),
        key(&entry(ChatEntryKind::AssistantToken, "abce")),
        "same length"
    );
    assert_ne!(key(&base), key(&entry(ChatEntryKind::UserMessage, "abcd")));
    assert_ne!(key(&base), render_cache_key(&base, Streaming, false));
    assert_ne!(key(&base), render_cache_key(&base, Final, true));
    assert_ne!(key(&thought(None, false)), key(&thought(Some(1), false)));
    assert_ne!(key(&thought(Some(1), false)), key(&thought(Some(2), false)));
    assert_ne!(key(&thought(Some(1), false)), key(&thought(Some(1), true)));
    let mut changed = entry(ChatEntryKind::ToolCall, "bash");
    changed.action = Some(finished("out-2", false));
    assert_ne!(key(&tool), key(&changed), "tool output");
    changed.action = Some(finished("out-1", true));
    assert_ne!(key(&tool), key(&changed), "expanded");
}

#[test]
fn render_cache_key_tracks_theme_changes() {
    let original = (active_theme_name(), theme());
    let entry = ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "cache key".into(),
        action: None,
    };
    let before = render_cache_key(&entry, markdown::MarkdownRenderMode::Final, false);

    set_theme_preview("cache-test", original.1);
    let after = render_cache_key(&entry, markdown::MarkdownRenderMode::Final, false);
    set_theme_preview(&original.0, original.1);

    assert_ne!(before, after);
}

#[test]
fn each_answer_takes_its_own_turns_agent() {
    let entries = [
        entry(ChatEntryKind::UserMessage, "first"),
        entry(ChatEntryKind::AssistantToken, "planned"),
        entry(ChatEntryKind::ResponseFooter, "Plan|mock|1s"),
        entry(ChatEntryKind::UserMessage, "second"),
        entry(ChatEntryKind::AssistantToken, "asking"),
    ];

    let agents = entry_agents(&entries, AgentType::Ask);

    assert_eq!(
        agents[1],
        AgentType::Plan,
        "a finished answer keeps the agent its footer names"
    );
    assert_eq!(
        agents[4],
        AgentType::Ask,
        "the answer still streaming has no footer and runs as the current agent"
    );
}

#[test]
fn an_answer_without_a_known_footer_agent_falls_back_to_the_current_agent() {
    let entries = [
        entry(ChatEntryKind::AssistantToken, "legacy answer"),
        entry(ChatEntryKind::ResponseFooter, "Custom|mock|1s"),
    ];

    let agents = entry_agents(&entries, AgentType::Refactor);

    assert_eq!(agents, [AgentType::Refactor, AgentType::Refactor]);
}

#[test]
fn a_drawn_answer_rail_takes_its_turns_agent_color() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = chat();
    chat.current_agent = AgentType::Ask;
    chat.entries = vec![
        entry(ChatEntryKind::UserMessage, "first"),
        entry(ChatEntryKind::AssistantToken, "planned answer"),
        entry(ChatEntryKind::ResponseFooter, "Plan|mock|1s"),
        entry(ChatEntryKind::UserMessage, "second"),
        entry(ChatEntryKind::AssistantToken, "asked answer"),
    ];
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 40)).unwrap();

    let buffer = draw_pane(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        Rect::new(0, 0, 60, 40),
    );

    // Only the transcript draws answer rails; the composer's bar uses
    // the current agent's colour too, so scanning the whole pane would let
    // it stand in for the streaming answer.
    let transcript = pane_render.transcript.area;
    let rails = |color| {
        (transcript.y..transcript.bottom())
            .filter(|&y| {
                (transcript.x..transcript.right()).any(|x| {
                    let cell = &buffer[(x, y)];
                    cell.symbol() == "│" && cell.fg == color
                })
            })
            .count()
    };
    assert!(
        rails(AgentType::Plan.color()) > 0,
        "the finished Plan answer keeps the Plan rail"
    );
    assert!(
        rails(AgentType::Ask.color()) > 0,
        "the streaming answer uses the Ask rail"
    );
}

#[test]
fn switching_agents_rekeys_a_streaming_answer() {
    let mut chat = chat();
    chat.current_agent = AgentType::Plan;
    chat.entries = vec![
        entry(ChatEntryKind::UserMessage, "question"),
        entry(ChatEntryKind::AssistantToken, "answer"),
    ];
    let plan_key = entry_render_inputs(&chat, 0.0)[1].key;

    chat.current_agent = AgentType::Ask;
    let ask_key = entry_render_inputs(&chat, 0.0)[1].key;

    assert_ne!(plan_key, ask_key);
}

#[test]
fn truncation_uses_display_width_and_preserves_emoji_graphemes() {
    assert_eq!(markdown::ellipsize("日本語abc", 5), "日本…");

    let family = "👨‍👩‍👧‍👦";
    let truncated = markdown::ellipsize(&format!("{family}abc"), 3);
    assert_eq!(truncated, format!("{family}…"));
    assert_eq!(markdown::str_display_width(&truncated), 3);
}

#[test]
fn scrollbar_thumb_reaches_both_track_ends() {
    // In half rows of a ten-row track, and at least a whole row long.
    let top = scrollbar_thumb_geometry(10, 90, 10, 0);
    let middle = scrollbar_thumb_geometry(10, 90, 10, 45);
    let bottom = scrollbar_thumb_geometry(10, 90, 10, 90);

    assert_eq!(top.len, 2);
    assert_eq!(top.top, 0);
    assert_eq!(middle.top, 9, "halfway through a row");
    assert_eq!(bottom.top + bottom.len, 20);
}

#[test]
fn busy_chat_scrollbar_stops_above_status_row() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.agent_busy = true;
    chat.entries = (0..30)
        .map(|index| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: format!("reply {index}"),
            action: None,
        })
        .collect();
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 60, 12),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();

    assert_eq!(pane_render.scrollbar_area, Rect::new(58, 0, 1, 7));
    assert_eq!(
        terminal.backend().buffer()[(58, 7)].symbol(),
        " ",
        "the status row must not be part of the scrollbar track"
    );
}

#[test]
fn full_width_lines_leave_a_blank_column_before_the_scrollbar() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries = (0..30)
        .map(|_| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "x".repeat(200),
            action: None,
        })
        .collect();
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

    let buffer = terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 60, 12),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap()
        .buffer
        .clone();

    assert_eq!(pane_render.scrollbar_area.x, 58);
    let rows = pane_render.scrollbar_area.height;
    assert_eq!(buffer[(56, 0)].symbol(), "x", "text runs to the gap");
    assert!(
        (0..rows).all(|y| buffer[(57, y)].symbol() == " "),
        "a blank column must separate the transcript from the scrollbar"
    );
}

#[test]
fn chat_transcript_draws_blank_gutter_instead_of_border() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries = vec![ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "reply".to_string(),
        action: None,
    }];
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();

    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 40, 12),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();

    let buffer = terminal.backend().buffer();
    // Transcript pane is rows 0..9; the 3-row input box sits below it.
    let text = terminal_text(&terminal, 40, 9);
    assert!(!text.contains("Chat"), "no title row: {text:?}");
    assert!(
        text.lines().next().is_some_and(|row| row.contains("reply")),
        "the transcript starts at the top row: {text:?}"
    );
    assert!(text.contains("reply"), "content still renders: {text:?}");
    for y in 0..9u16 {
        for x in [0, 39] {
            assert_eq!(buffer[(x, y)].symbol(), " ", "side gutter at ({x},{y})");
        }
    }
    for x in 0..40 {
        assert_eq!(buffer[(x, 8)].symbol(), " ", "bottom gutter at ({x},8)");
    }
    // The transcript draws its own `│` message markers in the content area, so
    // only the title row is scanned for a top frame edge.
    for x in 0..40 {
        let symbol = buffer[(x, 0)].symbol();
        assert!(
            !matches!(symbol, "┌" | "┐" | "─"),
            "no top frame glyph at ({x},0): {symbol:?}"
        );
    }
}

#[test]
fn chat_without_overflow_has_no_scrollbar_hit_area() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "short reply".into(),
        action: None,
    });
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 60, 12),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();

    assert_eq!(pane_render.scrollbar_area, Rect::default());
}

/// Answers whose estimate misses their real height: the paragraph's two
/// source lines render as one row.
fn misestimated_answers(count: usize) -> ChatModel {
    let mut chat = chat();
    chat.entries = (0..count)
        .map(|index| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: format!(
                "answer {index} begins\nand continues\n\n```rust\nfn f{index}() {{}}\n```\n"
            ),
            action: None,
        })
        .collect();
    chat.notifications.clear();
    chat
}

pub(super) fn draw_pane(
    terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>,
    chat: &mut ChatModel,
    pane_render: &mut ChatPaneRenderState,
    area: Rect,
) -> ratatui::buffer::Buffer {
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    // WHY: return the frame as rendered, the base the real `Terminal`
    // diffs against; `TestBackend` keeps stale symbols in cells hidden
    // under wide glyphs, which a diff against it never resends.
    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                chat,
                pane_render,
                ChatPaneRenderInput {
                    area,
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap()
        .buffer
        .clone()
}

/// Transcript rows on screen, without the scrollbar column.
fn transcript_rows(
    terminal: &ratatui::Terminal<ratatui::backend::TestBackend>,
    chat: &ChatModel,
    width: u16,
) -> Vec<String> {
    let buffer = terminal.backend().buffer();
    // The transcript starts at the pane's top row.
    (0..chat.viewport_rows as u16)
        .map(|y| {
            (0..width.saturating_sub(3))
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect()
}

#[test]
fn scrolling_up_into_estimated_answers_moves_the_view_by_the_scrolled_rows() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = misestimated_answers(30);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    let area = Rect::new(0, 0, 60, 20);
    draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
    assert!(
        pane_render.entry_caches[0].key.is_none(),
        "head starts estimated"
    );

    for _ in 0..100 {
        let before = transcript_rows(&terminal, &chat, 60);
        chat.scroll_up();
        draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        // At the top the view moves by what was left above it.
        if chat.scroll == 0 {
            break;
        }
        // `chat.scroll` itself may move by more: an estimated answer that
        // rendered above the view changed the rows before it.
        let after = transcript_rows(&terminal, &chat, 60);
        // WHY not the bottom row: the jump-to-latest button covers its end
        // while the view is scrolled back; it is compared a step later.
        assert_eq!(
            after[2..after.len() - 1],
            before[..before.len() - 3],
            "rows already on screen must shift by the two scrolled rows alone"
        );
    }
    assert_eq!(chat.scroll, 0);
    assert!(transcript_rows(&terminal, &chat, 60)[0].contains("answer 0"));
}

#[test]
fn an_answer_rendered_past_the_budget_finishes_highlighting_on_the_next_frame() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = misestimated_answers(1);
    chat.entries[0].text = "```rust\nfn pending_highlight_probe() {}\n```\n".into();
    let mut pane_render = ChatPaneRenderState::default();
    let input = entry_render_inputs(&chat, 0.0)[0];
    let mut cache = ChatEntryRenderCache::default();
    let expired = Instant::now() - Duration::from_secs(1);
    render_entry(&chat.entries[0], &mut cache, input, 57, 60, expired);
    assert!(cache.highlight_pending);
    pane_render.entry_caches.push(cache);

    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    draw_pane(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        Rect::new(0, 0, 60, 12),
    );

    let cache = &pane_render.entry_caches[0];
    assert!(!cache.highlight_pending);
    assert!(!pane_render.highlight_pending);
    let colors = cache
        .lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.bg == Some(theme().code_bg))
        .filter_map(|span| span.style.fg)
        .collect::<std::collections::HashSet<_>>();
    assert!(colors.len() > 1, "the code is highlighted now");
}

#[test]
fn a_resize_keeps_the_entry_at_the_top_of_the_view() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = misestimated_answers(30);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    draw_pane(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        Rect::new(0, 0, 80, 20),
    );
    chat.auto_scroll = false;
    chat.scroll = chat.max_scroll / 2;
    draw_pane(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        Rect::new(0, 0, 80, 20),
    );
    let top = transcript_rows(&terminal, &chat, 80)
        .into_iter()
        .find_map(|row| {
            row.split_whitespace()
                .skip_while(|word| *word != "answer")
                .nth(1)
                .map(str::to_string)
        })
        .expect("an answer heading in view");

    // Narrower: every entry above re-estimates at the new width.
    draw_pane(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        Rect::new(0, 0, 50, 20),
    );
    let rows = transcript_rows(&terminal, &chat, 50);
    assert!(
        rows.iter()
            .any(|row| row.contains(&format!("answer {top} "))),
        "answer {top} left the view: {rows:#?}"
    );
}

#[test]
fn scrolling_past_emoji_keeps_every_row_on_both_kinds_of_terminal() {
    use crate::runtime::terminal_model::{Replay, TerminalWidths};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let answer = |index: usize| {
        format!(
            "Palette {index} ▶️ entries:\n\n```toml\n[palette.entries]\nhelp = {{ name = \"Help\", icon = \"🔎\" }}\nclear = {{ name = \"Clear\", icon = \"⌫\" }}\necho  = {{ name = \"Echo\", icon = \"▶️\", category = \"Text\" }}\npwd   = {{ name = \"Dir\", icon = \"📁\" }}\nstep  = \"1️⃣ then #️⃣\"\n```\n\n- ▶️ run\n- ⚠️ warn\n\n| icon | key |\n|---|---|\n| ▶️ | echo |\n"
        )
    };
    let mut chat = chat();
    chat.notifications.clear();
    for index in 0..4 {
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: format!("show palette {index}"),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: answer(index),
            action: None,
        });
    }
    let (width, height) = (64, 18);
    let area = Rect::new(0, 0, width, height);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
        .map(|widths| (widths, Replay::new(area, widths)));
    let mut check = |frame: &ratatui::buffer::Buffer, step: &str| {
        for (widths, replay) in &mut replays {
            let shown = replay.draw(frame);
            assert_eq!(
                shown.rows(),
                shown.expected_rows(frame),
                "{widths:?} {step}"
            );
        }
    };

    let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
    check(&frame, "at the end");
    chat.auto_scroll = false;
    while chat.scroll > 0 {
        chat.scroll -= 1;
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, &format!("scrolled up to {}", chat.scroll));
    }
    while !chat.auto_scroll {
        chat.scroll += 3;
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, &format!("scrolled down to {}", chat.scroll));
    }
}

/// Frame times of the chat pane on a 450-entry, ~880 KB transcript at
/// 140x45, the size of the 2026-10-19 probe session. Compare a change
/// against its base commit:
/// `cargo test --release -p koteli --bin koteli render_probe -- --ignored --nocapture`.
#[test]
#[ignore = "timing probe; run by hand in release"]
fn render_probe() {
    use std::time::{Duration, Instant};

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn answer(index: usize) -> String {
        (0..7)
            .map(|section| {
                format!(
                    "## Part {index}.{section}\n\nThe **adapter** keeps `Vec<String>` buffers and links to [docs](https://example.com). {}\n\n- first point ▶️\n- second point with 日本語\n\n```rust\nfn handle_{index}(input: &[u8]) -> Result<usize, Error> {{\n    let parsed = parse(input)?;\n    Ok(parsed.len())\n}}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n\n",
                    "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(4)
                )
            })
            .collect()
    }
    fn percentile(samples: &mut [Duration], p: usize) -> Duration {
        samples.sort();
        samples[(samples.len() - 1) * p / 100]
    }

    crate::markdown::prewarm_highlighting();
    std::thread::sleep(Duration::from_millis(200));
    let mut chat = chat();
    chat.notifications.clear();
    for index in 0..225 {
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: format!("question {index}"),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: answer(index),
            action: None,
        });
    }
    let bytes: usize = chat.entries.iter().map(|entry| entry.text.len()).sum();
    let area = Rect::new(0, 0, 140, 45);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(140, 45)).unwrap();
    let mut timed = |chat: &mut ChatModel, pane: &mut ChatPaneRenderState, area: Rect| {
        let started = Instant::now();
        draw_pane(&mut terminal, chat, pane, area);
        started.elapsed()
    };

    let first = timed(&mut chat, &mut pane_render, area);
    let settle: Vec<Duration> = (0..10)
        .map(|_| timed(&mut chat, &mut pane_render, area))
        .collect();
    let mut warm: Vec<Duration> = (0..50)
        .map(|_| timed(&mut chat, &mut pane_render, area))
        .collect();

    // The whole transcript selected: every drawn row repaints its text.
    let end = |block: usize, offset: usize| crate::app::SelectionEnd {
        start: crate::render::Anchor { block, offset },
        end: crate::render::Anchor { block, offset },
    };
    let last = chat.entries.len() - 1;
    pane_render.selection = Some(crate::app::TranscriptSelection {
        anchor: end(0, 0),
        head: end(last, usize::MAX),
        dragging: false,
        extended: true,
        keys: [
            pane_render.entry_caches[0].key,
            pane_render.entry_caches[last].key,
        ],
    });
    let mut selected: Vec<Duration> = (0..50)
        .map(|_| timed(&mut chat, &mut pane_render, area))
        .collect();
    assert!(pane_render.selection.take().is_some(), "selection kept");

    chat.auto_scroll = false;
    let mut scroll = Vec::new();
    while chat.scroll >= 3 && scroll.len() < 300 {
        chat.scroll -= 3;
        scroll.push(timed(&mut chat, &mut pane_render, area));
    }

    let narrower = Rect::new(0, 0, 139, 45);
    let resize = timed(&mut chat, &mut pane_render, narrower);

    chat.auto_scroll = true;
    chat.agent_busy = true;
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: String::new(),
        action: None,
    });
    let streamed = answer(999);
    let mut stream = Vec::new();
    let mut end = 0;
    while end < streamed.len() {
        end = (end + 60).min(streamed.len());
        while !streamed.is_char_boundary(end) {
            end += 1;
        }
        if let Some(last) = chat.entries.last_mut() {
            last.text = streamed[..end].to_string();
        }
        stream.push(timed(&mut chat, &mut pane_render, narrower));
    }

    eprintln!(
        "render_probe entries={} bytes={bytes}\n  first draw {:?}, settle max {:?}\n  warm p50 {:?} p99 {:?}\n  selected p50 {:?} p99 {:?}\n  scroll n={} p50 {:?} max {:?}\n  resize {:?}\n  stream n={} p50 {:?} max {:?}",
        chat.entries.len(),
        first,
        settle.iter().max().copied().unwrap_or_default(),
        percentile(&mut warm, 50),
        percentile(&mut warm, 99),
        percentile(&mut selected, 50),
        percentile(&mut selected, 99),
        scroll.len(),
        percentile(&mut scroll, 50),
        scroll.iter().max().copied().unwrap_or_default(),
        resize,
        stream.len(),
        percentile(&mut stream, 50),
        stream.iter().max().copied().unwrap_or_default(),
    );
}

#[test]
fn a_long_transcript_renders_only_entries_near_the_viewport() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-lazy-transcript-{}", Uuid::now_v7()));
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.entries = (0..40)
        .map(|index| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: format!("reply {index}"),
            action: None,
        })
        .collect();
    // The "type a message" notice would overlay the transcript head.
    chat.notifications.clear();
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    draw(&mut terminal, &mut chat, &mut pane_render);

    // The tail is rendered; the head is only estimated, yet the scrollbar
    // spans every entry (one row each).
    let screen = terminal_text(&terminal, 60, 12);
    assert!(screen.contains("reply 39"), "{screen:?}");
    assert!(!screen.contains("older"), "{screen:?}");
    assert!(pane_render.entry_caches[0].key.is_none());
    assert!(pane_render.entry_caches[39].key.is_some());
    assert_eq!(chat.max_scroll, 40 - chat.viewport_rows);

    // Scrolling to the top renders the head.
    chat.auto_scroll = false;
    chat.scroll = 0;
    draw(&mut terminal, &mut chat, &mut pane_render);

    let screen = terminal_text(&terminal, 60, 12);
    assert!(screen.contains("reply 0"), "{screen:?}");
    assert!(pane_render.entry_caches[0].key.is_some());
    assert_eq!(chat.scroll, 0);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn restored_transcript_with_footers_shows_head_intact_at_the_top() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    // Mirrors a reopened session of repeated interrupted turns plus one
    // completed turn: prompts h/e/l/l/o with an interrupted marker after
    // each of the first four and a success marker at the end.
    let timestamp = chrono::Utc::now();
    let stored = ["h", "e", "l", "l", "o", "done"]
        .into_iter()
        .map(|content| crate::session::StoredMessage {
            timestamp,
            message: if content == "done" {
                ChatMessage::assistant(content)
            } else {
                ChatMessage::user(content)
            },
            agent: "Plan".into(),
            model: "qwen".into(),
            token_usage: 0,
        })
        .collect::<Vec<_>>();
    let footers = [
        (1, Some("interrupted".to_string())),
        (2, Some("interrupted".to_string())),
        (3, Some("interrupted".to_string())),
        (4, Some("interrupted".to_string())),
        (6, None),
    ]
    .into_iter()
    .map(
        |(after_message_count, status)| crate::session::StoredTurnFooter {
            after_message_count,
            agent: "Plan".into(),
            model: "qwen".into(),
            elapsed: "0s".into(),
            status,
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        },
    )
    .collect::<Vec<_>>();
    let mut chat = chat();
    chat.restore_session(stored, 0, None, None, footers, 0);
    // The "type a message" notice would overlay the transcript head.
    chat.notifications.clear();

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    // The restore follows the end.
    draw(&mut terminal, &mut chat, &mut pane_render);
    let first_screen = terminal_text(&terminal, 60, 12);
    assert!(first_screen.contains("done"));

    // Scrolling to the top shows the head prompts with every marker.
    chat.auto_scroll = false;
    chat.scroll = 0;
    draw(&mut terminal, &mut chat, &mut pane_render);
    let top_screen = terminal_text(&terminal, 60, 12);
    assert!(
        top_screen.contains("> h"),
        "head prompt renders: {top_screen:?}"
    );
    assert!(
        top_screen.contains("interrupted"),
        "head marker renders: {top_screen:?}"
    );
}

/// ADR-0024 Decision 7, drawn at 80x24: an explorer's steps show under its
/// running `agent` call, headed by its prompt, and fold into the call's one
/// row when it finishes.
#[test]
fn an_explorers_steps_show_under_its_call_and_fold_when_it_ends() {
    use koteli_core::chat::ChatEvent;
    use koteli_shared::id::TaskId;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let (width, height) = (80, 24);
    let mut chat = chat();
    chat.notifications.clear();
    let events = chat.test_events();
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut screen = |chat: &mut ChatModel| {
        draw_pane(
            &mut terminal,
            chat,
            &mut pane_render,
            Rect::new(0, 0, width, height),
        );
        let text = terminal_text(&terminal, width, height);
        println!("{text}");
        text.lines()
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
    };
    events
        .try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "agent".into(),
            args: serde_json::json!({"kind": "explore", "prompt": "where is the count kept?"}),
        })
        .unwrap();
    let steps = [
        "read_file src/count.rs",
        "grep_code Counter",
        "find_references Counter",
    ];
    for step in steps {
        events
            .try_send(ChatEvent::ToolProgress {
                task_id: TaskId::new(),
                text: step.into(),
                call_id: Some("call-1".into()),
            })
            .unwrap();
    }
    chat.poll_events();

    let running = screen(&mut chat);

    let heading = running
        .iter()
        .position(|row| row.contains("Exploring where is the count kept?"))
        .unwrap_or_else(|| panic!("no heading: {running:#?}"));
    // The body sits one blank row below its heading, as every call's does.
    assert_eq!(running[heading + 1], "", "{running:#?}");
    for (offset, step) in steps.iter().enumerate() {
        assert!(
            running[heading + 2 + offset].contains(&format!("… {step}")),
            "{step:?} is not under the call: {running:#?}"
        );
    }

    events
        .try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "The count is kept in src/count.rs.".into(),
        })
        .unwrap();
    chat.poll_events();

    let finished = screen(&mut chat);

    assert!(
        finished
            .iter()
            .any(|row| row.contains("✓ Explored where is the count kept?")),
        "{finished:#?}"
    );
    assert!(
        !finished
            .iter()
            .any(|row| row.contains("read_file src/count.rs")),
        "the steps fold into the call: {finished:#?}"
    );
}

#[test]
fn adjacent_tool_calls_sit_flush_set_apart_by_blank_rows() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    let finished = |millis, succeeded: bool, output: &str| ToolActionState::Finished {
        duration: Some(Duration::from_millis(millis)),
        succeeded,
        output: output.into(),
        expanded: false,
    };
    let call = |text: &str, action| ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: text.into(),
        action: Some(action),
    };
    chat.entries = vec![
        ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "fix the parser".into(),
            action: None,
        },
        ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: Some(Duration::from_secs(4)),
                expanded: false,
            },
            text: "Read the parser first.".into(),
            action: None,
        },
        call(
            "[read_file] {\"path\":\"src/parser.rs\"}",
            finished(12, true, "fn parse() {}\n"),
        ),
        call(
            "[read_file] {\"path\":\"src/lexer.rs\"}",
            finished(9, true, "fn lex() {}\n"),
        ),
        call(
            "[run_command] {\"command\":\"cargo test parser\"}",
            finished(2_300, false, ""),
        ),
        ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "The parser test fails.".into(),
            action: None,
        },
        call(
            "[run_command] {\"command\":\"cargo fmt\"}",
            finished(400, true, ""),
        ),
    ];
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(70, 20)).unwrap();
    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 70, 20),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();
    let rows: Vec<String> = terminal_text(&terminal, 70, 20)
        .lines()
        .map(|row| row.trim_end().to_string())
        .collect();
    let row_of = |needle: &str| {
        rows.iter()
            .position(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} not in {rows:#?}"))
    };

    let thought = row_of("Thought");
    let first = row_of("Read src/parser.rs");
    let answer = row_of("The parser test fails.");
    let lone = row_of("Ran cargo fmt");
    // One blank row between unlike entries, none inside the run.
    assert_eq!(rows[thought - 1], "", "{rows:#?}");
    assert_eq!(first, thought + 2, "{rows:#?}");
    assert_eq!(rows[first - 1], "", "{rows:#?}");
    assert_eq!(answer, first + 4, "{rows:#?}");
    assert_eq!(lone, answer + 2, "{rows:#?}");
    // Calls in a run sit flush and one column in from a lone call.
    // Only spaces precede the icon, so its byte offset is its column.
    let column = |row: &str, icon: &str| row.find(icon);
    let lone_column = column(&rows[lone], "✓ Ran cargo fmt").expect("lone call");
    for (row, icon) in [
        (first, "✓ Read"),
        (first + 1, "✓ Read"),
        (first + 2, "✗ Ran"),
    ] {
        assert_eq!(
            column(&rows[row], icon),
            Some(lone_column + TOOL_RUN_INDENT),
            "{rows:#?}"
        );
    }
    assert_eq!(column(&rows[thought], "▶"), Some(lone_column), "{rows:#?}");
    // Instant calls drop their `0s`; a slower one keeps its time.
    assert!(!rows[first].contains("0s"), "{rows:#?}");
    assert!(!rows[lone].contains("0s"), "{rows:#?}");
    assert!(rows[first + 2].contains("· 2s"), "{rows:#?}");
    // The heading below a blank lead row is still the toggle target.
    let toggle_rows: Vec<u16> = pane_render
        .detail_toggle_areas
        .iter()
        .map(|area| area.area.y)
        .collect();
    assert!(toggle_rows.contains(&(first as u16)), "{toggle_rows:?}");
    assert!(toggle_rows.contains(&(thought as u16)), "{toggle_rows:?}");
}

#[test]
fn running_tool_headings_keep_line_metadata_aligned() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = chat();
    chat.notifications.clear();
    let narrow = "[run_command] {\"command\":\"a very long command line that wraps the heading across rows\"}";
    chat.entries = vec![
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: narrow.into(),
            action: Some(ToolActionState::Running {
                id: "run".into(),
                started_at: Instant::now() - Duration::from_secs(3),
                animation: ThinkingAnimation::new(ThinkingPattern::Spinner),
                output: String::new(),
                total_lines: 0,
                expanded: false,
                interactive: false,
                waited: std::time::Duration::ZERO,
                waiting_since: None,
            }),
        },
        ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "after".into(),
            action: None,
        },
    ];
    let mut pane_render = ChatPaneRenderState::default();
    for width in [100, 40, 100, 30] {
        let area = Rect::new(0, 0, width, 20);
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
        for _ in 0..3 {
            draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
            for cache in &pane_render.entry_caches {
                assert_eq!(cache.meta.len(), cache.lines.len(), "width {width}");
            }
        }
    }
}

#[test]
fn transcript_refreshes_animated_generic_and_write_file_actions() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-action-row-{}", Uuid::now_v7()));
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    let running = |id: &str, seconds| ToolActionState::Running {
        id: id.into(),
        started_at: Instant::now() - Duration::from_secs(seconds),
        animation: ThinkingAnimation::new(ThinkingPattern::Spinner),
        output: String::new(),
        total_lines: 0,
        expanded: false,
        interactive: false,
        waited: std::time::Duration::ZERO,
        waiting_since: None,
    };
    let write_args = serde_json::json!({
        "path": "src/action.rs",
        "old_content": "fn main() {}\n",
        "content": "fn main() {}\n"
    });
    chat.entries = vec![
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: "[run_command] {\"command\":\"ls\"}".into(),
            action: Some(running("generic", 3)),
        },
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: format!("[write_file] {write_args}"),
            action: Some(running("write", 4)),
        },
    ];
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 100, 24),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();
    let first = terminal_text(&terminal, 100, 24);
    assert!(first.contains("⠋ Running ls · 3s"));
    // The duration stays with the title; the `+1` status sits at the right.
    assert!(first.contains("⠋ Writing src/action.rs · 4s"));
    // (A notice covers the frame's right side, so read the heading.)
    let write_heading: String = pane_render.entry_caches[1].lines[0]
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        write_heading.trim_end().ends_with("+1"),
        "{write_heading:?}"
    );
    assert!(
        pane_render
            .entry_caches
            .iter()
            .all(|cache| cache.key.is_some())
    );
    let first_heading = pane_render.entry_caches[0].lines[0].clone();
    let write_cache = &pane_render.entry_caches[1];
    let heading_lines = write_cache
        .tool_heading
        .as_ref()
        .expect("running write action should cache its heading")
        .line_count;
    let write_body = write_cache.lines[heading_lines..].to_vec();

    chat.advance_thinking(Duration::from_millis(100));
    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 100, 24),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();
    let animated = terminal_text(&terminal, 100, 24);
    assert!(animated.contains("⠙ Running ls · 3s"));
    assert_ne!(pane_render.entry_caches[0].lines[0], first_heading);
    let write_cache = &pane_render.entry_caches[1];
    let heading_lines = write_cache
        .tool_heading
        .as_ref()
        .expect("running write action should retain its heading cache")
        .line_count;
    assert_eq!(&write_cache.lines[heading_lines..], write_body);

    chat.entries[0].action = Some(ToolActionState::Finished {
        duration: Some(Duration::from_secs(3)),
        succeeded: true,
        output: String::new(),
        expanded: false,
    });
    chat.entries[1].action = Some(ToolActionState::Finished {
        duration: Some(Duration::from_secs(4)),
        succeeded: false,
        output: String::new(),
        expanded: false,
    });
    terminal
        .draw(|frame| {
            draw_chat_pane(
                frame,
                &mut chat,
                &mut pane_render,
                ChatPaneRenderInput {
                    area: Rect::new(0, 0, 100, 24),
                    thinking_wave_phase: 0.0,
                    sessions: &catalog,
                    agents: &[],
                    composer_focused: true,
                    is_focused: true,
                    setup_hint: None,
                    frame: 0,
                },
            );
        })
        .unwrap();
    let finished = terminal_text(&terminal, 100, 24);
    assert!(finished.contains("✓ Ran ls · 3s"));
    assert!(finished.contains("✗ Wrote src/action.rs · 4s"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn tool_detail_hit_area_tracks_scroll_and_preserves_its_viewport_row() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-tool-toggle-{}", Uuid::now_v7()));
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: r#"[bash] {"command":"ls"}"#.into(),
        action: Some(ToolActionState::Finished {
            duration: None,
            succeeded: true,
            output: (1..=12)
                .map(|line| format!("src/file_{line}.rs"))
                .collect::<Vec<_>>()
                .join("\n"),
            expanded: false,
        }),
    });
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    draw(&mut terminal, &mut chat, &mut pane_render);
    let hit_y = pane_render.detail_toggle_areas[0].area.y;
    let old_scroll = chat.scroll;
    chat.auto_scroll = false;
    assert!(chat.toggle_details(0));
    pane_render.pending_detail_viewport_adjustment = Some(0);
    draw(&mut terminal, &mut chat, &mut pane_render);

    assert_eq!(pane_render.detail_toggle_areas[0].area.y, hit_y);
    assert_eq!(chat.scroll, old_scroll);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn hovering_a_toggle_row_highlights_it() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Position;
    use ratatui::style::Modifier;

    let root = std::env::temp_dir().join(format!("koteli-toggle-hover-{}", Uuid::now_v7()));
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    // The welcome notice would cover the transcript's top row.
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: r#"[search_files] {"pattern":"**/*.rs"}"#.into(),
        action: Some(ToolActionState::Finished {
            duration: None,
            succeeded: true,
            output: "src/lib.rs\nsrc/main.rs".into(),
            expanded: false,
        }),
    });
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    draw(&mut terminal, &mut chat, &mut pane_render);
    let hit = pane_render.detail_toggle_areas[0].area;
    // The dim status at the row's right end brightens toward the text
    // color; no cell's background changes.
    let last_char = |terminal: &Terminal<TestBackend>| {
        let buffer = terminal.backend().buffer();
        (hit.x..hit.x + hit.width)
            .rev()
            .map(|x| buffer[(x, hit.y)].clone())
            .find(|cell| !cell.symbol().trim().is_empty())
            .unwrap()
    };
    let resting = last_char(&terminal);
    assert_eq!(resting.fg, theme().muted, "the status rests dim");
    let highlighted = |terminal: &Terminal<TestBackend>, _y: u16| {
        let cell = last_char(terminal);
        assert_eq!(cell.bg, resting.bg, "the background stays");
        cell.fg == mix_colors(theme().muted, theme().text, 50)
    };
    assert!(
        !highlighted(&terminal, hit.y),
        "resting row is not highlighted"
    );

    pane_render.hovered_position = Some(Position::new(hit.x + 2, hit.y));
    draw(&mut terminal, &mut chat, &mut pane_render);
    assert!(
        highlighted(&terminal, hit.y),
        "a hovered row's dim text brightens"
    );
    assert!(
        !terminal.backend().buffer()[(hit.x, hit.y)]
            .modifier
            .contains(Modifier::UNDERLINED),
        "and not underlined"
    );

    pane_render.hovered_position = Some(Position::new(hit.x + 2, hit.y + 1));
    draw(&mut terminal, &mut chat, &mut pane_render);
    assert!(
        !highlighted(&terminal, hit.y),
        "hovering another row clears the highlight"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn thought_renders_collapsed_and_expands_in_place() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-thought-toggle-{}", Uuid::now_v7()));
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Thought {
            duration: Some(Duration::from_secs(3)),
            expanded: false,
        },
        text: "**Inspecting repository**\n\n- first\n- second".into(),
        action: None,
    });
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    draw(&mut terminal, &mut chat, &mut pane_render);
    let collapsed = terminal_text(&terminal, 60, 12);
    assert!(collapsed.contains("▶  Thought · 3s"), "{collapsed}");
    assert_eq!(pane_render.entry_caches[0].lines.len(), 1);
    let hit_y = pane_render.detail_toggle_areas[0].area.y;
    let old_scroll = chat.scroll;
    chat.auto_scroll = false;

    assert!(chat.toggle_details(0));
    pane_render.pending_detail_viewport_adjustment = Some(0);
    draw(&mut terminal, &mut chat, &mut pane_render);

    let expanded = terminal_text(&terminal, 60, 12);
    assert!(expanded.contains("▼  Thought · 3s"));
    assert!(expanded.contains("Inspecting repository"));
    assert!(expanded.contains("second"));
    assert_eq!(pane_render.detail_toggle_areas[0].area.y, hit_y);
    assert_eq!(chat.scroll, old_scroll);

    let hit = pane_render.detail_toggle_areas[0].area;
    let resting = terminal.backend().buffer()[(hit.x, hit.y)].clone();
    pane_render.hovered_position = Some(ratatui::layout::Position::new(hit.x + 2, hit.y));
    draw(&mut terminal, &mut chat, &mut pane_render);
    assert_eq!(
        terminal.backend().buffer()[(hit.x, hit.y)],
        resting,
        "a hovered thought heading is not highlighted"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn streaming_thought_reads_thinking_on_a_moving_wave_until_it_completes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    chat.agent_busy = true;
    chat.thought_started_at = Some(Instant::now() - Duration::from_secs(4));
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Thought {
            duration: None,
            expanded: true,
        },
        text: "Inspecting repository".into(),
        action: None,
    });
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState,
                phase: f64| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: phase,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    draw(&mut terminal, &mut chat, &mut pane_render, 0.0);
    let text = terminal_text(&terminal, 60, 12);
    assert!(text.contains("▼  Thinking · 4s"), "{text}");
    assert!(!text.contains("Thought"), "{text}");
    let hit = pane_render.detail_toggle_areas[0].area;
    let label_color = |terminal: &Terminal<TestBackend>| {
        terminal.backend().buffer()[(hit.x + 3, hit.y)].style().fg
    };
    let resting = label_color(&terminal);

    draw(
        &mut terminal,
        &mut chat,
        &mut pane_render,
        std::f64::consts::FRAC_PI_2,
    );
    assert_ne!(
        label_color(&terminal),
        resting,
        "the wave moves between frames"
    );

    chat.entries[0].kind = ChatEntryKind::Thought {
        duration: Some(Duration::from_secs(2)),
        expanded: false,
    };
    draw(&mut terminal, &mut chat, &mut pane_render, 0.0);
    let text = terminal_text(&terminal, 60, 12);
    assert!(text.contains("▶  Thought · 2s"), "{text}");
}

#[test]
fn new_session_page_only_shows_for_idle_blank_chat() {
    assert!(should_show_new_session_page_for_state(true, false, false));
    assert!(!should_show_new_session_page_for_state(false, false, false));
    assert!(!should_show_new_session_page_for_state(true, true, false));
    assert!(!should_show_new_session_page_for_state(true, false, true));
}

#[test]
fn tab_bar_tabs_omits_unsaved_tabs() {
    let saved_id = Uuid::now_v7();
    let mut workspace = ChatWorkspace::new(chat());
    let saved_tab_id = workspace.add_tab(Some(saved_id), chat());
    let blank_tab_id = workspace.add_and_focus_tab(None, chat());

    let visible = tab_bar_tab_ids(&workspace);

    assert_eq!(visible, vec![saved_tab_id]);
    assert_eq!(workspace.focused_tab_id(), blank_tab_id);
    assert!(should_show_new_session_page(
        &workspace.focused_tab().unwrap().chat
    ));
}

#[test]
fn tab_bar_renders_animated_and_confirmation_statuses() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-tab-status-{}", Uuid::now_v7()));
    let sessions: Vec<_> = (0..3).map(|_| Uuid::now_v7()).collect();
    let catalog = SessionCatalogView {
        sessions: ["Busy", "Confirm", "Ask"]
            .into_iter()
            .zip(sessions.iter().copied())
            .map(|(title, id)| session_info(id, title))
            .collect(),
        current_id: None,
    };
    let pending_confirmation = |ask_mode| {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        crate::model::chat::PendingConfirmation {
            id: "c1".to_string(),
            details: "rm -rf target".to_string(),
            name: "run_command".to_string(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode,
        }
    };

    let mut busy = chat();
    busy.agent_busy = true;
    busy.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
    busy.input = "draft".to_string();
    let mut confirm = chat();
    confirm.agent_busy = true;
    confirm.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
    confirm.pending_confirmation = Some(pending_confirmation(false));
    let mut ask = chat();
    ask.pending_confirmation = Some(pending_confirmation(true));

    let mut workspace = ChatWorkspace::new(chat());
    let mut workspace_render = ChatWorkspaceRenderState::default();
    let busy_tab = workspace.add_tab(Some(sessions[0]), busy);
    let confirm_tab = workspace.add_tab(Some(sessions[1]), confirm);
    let ask_tab = workspace.add_tab(Some(sessions[2]), ask);
    assert!(workspace.focus_tab(busy_tab));
    assert!(workspace.split_focused_with_tab(confirm_tab, Rect::new(0, 0, 120, 30)));
    assert!(workspace.split_focused_with_tab(ask_tab, Rect::new(0, 0, 120, 30)));
    workspace_render.hovered_tab = Some(busy_tab);

    let backend = TestBackend::new(80, 1);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 80, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    assert_eq!(
        workspace_render.tab_hit_areas,
        vec![
            HitArea {
                id: busy_tab,
                area: Rect::new(0, 0, 13, 1),
            },
            HitArea {
                id: confirm_tab,
                area: Rect::new(13, 0, 13, 1),
            },
            HitArea {
                id: ask_tab,
                area: Rect::new(26, 0, 9, 1),
            },
        ]
    );
    let buffer = terminal.backend().buffer();
    let rendered = (0..35).fold(String::new(), |mut text, x| {
        text.push_str(buffer[(x, 0)].symbol());
        text
    });
    assert_eq!(rendered, " 1 ⠸⠉ Busy D  2 ? Confirm  3 ? Ask ");
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(12, 0)),
        None
    );
    assert!(!rendered.contains("Busy B"));
    assert!(!rendered.contains("Confirm ?"));
    assert!(!rendered.contains("Ask ?"));
    for x in [16, 29] {
        assert_eq!(buffer[(x, 0)].symbol(), "?");
        assert_eq!(buffer[(x, 0)].fg, theme().warn);
        assert!(buffer[(x, 0)].modifier.contains(Modifier::BOLD));
        // The mark breathes on the frame clock; see
        // `the_approval_mark_breathes_instead_of_blinking`.
        assert!(!buffer[(x, 0)].modifier.contains(Modifier::SLOW_BLINK));
    }

    workspace
        .tab_mut(busy_tab)
        .unwrap()
        .chat
        .advance_thinking(Duration::from_millis(100));
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 80, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(3, 0)].symbol(), "⠘");
    assert_eq!(buffer[(4, 0)].symbol(), "⠙");
    assert_eq!(buffer[(16, 0)].symbol(), "?");

    let _ = std::fs::remove_dir_all(root);
}

/// T-514: a fork's tab was cut to the same words as its source's.
#[test]
fn tab_bar_tells_a_fork_from_its_source() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let (source, fork) = (Uuid::now_v7(), Uuid::now_v7());
    let catalog = SessionCatalogView {
        sessions: vec![
            session_info(source, "tell me about the fox"),
            session_info(fork, "tell me about the fox (fork)"),
        ],
        current_id: None,
    };
    let mut workspace = ChatWorkspace::new(chat());
    workspace.add_tab(Some(source), chat());
    workspace.add_tab(Some(fork), chat());

    let mut terminal = Terminal::new(TestBackend::new(60, 1)).unwrap();
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 60, 1),
                &workspace,
                &mut ChatWorkspaceRenderState::default(),
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    let bar: String = (terminal.backend().buffer().content().iter())
        .map(|cell| cell.symbol())
        .collect();
    assert!(bar.contains(" 1 tell me about the… "), "{bar}");
    assert!(bar.contains(" 2 tell me ab… (fork) "), "{bar}");
}

#[test]
fn tab_bar_combines_split_tabs_and_separates_saved_tabs() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-tab-bar-{}", Uuid::now_v7()));
    let first_session = Uuid::now_v7();
    let hidden_session = Uuid::now_v7();
    let third_session = Uuid::now_v7();
    let catalog = SessionCatalogView {
        sessions: vec![
            session_info(first_session, "One"),
            session_info(hidden_session, "Two"),
            session_info(third_session, "Three"),
        ],
        current_id: None,
    };

    let mut workspace = ChatWorkspace::new(chat());
    let mut workspace_render = ChatWorkspaceRenderState::default();
    let first_tab = workspace.add_tab(Some(first_session), chat());
    let hidden_tab = workspace.add_tab(Some(hidden_session), chat());
    let third_tab = workspace.add_tab(Some(third_session), chat());
    workspace.focus_tab(first_tab);
    assert!(workspace.split_focused_with_tab(third_tab, Rect::new(0, 0, 120, 30)));
    assert!(workspace.focus_tab(hidden_tab));
    workspace_render.hovered_tab = Some(first_tab);
    assert_eq!(workspace.visible_pane_count(), 1);
    assert_eq!(
        workspace.split_tab_groups(),
        vec![vec![first_tab, third_tab]]
    );

    assert_eq!(
        tab_bar_tab_ids(&workspace),
        vec![first_tab, third_tab, hidden_tab]
    );

    let backend = TestBackend::new(80, 1);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 80, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    assert_eq!(workspace_render.tab_hit_areas.len(), 3);
    assert_eq!(workspace_render.tab_hit_areas[0].id, first_tab);
    assert_eq!(
        workspace_render.tab_hit_areas[0].area,
        Rect::new(0, 0, 7, 1)
    );
    assert_eq!(workspace_render.tab_hit_areas[1].id, third_tab);
    assert_eq!(
        workspace_render.tab_hit_areas[1].area,
        Rect::new(7, 0, 9, 1)
    );
    assert_eq!(workspace_render.tab_hit_areas[2].id, hidden_tab);
    assert_eq!(
        workspace_render.tab_hit_areas[2].area,
        Rect::new(17, 0, 7, 1)
    );
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(7, 0)].bg, theme().surface);
    assert_eq!(buffer[(16, 0)].symbol(), " ");
    assert_eq!(buffer[(16, 0)].bg, theme().background);
    assert_eq!(buffer[(6, 0)].symbol(), "×");
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
        Some(first_tab)
    );
    // The hovered tab lifts its whole background, close button included;
    // its neighbours keep the resting surface.
    assert_eq!(buffer[(6, 0)].bg, hover_bg(theme().surface));
    assert_eq!(buffer[(0, 0)].bg, hover_bg(theme().surface));
    assert_eq!(buffer[(17, 0)].bg, theme().surface);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn tab_bar_keeps_group_order_and_gaps_only_between_clusters() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let root = std::env::temp_dir().join(format!("koteli-tab-groups-{}", Uuid::now_v7()));
    let sessions: Vec<_> = (0..5).map(|_| Uuid::now_v7()).collect();
    let catalog = SessionCatalogView {
        sessions: ["One", "Two", "Three", "Four", "Five"]
            .into_iter()
            .zip(sessions.iter().copied())
            .map(|(title, id)| session_info(id, title))
            .collect(),
        current_id: None,
    };

    let mut workspace = ChatWorkspace::new(chat());
    let mut workspace_render = ChatWorkspaceRenderState::default();
    let first = workspace.add_tab(Some(sessions[0]), chat());
    let second = workspace.add_tab(Some(sessions[1]), chat());
    let third = workspace.add_tab(Some(sessions[2]), chat());
    let fourth = workspace.add_tab(Some(sessions[3]), chat());
    let standalone = workspace.add_tab(Some(sessions[4]), chat());
    assert!(workspace.focus_tab(first));
    assert!(workspace.split_focused_with_tab(third, Rect::new(0, 0, 120, 30)));
    assert!(workspace.focus_tab(second));
    assert!(workspace.split_focused_with_tab(fourth, Rect::new(0, 0, 120, 30)));
    assert!(workspace.focus_tab(first));
    assert!(workspace.focus_tab(standalone));

    assert_eq!(
        workspace.split_tab_groups(),
        vec![vec![first, third], vec![second, fourth]]
    );
    assert_eq!(
        tab_bar_tab_ids(&workspace),
        vec![first, third, second, fourth, standalone]
    );

    let backend = TestBackend::new(80, 1);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 80, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    assert_eq!(
        workspace_render.tab_hit_areas,
        vec![
            HitArea {
                id: first,
                area: Rect::new(0, 0, 7, 1),
            },
            HitArea {
                id: third,
                area: Rect::new(7, 0, 9, 1),
            },
            HitArea {
                id: second,
                area: Rect::new(17, 0, 7, 1),
            },
            HitArea {
                id: fourth,
                area: Rect::new(24, 0, 8, 1),
            },
            HitArea {
                id: standalone,
                area: Rect::new(33, 0, 8, 1),
            },
        ]
    );
    assert_eq!(
        workspace_render.tab_at(ratatui::layout::Position::new(7, 0)),
        Some(third)
    );
    assert_eq!(
        workspace_render.tab_at(ratatui::layout::Position::new(24, 0)),
        Some(fourth)
    );
    assert_eq!(
        workspace_render.tab_at(ratatui::layout::Position::new(16, 0)),
        None
    );
    assert_eq!(
        workspace_render.tab_at(ratatui::layout::Position::new(32, 0)),
        None
    );

    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(7, 0)].bg, theme().surface);
    assert_eq!(buffer[(16, 0)].bg, theme().background);
    assert_eq!(buffer[(24, 0)].bg, theme().surface);
    assert_eq!(buffer[(32, 0)].bg, theme().background);
    assert_eq!(buffer[(33, 0)].bg, theme().surface);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn tab_bar_cjk_and_emoji_titles_align_hitboxes_and_close_buttons() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let first_session = Uuid::now_v7();
    let second_session = Uuid::now_v7();
    let catalog = SessionCatalogView {
        sessions: vec![
            session_info(first_session, "日本"),
            session_info(second_session, "🙂 Go"),
        ],
        current_id: None,
    };
    let mut workspace = ChatWorkspace::new(chat());
    let first_tab = workspace.add_tab(Some(first_session), chat());
    let second_tab = workspace.add_tab(Some(second_session), chat());
    workspace.focus_tab(first_tab);
    let mut workspace_render = ChatWorkspaceRenderState {
        hovered_tab: Some(first_tab),
        ..ChatWorkspaceRenderState::default()
    };
    let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();

    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 40, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    assert_eq!(
        workspace_render.tab_hit_areas,
        vec![
            HitArea {
                id: first_tab,
                area: Rect::new(0, 0, 8, 1),
            },
            HitArea {
                id: second_tab,
                area: Rect::new(9, 0, 9, 1),
            },
        ]
    );
    assert_eq!(
        workspace_render.tab_close_hit_areas,
        vec![
            HitArea {
                id: first_tab,
                area: Rect::new(7, 0, 1, 1),
            },
            HitArea {
                id: second_tab,
                area: Rect::new(17, 0, 1, 1),
            },
        ]
    );
    assert_eq!(terminal.backend().buffer()[(7, 0)].symbol(), "×");
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(7, 0)),
        Some(first_tab)
    );
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
        None
    );
    workspace_render.hovered_tab = None;
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(17, 0)),
        Some(second_tab),
        "the close hitbox must work even when a terminal omits a prior mouse-move event"
    );
}

#[test]
fn clipped_unicode_tab_does_not_expose_a_false_close_button() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let session_id = Uuid::now_v7();
    let catalog = SessionCatalogView {
        sessions: vec![session_info(session_id, "日本")],
        current_id: None,
    };
    let mut workspace = ChatWorkspace::new(chat());
    let tab_id = workspace.add_tab(Some(session_id), chat());
    workspace.focus_tab(tab_id);
    let mut workspace_render = ChatWorkspaceRenderState {
        hovered_tab: Some(tab_id),
        ..ChatWorkspaceRenderState::default()
    };
    let mut terminal = Terminal::new(TestBackend::new(7, 1)).unwrap();

    terminal
        .draw(|frame| {
            render_tab_bar(
                frame,
                Rect::new(0, 0, 7, 1),
                &workspace,
                &mut workspace_render,
                &catalog,
                TabBarMotion::default(),
            );
        })
        .unwrap();

    assert_eq!(
        workspace_render.tab_hit_areas,
        vec![HitArea {
            id: tab_id,
            area: Rect::new(0, 0, 7, 1),
        }]
    );
    assert!(workspace_render.tab_close_hit_areas.is_empty());
    assert_ne!(terminal.backend().buffer()[(6, 0)].symbol(), "×");
    assert_eq!(
        workspace_render.close_tab_at(&workspace, ratatui::layout::Position::new(6, 0)),
        None
    );
}

#[test]
fn tab_bar_tabs_can_be_empty_for_blank_new_session() {
    let workspace = ChatWorkspace::new(chat());

    assert!(tab_bar_tab_ids(&workspace).is_empty());
}

#[test]
fn sticky_user_message_row_supports_multiple_prompts() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    let mut chat = chat();
    chat.notifications.clear();
    // Two user messages interleaved with assistant replies.
    // Line layout (each user msg = 3 lines, each assistant = 1 line, and a
    // blank row between a prompt and a reply):
    //   lines 0-2:  user "first prompt"
    //   line 4:   assistant "reply 0" (blank row 3 above)
    //   lines 6-8:  user "second prompt" (blank row 5 above)
    //   lines 10-29: assistant "reply 1".."reply 20" (blank row 9) → 30 lines
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "first prompt".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "reply 0".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "second prompt".into(),
        action: None,
    });
    chat.entries.extend((1..=20).map(|index| ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: format!("reply {index}"),
        action: None,
    }));

    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();

    let draw = |terminal: &mut Terminal<TestBackend>,
                chat: &mut ChatModel,
                pane_render: &mut ChatPaneRenderState| {
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    chat,
                    pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, 12),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();
    };

    // Pinned to the bottom while a long reply streams in is exactly when the
    // prompt is out of sight, so the sticky row shows there too.
    draw(&mut terminal, &mut chat, &mut pane_render);
    let following = terminal_text(&terminal, 60, 12);
    assert!(
        following.contains("> second prompt"),
        "sticky row should pin the latest prompt while auto-scrolling: {following:?}"
    );
    assert!(
        chat.auto_scroll,
        "pinning a prompt must not knock the transcript out of auto-scroll"
    );
    assert!(
        following.contains("reply 20"),
        "the newest line stays visible once the header takes a row: {following:?}"
    );

    // Scroll past the latest user message (ends at line 9): sticky shows
    // the most recently scrolled-past prompt ("second prompt").
    chat.auto_scroll = false;
    chat.scroll = 9;
    draw(&mut terminal, &mut chat, &mut pane_render);
    let second_sticky = terminal_text(&terminal, 60, 12);
    assert!(
        second_sticky.contains("> second prompt"),
        "sticky row should show the most recently scrolled-past prompt: {second_sticky:?}"
    );
    assert_eq!(terminal.backend().buffer()[(1, 0)].symbol(), ">");
    assert_eq!(
        pane_render.sticky_user_msg_scroll_target,
        Some(6),
        "clicking sticky row should jump to the second prompt's line offset"
    );

    // Keep scrolling up into the second prompt (lines 6-8): it now governs
    // the top of the viewport without having scrolled past, so the older
    // prompt must let go of the header instead of hanging over it.
    for scroll in [8, 7, 6] {
        chat.scroll = scroll;
        draw(&mut terminal, &mut chat, &mut pane_render);
        let rendered = terminal_text(&terminal, 60, 12);
        assert!(
            pane_render.sticky_user_msg_area.is_none(),
            "scroll {scroll}: header pinned to a prompt the viewport moved past: {rendered:?}"
        );
        assert!(
            !rendered.contains("> first prompt"),
            "scroll {scroll}: stale prompt rendered over the newer one: {rendered:?}"
        );
    }

    // Scroll further past the older user message (reply 0 at line 4):
    // sticky row switches to "first prompt".
    chat.scroll = 4;
    draw(&mut terminal, &mut chat, &mut pane_render);
    let first_sticky = terminal_text(&terminal, 60, 12);
    assert!(
        first_sticky.contains("> first prompt"),
        "sticky row should switch to the older prompt: {first_sticky:?}"
    );
    assert_eq!(terminal.backend().buffer()[(1, 0)].symbol(), ">");
    assert_eq!(
        pane_render.sticky_user_msg_scroll_target,
        Some(0),
        "clicking sticky row should jump to the first prompt's line offset"
    );

    // Hovering lifts the row background, so the jump is discoverable
    // rather than a hidden hotspot — and without an underline.
    let sticky_row = pane_render.sticky_user_msg_area.unwrap();
    assert_ne!(
        sticky_hover_bg(),
        theme().user_bg,
        "the hover tint must differ from the resting prompt background"
    );
    let row_style = |terminal: &Terminal<TestBackend>, x: u16| {
        terminal.backend().buffer()[(x, sticky_row.y)].style()
    };
    assert_eq!(
        row_style(&terminal, sticky_row.x + 1).bg,
        Some(theme().user_bg),
        "unhovered sticky row keeps the plain prompt background"
    );

    pane_render.hovered_position = Some(ratatui::layout::Position::new(
        sticky_row.x + 1,
        sticky_row.y,
    ));
    draw(&mut terminal, &mut chat, &mut pane_render);
    // Both the prefix cell and the padding past the text pick up the tint,
    // so the whole row reads as one hovered surface.
    for x in [sticky_row.x, sticky_row.x + sticky_row.width - 1] {
        assert_eq!(
            row_style(&terminal, x).bg,
            Some(sticky_hover_bg()),
            "hovered sticky row highlights its background at x={x}"
        );
        assert!(
            !row_style(&terminal, x)
                .add_modifier
                .contains(Modifier::UNDERLINED),
            "hovered sticky row is not underlined at x={x}"
        );
    }
    pane_render.hovered_position = None;

    // Partial scroll: only part of the most recent fully-scrolled-past
    // prompt is off-screen — no sticky row yet.
    chat.scroll = 2;
    draw(&mut terminal, &mut chat, &mut pane_render);
    assert_eq!(
        terminal.backend().buffer()[(1, 0)].symbol(),
        " ",
        "no sticky row when the most recent prompt is only partially scrolled off"
    );
    assert!(pane_render.sticky_user_msg_area.is_none());

    // A transcript short enough to fit has nothing scrolled past to pin.
    chat.entries.truncate(1);
    chat.auto_scroll = true;
    draw(&mut terminal, &mut chat, &mut pane_render);
    assert!(pane_render.sticky_user_msg_area.is_none());
}

#[test]
fn sticky_user_message_row_never_starves_the_transcript_on_short_panes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };

    // Squeeze the pane down a row at a time. However little room is left,
    // pinning a prompt must never cost the transcript its last row — the
    // newest line has to stay on screen.
    let mut pinned_at_some_height = false;
    for height in 4..=14u16 {
        let mut chat = chat();
        chat.notifications.clear();
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "prompt".into(),
            action: None,
        });
        chat.entries.extend((1..=20).map(|index| ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: format!("reply {index}"),
            action: None,
        }));

        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(60, height)).unwrap();
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut chat,
                    &mut pane_render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, 60, height),
                        thinking_wave_phase: 0.0,
                        sessions: &catalog,
                        agents: &[],
                        composer_focused: true,
                        is_focused: true,
                        setup_hint: None,
                        frame: 0,
                    },
                );
            })
            .unwrap();

        if pane_render.sticky_user_msg_area.is_none() {
            continue;
        }
        pinned_at_some_height = true;
        let rendered = terminal_text(&terminal, 60, height);
        assert!(
            rendered.contains("reply 20"),
            "height {height}: newest line pushed off by the sticky header: {rendered:?}"
        );
    }

    assert!(
        pinned_at_some_height,
        "sweep never pinned a header, so it proved nothing"
    );
}

#[test]
fn separator_fills_exact_width_for_any_label() {
    let text = |line: &Line<'static>| -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    };
    for label in [
        "",
        "14:23",
        "2026年10月13日",
        "a-label-much-wider-than-the-pane",
    ] {
        for avail in [1usize, 12, 40] {
            let line = render_separator(label, avail);
            assert_eq!(
                line.width(),
                avail,
                "{label:?} at {avail}: {:?}",
                text(&line)
            );
        }
    }
    assert_eq!(text(&render_separator("14:23", 10)), "──── 14:23");
    assert_eq!(text(&render_separator("a-long-label", 8)), " a-long…");
}

#[test]
fn opening_and_closing_the_slash_list_repaints_cleanly_on_both_kinds_of_terminal() {
    use crate::runtime::terminal_model::{Replay, TerminalWidths};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    for (width, height) in [(80, 24), (140, 30)] {
        let mut chat = chat();
        chat.notifications.clear();
        for index in 0..6 {
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: format!("question {index}"),
                action: None,
            });
            chat.entries.push(ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: format!("answer {index} ▶️ with **bold** and `code` ⚠️ to the end of a line"),
                action: None,
            });
        }
        let area = Rect::new(0, 0, width, height);
        let mut pane_render = ChatPaneRenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut replays = [TerminalWidths::PerCluster, TerminalWidths::PerCodePoint]
            .map(|widths| (widths, Replay::new(area, widths)));
        let mut check = |frame: &ratatui::buffer::Buffer, step: &str| {
            for (widths, replay) in &mut replays {
                let shown = replay.draw(frame);
                assert_eq!(
                    shown.rows(),
                    shown.expected_rows(frame),
                    "{widths:?} {step} at {width}x{height}"
                );
            }
        };

        // WHY a transcript first: a diff from a blank screen hides cells a
        // closing list leaves behind.
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, "transcript");
        chat.insert_at_cursor('/');
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, "list open");
        let shown = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| frame[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert!(
            shown.iter().any(|row| row.starts_with("  /help")),
            "{shown:#?}"
        );
        chat.insert_str_at_cursor("mo");
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, "list narrowed");
        chat.clear_input();
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        check(&frame, "list closed");
        let composer = pane_render_input_rows(&frame, height);
        assert!(
            composer
                .iter()
                .all(|row| row.starts_with("  ") && !row.contains('▌')),
            "{composer:#?}"
        );
    }
}

/// The composer's rows: the pane's last three, under an empty draft.
fn pane_render_input_rows(frame: &ratatui::buffer::Buffer, height: u16) -> Vec<String> {
    (height - 3..height)
        .map(|y| {
            (0..frame.area.width)
                .map(|x| frame[(x, y)].symbol())
                .collect()
        })
        .collect()
}

#[test]
fn the_pane_records_its_scrollbar_thumb_where_it_draws_it() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: (0..60)
            .map(|item| format!("- item {item}"))
            .collect::<Vec<_>>()
            .join("\n"),
        action: None,
    });
    let area = Rect::new(0, 0, 60, 24);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 24)).unwrap();
    for scrolled in [false, true] {
        if scrolled {
            chat.auto_scroll = false;
            chat.scroll = chat.max_scroll / 3;
        }
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        let drawn = drawn_scrollbar_thumb(&frame, pane_render.scrollbar_area);
        assert!(drawn.len > 0, "scrolled {scrolled}: a thumb is drawn");
        assert_eq!(pane_render.scrollbar_thumb, drawn, "scrolled {scrolled}");
    }
}

#[test]
fn the_scrollbar_thumb_moves_half_a_row_at_a_time() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let mut chat = chat();
    chat.notifications.clear();
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: (0..60)
            .map(|item| format!("- item {item}"))
            .collect::<Vec<_>>()
            .join("\n"),
        action: None,
    });
    let area = Rect::new(0, 0, 60, 24);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 24)).unwrap();
    draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
    chat.auto_scroll = false;
    let (mut thumbs, mut half_blocks) = (Vec::new(), 0);
    for scroll in 0..=chat.max_scroll {
        chat.scroll = scroll;
        let frame = draw_pane(&mut terminal, &mut chat, &mut pane_render, area);
        let track = pane_render.scrollbar_area;
        half_blocks += (track.top()..track.bottom())
            .filter(|&y| {
                let cell = &frame[(track.x, y)];
                cell.fg == theme().accent && matches!(cell.symbol(), "▀" | "▄")
            })
            .count();
        thumbs.push(drawn_scrollbar_thumb(&frame, track));
    }
    let track = pane_render.scrollbar_area;
    let len = thumbs[0].len;
    assert!(
        thumbs.iter().all(|thumb| thumb.len == len),
        "the thumb keeps its length: {thumbs:?}"
    );
    assert_eq!(thumbs[0].top, 0);
    assert_eq!(
        thumbs[thumbs.len() - 1].top + len,
        2 * u32::from(track.height)
    );
    assert!(
        thumbs
            .windows(2)
            .all(|pair| pair[0].top <= pair[1].top && pair[1].top <= pair[0].top + 1),
        "line by line, the thumb moves half a row at most: {thumbs:?}"
    );
    assert!(
        thumbs.iter().any(|thumb| thumb.top % 2 == 1) && half_blocks > 0,
        "it stops halfway through a row, drawn there with a half block: {thumbs:?}"
    );
}

/// I-088 S2: with no model set up, the landing page shows the daemon's
/// setup line where its tips stand, at 80x24 and wide; a model picked in
/// the chat answers its turns, so the tips come back.
#[test]
fn the_landing_page_shows_the_setup_line_until_a_model_is_picked() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let hint = "No model is set up: log in to a provider with `koteli-cli login <provider>` \
                (TUI: /login), then pick a model with /models or `koteli-cli ask --model \
                <provider>/<model>`.";
    let catalog = SessionCatalogView {
        sessions: Vec::new(),
        current_id: None,
    };
    for (width, height) in [(80, 24), (160, 40)] {
        let mut chat = chat();
        chat.notifications.clear();
        let mut pane_render = ChatPaneRenderState::default();
        let mut render = |chat: &mut ChatModel, setup_hint: Option<&str>| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    draw_chat_pane(
                        frame,
                        chat,
                        &mut pane_render,
                        ChatPaneRenderInput {
                            area: Rect::new(0, 0, width, height),
                            thinking_wave_phase: 0.0,
                            sessions: &catalog,
                            agents: &[],
                            is_focused: true,
                            composer_focused: true,
                            setup_hint,
                            frame: 0,
                        },
                    );
                })
                .unwrap();
            terminal_text(&terminal, width, height)
        };
        // WHY words: the line wraps, centred, over the tips' rows.
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");

        let text = render(&mut chat, Some(hint));
        assert!(
            words(&text).contains(&words(hint)),
            "{width}x{height}:\n{text}"
        );
        assert!(!text.contains("Tips"), "{width}x{height}:\n{text}");

        let text = render(&mut chat, None);
        assert!(text.contains("Tips"), "{width}x{height}:\n{text}");

        chat.model_choice.model = Some("lm-studio/qwen".into());
        let text = render(&mut chat, Some(hint));
        assert!(text.contains("Tips"), "{width}x{height}:\n{text}");
        assert!(!text.contains("No model"), "{width}x{height}:\n{text}");
    }
}
