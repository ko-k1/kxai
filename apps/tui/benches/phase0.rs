use chrono::Utc;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use kxai_core::tool::ChatMessage;
use kxai_tui::compaction::{estimate_messages_tokens, local_structured_summary, whole_turn_split};
use kxai_tui::markdown::{MarkdownRenderMode, MarkdownRenderOptions, render_markdown};
#[cfg(not(feature = "phase0-baseline"))]
use kxai_tui::session::CompactionWrite;
use kxai_tui::session::{CompactionRecord, SessionStore};

fn conversation(turns: usize) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(turns * 2);
    for index in 0..turns {
        messages.push(ChatMessage::user(format!(
            "Please inspect module {index} and explain the package boundary in detail."
        )));
        messages.push(ChatMessage::assistant(format!(
            "Module {index} owns a deterministic adapter boundary. {}",
            "This representative answer includes paths, decisions, and verification notes. "
                .repeat(8)
        )));
    }
    messages
}

fn session_with_messages(
    messages: &[ChatMessage],
) -> (tempfile::TempDir, SessionStore, uuid::Uuid) {
    let directory = tempfile::tempdir().expect("create benchmark directory");
    let mut store = SessionStore::from_kxai_dir(&directory.path().join(".kxai"));
    let session_id = store.create_session("Ask", "mock");
    for (index, message) in messages.iter().cloned().enumerate() {
        store
            .append_chat_message(session_id, message, "Ask", "mock", index as u64)
            .expect("append benchmark message");
    }
    (directory, store, session_id)
}

fn markdown_and_compaction_helpers(c: &mut Criterion) {
    let markdown = format!(
        "# Refactoring report\n\n{}\n\n```rust\npub fn boundary() -> bool {{ true }}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n| tui | green |\n",
        "A paragraph with CJK 日本語 and emoji 👋 that must wrap consistently. ".repeat(32)
    );
    c.bench_function("tui/markdown_render_wrap", |bencher| {
        bencher.iter(|| {
            criterion::black_box(render_markdown(
                criterion::black_box(&markdown),
                MarkdownRenderOptions {
                    max_width: Some(80),
                    mode: MarkdownRenderMode::Final,
                },
            ));
        });
    });

    let messages = conversation(64);
    c.bench_function("tui/compaction_estimate_and_split", |bencher| {
        bencher.iter(|| {
            let messages = criterion::black_box(&messages);
            criterion::black_box((
                estimate_messages_tokens(messages),
                whole_turn_split(messages, Some(4_096)),
            ));
        });
    });
    c.bench_function("tui/compaction_local_summary", |bencher| {
        bencher.iter(|| {
            criterion::black_box(local_structured_summary(
                criterion::black_box(&messages),
                1_024,
            ));
        });
    });
}

fn session_operations(c: &mut Criterion) {
    let messages = conversation(32);
    let (_directory, store, session_id) = session_with_messages(&messages);
    c.bench_function("tui/session_load_64_messages", |bencher| {
        bencher.iter(|| {
            #[cfg(feature = "phase0-baseline")]
            criterion::black_box(store.load_messages(session_id));
            #[cfg(not(feature = "phase0-baseline"))]
            criterion::black_box(
                store
                    .load_messages_result(session_id)
                    .expect("session load should succeed"),
            );
        });
    });

    c.bench_function("tui/session_append_transaction", |bencher| {
        bencher.iter_batched(
            || session_with_messages(&conversation(4)),
            |(_directory, mut store, session_id)| {
                store
                    .append_chat_message(
                        session_id,
                        ChatMessage::user("one additional benchmark message"),
                        "Ask",
                        "mock",
                        128,
                    )
                    .expect("session append should succeed");
                criterion::black_box(store);
            },
            BatchSize::SmallInput,
        );
    });

    c.bench_function("tui/session_compaction_transaction", |bencher| {
        bencher.iter_batched(
            || {
                let messages = conversation(8);
                let (directory, store, session_id) = session_with_messages(&messages);
                (directory, store, session_id, messages)
            },
            |(_directory, mut store, session_id, messages)| {
                let replacement = vec![ChatMessage::assistant("## Current State\nCompacted.")];
                let record = CompactionRecord {
                    timestamp: Utc::now(),
                    removed_messages: messages.len(),
                    before_tokens: 2_048,
                    after_tokens: 32,
                    method: "phase0-benchmark".into(),
                };
                #[cfg(feature = "phase0-baseline")]
                store
                    .persist_compaction(
                        session_id,
                        messages.len(),
                        &messages,
                        &replacement,
                        "Ask",
                        "mock",
                        256,
                        None,
                        record,
                    )
                    .expect("session compaction should succeed");
                #[cfg(not(feature = "phase0-baseline"))]
                store
                    .persist_compaction(CompactionWrite {
                        session_id,
                        raw_message_count: messages.len(),
                        removed: &messages,
                        replacement: &replacement,
                        agent: "Ask",
                        model: "mock",
                        cumulative_token_usage: 256,
                        telemetry: None,
                        record,
                    })
                    .expect("session compaction should succeed");
                criterion::black_box(store);
            },
            BatchSize::SmallInput,
        );
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(std::time::Duration::from_secs(1))
        .measurement_time(std::time::Duration::from_secs(3));
    targets = markdown_and_compaction_helpers, session_operations
}
criterion_main!(benches);
