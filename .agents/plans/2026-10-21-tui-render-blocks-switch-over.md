# TUI render blocks switch-over (ADR-0011 P1)

Status: complete — 2026-10-22 (P1a–P1d done)

## Goal

Every transcript entry renders as Render Blocks, the `render-blocks`
feature is gone, and the old per-entry renderer is deleted, so P2
(selection and copy) and P3 (search) can build on one path. Each entry's
cache holds its `RenderedLine`s and Text Projection, not bare `Line`s.

## Scope

- In: user messages, thoughts, response footers, separators, and tool calls
  (heading, output, write and edit previews, diffs) as Render Blocks; the
  entry cache keeping `BlockLayout`; removing the feature and the old path.
- Out: selection, copy, and search UI (P2, P3); Terminal Width Profile
  detection at startup (after the width probe results, P1d below); overlays,
  input, status bar; daemon-owned sessions.

## Steps

Each step is its own commit and keeps the gate green; the feature stays
until P1c.

| Step | Change | Main files |
|---|---|---|
| P1a | User messages, thoughts (markdown through `MarkdownLayoutCache`), footers, and separators as Render Blocks; the entry cache stores `BlockLayout` (lines, fills, projection) instead of `lines` plus `fills` | `view/chat/messages.rs`, `view/chat.rs`, `app/state.rs`, `render/layout.rs` |
| P1b | Tool calls as Render Blocks: heading and toggle row, collapsed and expanded output on a tool Surface, write and edit previews on code Surfaces (replacing the bordered panes), diffs; toggle rows, hover, and detail hit areas keep working | `view/chat/tool_calls.rs`, `render/` |
| P1c | Remove the `render-blocks` feature; delete the old renderer and its caches: `markdown/blocks.rs`, the `Renderer` in `markdown/mod.rs`, the code pane and label helpers in `markdown/code.rs`, `render_assistant_message`, `render_labeled_plain_entry`, `ChatEntryRenderCache::markdown_blocks`; tests that assert border glyphs are rewritten for Surfaces | `markdown/`, `view/chat/`, `app/state.rs`, `Cargo.toml`, `benches/phase0.rs` |
| P1d | Terminal Width Profile detection at startup (DECRQM `?2027`, XTVERSION, env) once the width probe answers are recorded | `runtime.rs`, `render/width.rs` |

## Behavior and compatibility

From P1c the transcript looks different for everyone: code and tool output
sit on background Surfaces instead of borders, and a code block fills the
transcript width. `CHANGELOG.md` gets the entry in P1c. No wire, persisted,
config, or CLI change; saved custom themes keep loading (Surface colors
come from existing theme colors).

## Tests

- Success: every entry kind satisfies the projection invariant at several
  widths; toggling a tool call or thought changes only that entry's lines;
  hover and detail hit areas land on the same rows as before; the emoji
  replay passes on both profiles; `render_probe` stays within 10% of the
  spike's numbers.
- Failure: an empty tool output, an unknown tool action, and a zero-width
  pane render without panicking; a thought collapsed mid-stream keeps its
  heading.

## Verification

```sh
cargo test -p koteli --features render-blocks   # P1a, P1b
cargo test -p koteli                            # P1c onward
cargo test --release -p koteli --bin koteli render_probe -- --ignored --nocapture
cargo bench -p koteli --features phase0-bench --bench phase0
python .agents/skills/verify-change/scripts/gate.py
```

Manual: run the TUI on kitty and ghostty with a seeded session
(`scripts/seed_tui_markdown_session.py`), expand and collapse tool calls and
thoughts, stream an answer, resize.

## Risks and rollback

- `tool_calls.rs` (2.8k lines) holds most of the transcript's special cases;
  P1b is the largest step and may split further.
- Visual regressions in rows the old tests did not cover; the seeded session
  is the manual check.
- Rollback: P1a and P1b sit behind the feature; P1c is one revertible
  commit.

## Approvals needed

- P1c: deleting `markdown/blocks.rs` and the old renderer code listed above,
  and removing the `render-blocks` feature.
- P1d: none expected; a user override of the profile would be a new config
  key and needs its own review.

## Progress log

- 2026-10-21 — ADR-0011 accepted, lessons L3 and L4 approved, this plan
  drafted. Next: agreement on this plan, then P1a.
- 2026-10-21 — Plan agreed ("go ahead"). P1a done: under `render-blocks`
  every entry kind but tool calls lays out as Render Blocks (user prompts on
  a user Surface with the `> ` marker as chrome; thoughts through
  `MarkdownLayoutCache` with the heading as chrome and the body in the
  projection even when collapsed; footers selectable; separators chrome);
  tool calls draw their old lines as chrome. The entry cache keeps
  `meta: Vec<LineMeta>` and `projection` beside `lines`, replacing `fills`.
  Footer parsing moved to a shared `footer_pieces`. Tests: 521 pass with the
  feature (4 new), the gate passed. Probe medians of 3 against the spike:
  first draw 21.5 ms (+5%), warm 616 µs (+4%), scroll 664 µs (−1%), resize
  5.83 ms (−4%), stream 792 µs (+3%). Thought headings and Surfaces still
  overflow panes under 20 and 4 columns, as the old path does; ratatui
  clips them. Next: P1b, tool calls.
- 2026-10-21 — P1b done: tool calls lay out as Render Blocks under the
  feature. The tool builders now return `ToolPart`s (rows, fenced code,
  numbered code, markdown) that both paths draw: the old path exactly as
  before (500 default tests unchanged), the new one with the heading and
  toggle as chrome, code and markdown on Surfaces, `read_file` on a code
  Surface with line numbers as chrome, and other rows (command, grep, file
  tree, diffs, errors) as selectable text through `BlockLayout::text_lines`
  (a wrapped row copies with a newline at the wrap). A running heading
  redrawn in place realigns the line metadata. Tests: 525 with the feature
  (4 new), the gate passed; probe warm 586 µs, scroll 646 µs, stream
  785 µs, first draw 21.1 ms, resize 5.42 ms. The gate does not build the
  `render-blocks` feature; clippy and tests ran with it by hand. Next: P1c,
  which needs approval to delete the old renderer.
- 2026-10-21 — P1c done (deletions approved: "yes"). The `render-blocks`
  feature is gone and Render Blocks are the only transcript path. Deleted:
  `markdown/blocks.rs`, the `Renderer` and `render_markdown` in
  `markdown/mod.rs`, the code-pane, label, and line-wrap helpers in
  `markdown/{code,wrap,table}.rs`, the old user, assistant, thought, and
  footer renderers, and the boxed tool code panes; `markdown_blocks` left the
  entry cache. Tables keep striped rows (added to the walker). 24 markdown
  behavior tests moved to `render/markdown_tests.rs`, the sanitizer test to
  `markdown/sanitize.rs`, and border tests were rewritten for Surfaces. The
  old markdown benches went; `blocks_*` remain. CHANGELOG and
  `docs/agents/interaction-model.md` updated. Gate passed; 504 bin tests;
  clippy clean with and without `phase0-bench` (the bench library's old
  unused-import warning went with the dead code). Probe medians of 3: first
  draw 21.3 ms, warm 593 µs, scroll 653 µs, resize 5.57 ms, stream 750 µs,
  each equal or better than the old renderer. Benches: final large 0.51 ms,
  stream 5.53 ms, restore 32 answers 2.53 ms, resize 32 answers 2.50 ms.
  Next: P1d once the width probe answers are recorded, then P2.
- 2026-10-22 — P1d done on `feat/tui-width-profile`, with the profile
  measured at startup instead of inferred; see
  [`2026-10-22-tui-width-profile.md`](2026-10-22-tui-width-profile.md).
