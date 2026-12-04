//! Timing probe: a tool-heavy session from disk to its first settled frame.
//!
//! Run by hand in release and compare a change against its base commit:
//! `cargo test --release -p koteli --bin koteli restore_probe -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use koteli_core::tool::{ChatMessage, ToolCall};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use super::tests::chat;
use super::*;
use crate::session::SessionStore;

const TURNS: usize = 120;
const OTHER_SESSIONS: usize = 40;

fn code_file(turn: usize) -> String {
    (0..160)
        .map(|line| {
            format!(
                "{:>4}\tpub fn handler_{turn}_{line}(input: &str) -> Result<usize, Error> {{ Ok(input.len() + {line}) }}\n",
                line + 1
            )
        })
        .collect()
}

fn answer(turn: usize) -> String {
    format!(
        "## Findings for module {turn}\n\nThe **adapter** keeps `Vec<String>` buffers. {}\n\n- first point ▶️\n- second point with 日本語\n\n```rust\nfn handle_{turn}(input: &[u8]) -> Result<usize, Error> {{\n    let parsed = parse(input)?;\n    Ok(parsed.len())\n}}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n",
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(6)
    )
}

fn turn_messages(turn: usize) -> Vec<ChatMessage> {
    let read = format!("call-read-{turn}");
    let bash = format!("call-bash-{turn}");
    let grep = format!("call-grep-{turn}");
    let mut calls = ChatMessage::assistant_with_tool_calls(
        String::new(),
        vec![
            ToolCall {
                id: read.clone(),
                name: "read_file".into(),
                args: serde_json::json!({ "path": format!("src/module_{turn}.rs") }),
            },
            ToolCall {
                id: bash.clone(),
                name: "bash".into(),
                args: serde_json::json!({ "command": "cargo test -p module" }),
            },
            ToolCall {
                id: grep.clone(),
                name: "grep".into(),
                args: serde_json::json!({ "pattern": format!("handler_{turn}"), "path": "src" }),
            },
        ],
    );
    calls.reasoning = format!(
        "I should read module {turn} first, then run its tests. {}",
        "Thinking about the boundary between parsing and validation. ".repeat(5)
    );
    let test_output: String = (0..40)
        .map(|line| format!("test module::case_{line} ... ok\n"))
        .collect();
    let grep_output: String = (0..25)
        .map(|line| format!("src/module_{turn}.rs:{line}: pub fn handler_{turn}_{line}\n"))
        .collect();
    vec![
        ChatMessage::user(format!(
            "Turn {turn}: inspect module {turn} and explain it"
        )),
        calls,
        ChatMessage::tool(read, code_file(turn)),
        ChatMessage::tool(bash, test_output),
        ChatMessage::tool(grep, grep_output),
        ChatMessage::assistant(answer(turn)),
    ]
}

fn percentile(samples: &mut [Duration], p: usize) -> Duration {
    if samples.is_empty() {
        return Duration::ZERO;
    }
    samples.sort();
    samples[(samples.len() - 1) * p / 100]
}

#[test]
#[ignore = "timing probe; run by hand in release"]
fn restore_probe() {
    crate::markdown::prewarm_highlighting();
    std::thread::sleep(Duration::from_millis(200));

    let directory = tempfile::tempdir().unwrap();
    let koteli_dir = directory.path().join(".koteli");
    let mut store = SessionStore::from_koteli_dir(&koteli_dir);
    let messages: Vec<ChatMessage> = (0..TURNS).flat_map(turn_messages).collect();

    let started = Instant::now();
    let session_id = store.create_session("Ask", "mock");
    for message in &messages {
        store
            .append_chat_message(session_id, message.clone(), "Ask", "mock", 0)
            .unwrap();
    }
    let append = started.elapsed();
    for other in 0..OTHER_SESSIONS {
        let id = store.create_session("Ask", "mock");
        for message in turn_messages(other).into_iter().cycle().take(60) {
            store
                .append_chat_message(id, message, "Ask", "mock", 0)
                .unwrap();
        }
    }
    let log_path = store
        .sessions_dir()
        .join(session_id.to_string())
        .join("messages.jsonl");
    let log_bytes = std::fs::metadata(log_path).unwrap().len();

    let started = Instant::now();
    let mut store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();
    let startup = started.elapsed();

    let started = Instant::now();
    let (staged, error) = store.load_recoverable_turn(session_id);
    assert!(staged.is_none() && error.is_none());
    let stored = store.load_messages(session_id);
    let open = started.elapsed();
    assert_eq!(stored.len(), messages.len());

    let mut chat = chat();
    chat.notifications.clear();
    let started = Instant::now();
    chat.restore_session(stored, 0, None, None, Vec::new(), 0);
    let restore = started.elapsed();

    let area = Rect::new(0, 0, 140, 45);
    let mut pane_render = ChatPaneRenderState::default();
    let mut terminal = Terminal::new(TestBackend::new(140, 45)).unwrap();
    let mut timed = |chat: &mut ChatModel, pane: &mut ChatPaneRenderState| {
        let started = Instant::now();
        super::tests::draw_pane(&mut terminal, chat, pane, area);
        started.elapsed()
    };
    let first = timed(&mut chat, &mut pane_render);
    let mut settle: Vec<Duration> = (0..10)
        .map(|_| timed(&mut chat, &mut pane_render))
        .collect();
    let mut warm: Vec<Duration> = (0..50)
        .map(|_| timed(&mut chat, &mut pane_render))
        .collect();
    chat.auto_scroll = false;
    let mut scroll = Vec::new();
    while chat.scroll >= 10 && scroll.len() < 400 {
        chat.scroll -= 10;
        scroll.push(timed(&mut chat, &mut pane_render));
    }

    eprintln!(
        "restore_probe turns={TURNS} messages={} log_bytes={log_bytes} other_sessions={OTHER_SESSIONS}\n  append one by one {append:?}\n  store startup {startup:?}\n  open (recover + load) {open:?}\n  restore_session {restore:?}\n  first draw {first:?}, settle max {:?}\n  warm p50 {:?} p99 {:?}\n  scroll n={} p50 {:?} max {:?}",
        messages.len(),
        settle.iter().max().copied().unwrap_or_default(),
        percentile(&mut warm, 50),
        percentile(&mut warm, 99),
        scroll.len(),
        percentile(&mut scroll, 50),
        scroll.iter().max().copied().unwrap_or_default(),
    );
    settle.clear();
}
