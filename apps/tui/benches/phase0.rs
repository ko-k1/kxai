use chrono::Utc;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use koteli::compaction::{estimate_messages_tokens, local_structured_summary, whole_turn_split};
use koteli::markdown::{
    MarkdownBlockCache, MarkdownRenderMode, MarkdownRenderOptions, render_markdown,
};
#[cfg(not(feature = "phase0-baseline"))]
use koteli::session::CompactionWrite;
use koteli::session::{CompactionRecord, SessionStore};
use koteli_core::tool::ChatMessage;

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
    let mut store = SessionStore::from_koteli_dir(&directory.path().join(".koteli"));
    let session_id = store.create_session("Ask", "mock");
    for (index, message) in messages.iter().cloned().enumerate() {
        store
            .append_chat_message(session_id, message, "Ask", "mock", index as u64)
            .expect("append benchmark message");
    }
    (directory, store, session_id)
}

/// A representative assistant answer: prose, a list, a Rust block, and a table
/// per section.
fn assistant_answer(sections: usize) -> String {
    (0..sections)
        .map(|index| {
            format!(
                "## Section {index}\n\nThe **adapter** keeps `Vec<String>` buffers and links to [docs](https://example.com). {}\n\n- first point\n- second point with more words\n\n```rust\nfn handle(input: &[u8]) -> Result<usize, Error> {{\n    let parsed = parse(input)?;\n    Ok(parsed.len())\n}}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n\n",
                "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(3)
            )
        })
        .collect()
}

/// Every prefix the view re-renders while `text` streams in `step`-byte frames.
fn frame_prefixes(text: &str, step: usize) -> Vec<&str> {
    let mut prefixes = Vec::new();
    let mut end = step;
    while end < text.len() {
        while !text.is_char_boundary(end) {
            end += 1;
        }
        prefixes.push(&text[..end]);
        end += step;
    }
    prefixes.push(text);
    prefixes
}

fn options(mode: MarkdownRenderMode) -> MarkdownRenderOptions {
    MarkdownRenderOptions {
        max_width: Some(100),
        mode,
    }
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

    // WHY: the Final render runs syntect inside the draw; a long answer with
    // code blocks is the first-render and stream-end stall.
    let large = assistant_answer(40);
    c.bench_function("tui/markdown_final_large", |bencher| {
        bencher.iter(|| {
            criterion::black_box(render_markdown(
                criterion::black_box(&large),
                options(MarkdownRenderMode::Final),
            ));
        });
    });

    // Streaming re-renders the whole message once per frame; this is the total
    // cost of one answer arriving in 64-byte frames.
    let streamed = assistant_answer(10);
    let prefixes = frame_prefixes(&streamed, 64);
    c.bench_function("tui/markdown_stream_prefixes", |bencher| {
        bencher.iter(|| {
            for prefix in &prefixes {
                criterion::black_box(render_markdown(
                    criterion::black_box(prefix),
                    options(MarkdownRenderMode::Streaming),
                ));
            }
        });
    });

    // The chat view streams through a block cache: a frame re-renders only the
    // blocks that changed since the last one.
    c.bench_function("tui/markdown_stream_blocks", |bencher| {
        bencher.iter(|| {
            let mut blocks = MarkdownBlockCache::default();
            for prefix in &prefixes {
                criterion::black_box(blocks.render(
                    criterion::black_box(prefix),
                    options(MarkdownRenderMode::Streaming),
                ));
            }
        });
    });

    // A restored session renders every visible answer before its first frame.
    let transcript = (0..32).map(|_| assistant_answer(2)).collect::<Vec<_>>();
    c.bench_function("tui/markdown_restore_32_answers", |bencher| {
        bencher.iter(|| {
            for answer in &transcript {
                criterion::black_box(render_markdown(
                    criterion::black_box(answer),
                    options(MarkdownRenderMode::Final),
                ));
            }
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

/// ADR-0011 spike: Render Blocks against the same inputs as the markdown
/// benches above, plus what only Render Blocks do (projections, search,
/// highlight painting).
#[cfg(feature = "render-blocks")]
fn render_blocks(c: &mut Criterion) {
    use koteli::render::{
        MarkdownLayoutCache, TerminalWidthProfile, columns, find, markdown_projection, paint,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};

    let profile = TerminalWidthProfile::PerCluster;
    let layout = |text: &str, width: usize, mode: MarkdownRenderMode| {
        MarkdownLayoutCache::default().layout(text, width, mode, profile)
    };

    let large = assistant_answer(40);
    c.bench_function("tui/blocks_final_large", |bencher| {
        bencher.iter(|| {
            criterion::black_box(layout(
                criterion::black_box(&large),
                100,
                MarkdownRenderMode::Final,
            ));
        });
    });

    let streamed = assistant_answer(10);
    let prefixes = frame_prefixes(&streamed, 64);
    c.bench_function("tui/blocks_stream", |bencher| {
        bencher.iter(|| {
            let mut cache = MarkdownLayoutCache::default();
            for prefix in &prefixes {
                criterion::black_box(cache.layout(
                    criterion::black_box(prefix),
                    100,
                    MarkdownRenderMode::Streaming,
                    profile,
                ));
            }
        });
    });

    let transcript = (0..32).map(|_| assistant_answer(2)).collect::<Vec<_>>();
    c.bench_function("tui/blocks_restore_32_answers", |bencher| {
        bencher.iter(|| {
            for answer in &transcript {
                criterion::black_box(layout(
                    criterion::black_box(answer),
                    100,
                    MarkdownRenderMode::Final,
                ));
            }
        });
    });

    // A resize re-lays out every answer in view at the new width.
    c.bench_function("tui/markdown_resize_32_answers", |bencher| {
        let mut caches: Vec<MarkdownBlockCache> = transcript
            .iter()
            .map(|_| MarkdownBlockCache::default())
            .collect();
        let mut width = 100;
        bencher.iter(|| {
            width = if width == 100 { 99 } else { 100 };
            for (answer, cache) in transcript.iter().zip(&mut caches) {
                criterion::black_box(cache.render(
                    answer,
                    MarkdownRenderOptions {
                        max_width: Some(width),
                        mode: MarkdownRenderMode::Final,
                    },
                ));
            }
        });
    });
    c.bench_function("tui/blocks_resize_32_answers", |bencher| {
        let mut caches: Vec<MarkdownLayoutCache> = transcript
            .iter()
            .map(|_| MarkdownLayoutCache::default())
            .collect();
        let mut width = 100;
        bencher.iter(|| {
            width = if width == 100 { 99 } else { 100 };
            for (answer, cache) in transcript.iter().zip(&mut caches) {
                criterion::black_box(cache.layout(
                    answer,
                    width,
                    MarkdownRenderMode::Final,
                    profile,
                ));
            }
        });
    });

    // A 140x45 viewport drawn plain, then with every row selected.
    let viewport = layout(&large, 140, MarkdownRenderMode::Final);
    let rows = &viewport.lines[..45];
    let area = Rect::new(0, 0, 140, 45);
    c.bench_function("tui/blocks_draw_viewport", |bencher| {
        bencher.iter(|| {
            let mut buffer = Buffer::empty(area);
            for (y, line) in rows.iter().enumerate() {
                buffer.set_line(0, y as u16, &line.line, 140);
            }
            criterion::black_box(buffer);
        });
    });
    let selection = 0..viewport.text.len();
    let highlight = Style::default().bg(Color::Indexed(24));
    c.bench_function("tui/blocks_draw_viewport_selected", |bencher| {
        bencher.iter(|| {
            let mut buffer = Buffer::empty(area);
            for (y, line) in rows.iter().enumerate() {
                buffer.set_line(0, y as u16, &line.line, 140);
                let covered = columns(line, &viewport.text, &selection, profile);
                paint(&mut buffer, 0, y as u16, &covered, highlight);
            }
            criterion::black_box(buffer);
        });
    });

    // A transcript the size of the 2026-10-19 probe session (887 KB).
    let mut answers = Vec::new();
    let mut bytes = 0;
    while bytes < 887_000 {
        let answer = assistant_answer(1);
        bytes += answer.len();
        answers.push(answer);
    }
    let projections: Vec<String> = answers
        .iter()
        .map(|answer| markdown_projection(answer, MarkdownRenderMode::Final))
        .collect();
    eprintln!(
        "render-blocks: {} answers, {bytes} source bytes, {} projection bytes",
        answers.len(),
        projections.iter().map(String::len).sum::<usize>()
    );
    c.bench_function("tui/blocks_projection_887k", |bencher| {
        bencher.iter(|| {
            for answer in &answers {
                criterion::black_box(markdown_projection(answer, MarkdownRenderMode::Final));
            }
        });
    });
    c.bench_function("tui/blocks_find_887k", |bencher| {
        bencher.iter(|| {
            let total: usize = projections
                .iter()
                .map(|projection| find(projection, criterion::black_box("parsed")).len())
                .sum();
            criterion::black_box(total);
        });
    });
}

#[cfg(not(feature = "render-blocks"))]
fn render_blocks(_: &mut Criterion) {}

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
    targets = markdown_and_compaction_helpers, render_blocks, session_operations
}
criterion_main!(benches);
