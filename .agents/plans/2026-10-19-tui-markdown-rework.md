# TUI markdown and transcript rendering rework

Status: in progress — 2026-10-19

## Goal

Chat transcripts render without frame stalls at any length, assistant code is
highlighted while it streams, restored sessions show their whole history without
the 8-entry "↑ older" window, and markdown that LLMs commonly emit (`Vec<String>`,
HTML blocks, half-streamed tables) renders as written.

## Findings (measured 2026-10-19, release build)

| Message | Final render (syntect) | Streaming render (plain code) |
|---|---|---|
| 3.3 KB | 4.5 ms | 0.47 ms |
| 13 KB | 16.9 ms | 1.9 ms |
| 33 KB | 42.3 ms | 4.6 ms |

- Every frame re-renders the whole streaming message: 13 KB streamed in 60-byte
  frames costs 205 ms of CPU in total (quadratic). The Final re-render at stream
  end is a single 17–42 ms frame.
- `RESTORED_TRANSCRIPT_BATCH_SIZE = 8` (`model/chat/session.rs`) hides the first
  render cost behind the "↑ older" window.
- `SessionStore::append_chat_message` reads, validates, and rewrites the whole
  `messages.jsonl` on the UI thread for every message.
- Inline HTML stripping turns `Vec<String>` into `Vec`; HTML blocks print their
  markdown literally; a table header shows as raw pipes until its delimiter row arrives.

Reference design: opentui (`packages/core/src/renderables/{markdown-parser,Markdown,Code}.ts`)
reuses unchanged top-level tokens and re-lexes only the tail (last 2 blocks
unstable), highlights code in a worker with snapshot ids while showing the last
result, renders unknown inline HTML as text, and culls the scroll viewport.

## Steps

| Step | Change | Main files |
|---|---|---|
| P0 | Benchmarks for large Final renders, streamed prefixes, and restored transcripts; p99 draw time in the render metrics log | `apps/tui/benches/phase0.rs`, `apps/tui/src/runtime/schedule.rs` |
| P1 | Unknown inline HTML renders as text; HTML blocks render their contents as markdown; a streaming table header renders as a table before its delimiter row arrives | `apps/tui/src/markdown/{mod,sanitize}.rs` |
| P2 | Incremental top-level block parse with per-block cache, render worker with revision-checked results, per-line syntect state for streaming code | `markdown/*`, `view/chat.rs`, `view/chat/messages.rs`, `runtime.rs` |
| P3 | Virtualized transcript with height index and entry-anchored scroll; remove the 8-entry window | `view/chat.rs`, `model/chat/{mod,session,input}.rs` |
| P4 | Append-only `messages.jsonl` with torn-line recovery; session I/O off the UI thread | `session/{messages,persistence}.rs`, `app/chat/sync.rs` |

Each step is its own session with its own plan and agreement. P2 needs a plan
review before code (more than two files, behavior change). P4 changes how a
persisted file is written: ask before it and follow rules/compatibility.md.

## Approvals needed

- P0, P1: none (no dependencies, schema, or file deletions).
- P2: none expected (syntect stays; tree-sitter was considered and rejected
  because it needs per-language grammar crates and a C toolchain).
- P4: persisted write path change.

## Progress log

- 2026-10-19 — Investigation and opentui comparison done; P0 and P1 agreed.
- 2026-10-19 — P0 done. The `phase0-bench` library did not build on master
  (`session` called into `model`); `format_turn_footer` moved to `session`.
  `RenderMetrics` logs `p99_draw_us`. Baseline (`cargo bench -p koteli
  --features phase0-bench --bench phase0 -- tui/markdown`):
  `markdown_render_wrap` 344 µs, `markdown_final_large` 16.8 ms,
  `markdown_stream_prefixes` 24.8 ms, `markdown_restore_32_answers` 25.8 ms.
- 2026-10-19 — P1 done: `html_to_text` keeps unknown tags, HTML blocks
  re-render as markdown through a nested `Renderer` (`literal_html` stops
  recursion), `complete_streaming_table_header` reads only the last three
  lines. Benches unchanged (stream and restore p > 0.05). Gate passed (Linux).
  Next: P2 plan.
