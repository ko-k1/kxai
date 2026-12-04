//! Timing probe: a tool-heavy session from disk to its first settled frame.
//!
//! Run by hand in release and compare a change against its base commit:
//! `cargo test --release -p koteli --bin koteli restore_probe -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use koteli_core::tool::ToolCall;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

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
        ChatMessage::user(format!("Turn {turn}: inspect module {turn} and explain it")),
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
    let message_count = TURNS * turn_messages(0).len();

    // Saved a turn at a time, as turn sync saves them.
    let started = Instant::now();
    let session_id = store.create_session("Ask", "mock");
    for turn in 0..TURNS {
        let (_, error) =
            store.append_chat_messages(session_id, turn_messages(turn), "Ask", "mock", 0);
        assert!(error.is_none(), "{error:?}");
    }
    let save = started.elapsed();
    for other in 0..OTHER_SESSIONS {
        let id = store.create_session("Ask", "mock");
        let messages = turn_messages(other).into_iter().cycle().take(60);
        let (_, error) = store.append_chat_messages(id, messages, "Ask", "mock", 0);
        assert!(error.is_none(), "{error:?}");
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
    let opened = store.open_log(session_id);
    let read = started.elapsed();
    assert!(opened.recovered_turn.is_none() && opened.recovery_error.is_none());
    assert_eq!(opened.messages.len(), message_count);

    let mut app = App::new_disconnected();
    app.session.store = store;
    let started = Instant::now();
    let (chat, _, _) = app.load_chat_session_model(session_id).unwrap();
    let open = started.elapsed();
    app.set_chat_model(chat);
    app.session.store.current_id = Some(session_id);
    if let Some(chat) = app.chat_model_mut() {
        chat.notifications.clear();
    }

    let mut terminal = Terminal::new(TestBackend::new(140, 45)).unwrap();
    let mut timed = |app: &mut App| {
        let started = Instant::now();
        terminal
            .draw(|frame| crate::view::draw(frame, app))
            .unwrap();
        started.elapsed()
    };
    let first = timed(&mut app);
    let mut settle: Vec<Duration> = (0..10).map(|_| timed(&mut app)).collect();
    let mut warm: Vec<Duration> = (0..50).map(|_| timed(&mut app)).collect();
    let mut scroll = Vec::new();
    app.chat_model_mut().unwrap().auto_scroll = false;
    while app.chat_model().unwrap().scroll >= 10 && scroll.len() < 400 {
        app.chat_model_mut().unwrap().scroll -= 10;
        scroll.push(timed(&mut app));
    }

    eprintln!(
        "restore_probe turns={TURNS} messages={message_count} log_bytes={log_bytes} other_sessions={OTHER_SESSIONS}\n  save a turn at a time {save:?}\n  store startup {startup:?}\n  read the log {read:?}\n  open the session (read + restore) {open:?}\n  first draw {first:?}, settle max {:?}\n  warm p50 {:?} p99 {:?}\n  scroll n={} p50 {:?} max {:?}",
        settle.iter().max().copied().unwrap_or_default(),
        percentile(&mut warm, 50),
        percentile(&mut warm, 99),
        scroll.len(),
        percentile(&mut scroll, 50),
        scroll.iter().max().copied().unwrap_or_default(),
    );
    settle.clear();
}
