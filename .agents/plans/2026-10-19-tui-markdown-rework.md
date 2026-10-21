# TUI markdown and transcript rendering rework

Status: in progress — 2026-10-21 (P0–P3 and P4a done; P4b deferred)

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

### Second pass (2026-10-19, release build, 450-entry / 887 KB restored session, 140x45)

| Measurement | Result |
|---|---|
| syntect init (first highlighted render) | ~47 ms |
| Final render of one 6 KB answer (40-line Rust block) | 24.6 ms, of which plain markdown is 0.9 ms |
| Restored session first draw, 8-entry window | 75–130 ms |
| Same session, whole history (`visible_entry_start = 0`) | 3.8 s |
| Warm redraw with no change (whole history) | 0.74 ms |
| Streaming 11 KB in 60-byte chunks, plain code | 202 frames, p50 2.0 ms, total 0.4 s |
| Final re-render at stream end | 50–58 ms single frame |
| `append_chat_message` on the 887 KB session | 1.7 ms |

- Syntax highlighting is ~96% of render cost, so the 8-entry window exists to
  hide a multi-second first draw. Removing it alone would freeze the UI.
- Streaming code is plain by design (`MarkdownRenderMode::Streaming` in
  `render_code_block`); highlight appears only at the Final re-render.
- Any width change (resize, split, sidebar) re-renders every revealed entry
  synchronously: after scrolling to the top of a long session, a resize costs
  the full-history first draw again.
- Scrollbar: `max_scroll` counts only the revealed window, so the thumb
  measures the last 8 entries. Dragging it to the top does not reveal older
  entries (only `scroll_up` at row 0 does), and PageUp/PageDown move 2 rows.
- `▶️` (U+25B6 U+FE0F): ratatui and our wrapper agree on 2 cells. Terminals
  do not: kitty and ghostty draw 2; wcwidth-style terminals (tmux, screen,
  foot's default, alacritty, WezTerm's default `unicode_version`) draw 1, so the
  skip cell keeps a stale glyph. A text-default symbol a terminal draws wide
  (ambiguous-width setting) shifts the rest of the row instead. koteli does no
  terminal width detection.
- Session append I/O is not a measurable stall at this size; P4 drops in priority.

opentui width handling (`packages/native/src/terminal.zig`, `renderer.zig`):
DECRQM `?2027` plus XTVERSION and env (`TMUX`, `STY`, `TERM_PROGRAM`) pick a
`wcwidth` or `unicode` width table; kitty gets OSC 66 explicit widths; tmux,
screen, and alacritty get an explicit cursor move after each grapheme cluster.

Reference design: opentui (`packages/core/src/renderables/{markdown-parser,Markdown,Code}.ts`)
reuses unchanged top-level tokens and re-lexes only the tail (last 2 blocks
unstable), highlights code in a worker with snapshot ids while showing the last
result, renders unknown inline HTML as text, and culls the scroll viewport.

## Steps

| Step | Change | Main files |
|---|---|---|
| P0 | Benchmarks for large Final renders, streamed prefixes, and restored transcripts; p99 draw time in the render metrics log | `apps/tui/benches/phase0.rs`, `apps/tui/src/runtime/schedule.rs` |
| P1 | Unknown inline HTML renders as text; HTML blocks render their contents as markdown; a streaming table header renders as a table before its delimiter row arrives | `apps/tui/src/markdown/{mod,sanitize}.rs` |
| P1.5 | Wide-grapheme guard in a backend wrapper: before a non-ASCII grapheme, blank its skip cell, then move the cursor explicitly past it; optional `ui.unicode_width = auto\|unicode\|wcwidth` that drops U+FE0F after text-default symbols under `wcwidth` | `runtime.rs` (backend), `markdown/sanitize.rs` |
| P2 | Incremental top-level block parse with per-block cache, render worker with revision-checked results, per-line syntect state for streaming code | `markdown/*`, `view/chat.rs`, `view/chat/messages.rs`, `runtime.rs` |
| P3 | Virtualized transcript with height index (estimated for unrendered entries) and entry-anchored scroll; remove the 8-entry window; scrollbar and drag span the whole transcript; PageUp/PageDown move a page; resize re-lays out only near the viewport | `view/chat.rs`, `model/chat/{mod,session,input}.rs` |
| P4 (low priority: 1.7 ms measured) | Append-only `messages.jsonl` with torn-line recovery; session I/O off the UI thread | `session/{messages,persistence}.rs`, `app/chat/sync.rs` |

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
- 2026-10-19 — Second pass after user report (stale "older" history, scrollbar
  size, broken `▶️`, no streaming highlight, render delay). Findings and P1.5
  added above; P2 now also removes the stream-end hitch, P3 also fixes the
  scrollbar, paging, and resize freezes. Next: agree on P1.5 and the P2 plan.

## P1.5 and P2 detail (agreed 2026-10-19: "go ahead with P1.5 and P2")

P1.5 — `apps/tui/src/runtime/width_guard.rs` (new), `runtime.rs`:
`WidthGuardBackend` wraps the crossterm backend. A grapheme of more than one
code point (`▶️`, keycaps, ZWJ, flags, combining marks) is drawn in its own
backend run: its trailing cells are blanked first, then the grapheme, and the
next cell opens a new run so the backend moves the cursor explicitly. Single
code points (ASCII, CJK, plain emoji) keep the one-run fast path. No config key:
the `unicode|wcwidth` switch and U+FE0F stripping are deferred.
Tests: recorded run structure; a vt100 replay shows no stale cell.

P2 — `apps/tui/src/markdown/{code,mod}.rs`, `markdown/blocks.rs` (new),
`view/chat/messages.rs`, `view/chat.rs`, `app/state.rs`:
- Per-line highlight cache: complete code lines are keyed by a chained hash
  (syntax name, previous key, line) and store syntect's raw styles plus the
  parse and highlight state after the line, in a two-generation bounded cache.
  Streaming code is highlighted (the plain branch goes); each frame highlights
  only new lines; the stream-end, resize, and thought re-renders hit the cache.
- Block cache for assistant messages: one whole-document parse per render,
  split into top-level blocks; a block's lines are reused when its source,
  width, preceding-output flag, reference definitions, and theme revision
  match. Output equals `render_markdown` (property test over every prefix of a
  corpus). The cache lives on `ChatEntryRenderCache` and is dropped once the
  message renders Final.
Tests: equivalence on every streamed prefix; streaming code is highlighted;
cache-hit counts; existing markdown tests. Bench: `markdown_stream_prefixes`
and a new stream-end bench.
- 2026-10-19 — P1.5 done (`runtime/width_guard.rs`): run-structure and
  byte-order tests; vt100 sizes `▶️` as two cells, so it cannot stand in for a
  narrow terminal and the narrow-terminal effect is unverified on a real one.
- 2026-10-19 — P2 done. Line cache (`markdown/code.rs`, 8192 lines per
  generation) and block cache (`markdown/blocks.rs`, equal to `render_markdown`
  on every prefix of a corpus). Probe, 450-entry session: stream p50 2.0 → 1.8 ms
  with highlighting on, stream-end frame 50–58 ms → 0.98 ms, full-history resize
  3.8 s → 0.22 s; first draws unchanged (cold syntect, P3). Benches (warm line
  cache): `markdown_final_large` 3.1 ms (−81%), `markdown_restore_32_answers`
  4.6 ms (−82%), `markdown_stream_prefixes` 30.1 ms (+22%, no block cache, now
  highlighted), new `markdown_stream_blocks` 5.4 ms. An unfinished line over
  512 bytes stays plain until its newline arrives (syntect ~4 µs a byte would
  stall every frame of a streamed minified file). Gate passed (Linux).
  Next: P3 plan.

## P3 detail (agreed 2026-10-19: "go ahead with P3")

- Virtual layout in `view/chat.rs`: every entry gets a height each frame —
  exact when its cache is fresh, an O(text) estimate for an unrendered
  assistant answer (cached per key and width); other kinds render eagerly
  (cheap, no syntect). Entries intersecting the viewport are rendered, then the
  layout repeats until none in view is stale (each entry renders at most once
  a frame). `render_transcript` draws from prefix offsets, not cached lines.
- Scroll anchor (`ChatPaneRenderState::scroll_anchor`): the first fresh entry
  in view and its row relative to the viewport top. While the user has not
  scrolled since the last frame, scroll is re-derived from it, so estimates
  turning exact, resizes, and expansions above keep the visible rows still.
- The 8-entry window goes (`visible_entry_start`, `pending_history_prepend`,
  `reveal_older_transcript_entries`, "↑ older" title). Scrollbar, drag, and
  sticky header cover the whole transcript. PageUp/PageDown move a viewport
  minus two rows (`ChatModel::viewport_rows`).
- Highlight budget (`markdown/code.rs`): during a chat pane draw, syntect
  stops after 8 ms; the rest of that block shows plain, the block cache skips
  it, the entry is marked `highlight_pending` and re-rendered next frame (the
  runtime keeps frames coming while any pane has pending highlights). Plain and
  highlighted code wrap identically, so heights do not change.
- Syntect's ~47 ms load moves to a background thread at TUI start.
Tests: windowless restore renders only entries near the viewport; scrolling to
the top renders the head; anchor keeps the visible rows on estimate→exact and
resize; page keys; deferred highlight completes over frames; budgeted render
equals unbudgeted output once complete.
- 2026-10-19 — P3 done. Virtual layout with an anchor (`view/chat/transcript.rs`),
  estimates for unrendered answers, 8 ms highlight budget with pending
  re-renders, syntect prewarm thread, page keys. Probe (release, 450 entries):
  restore first draw 20 ms with the whole history (syntect load 32 ms moved off
  the UI thread), highlighting done after 3 more ~10 ms frames, scroll through
  cold history p50 0.76 ms / max 11.6 ms, resize 6 ms, warm redraw 0.72 ms,
  streaming unchanged (p50 1.8 ms). Remaining: P4 (low priority).
- 2026-10-21 — P4 split (agreed: "go ahead"). P4a done: chat messages append to
  `messages.jsonl` in one synced write, then the index updates; the log is the
  source of truth and each append recounts it, an index write failure after a
  durable append is logged instead of returned (the caller would re-send and
  duplicate), and a torn final line is skipped on load and backed up then cut
  on the next write. Compaction keeps its transaction. Bench
  `tui/session_append_887k` (884 KB log): tmpfs 5.52 → 1.18 ms, btrfs/NVMe
  10.1 → 2.75 ms; small-session append 4.39 → 2.05 ms on disk. The remainder is
  fsync (append, index, directory). P4b (session I/O off the UI thread) stays
  deferred: ~2–3 ms per message is now the cost it would remove.
