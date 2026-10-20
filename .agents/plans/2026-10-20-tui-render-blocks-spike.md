# TUI render blocks spike (ADR-0011)

Status: draft — 2026-10-20

## Goal

Answer whether [ADR-0011](../../docs/adr/0011-tui-render-blocks.md) holds:
assistant markdown, code, and tool output render as Render Blocks laid out
into a cell grid with Surfaces and no borders, painted with layout-decided
widths, without regressing the 2026-10-19 performance baselines. The result
is a go/no-go recorded in this plan and an accept or reject of the ADR.

## Scope

- In: a new `apps/tui/src/render/` module (document, grid, width, layout,
  surface, paint) behind a `render-blocks` Cargo feature; `AssistantToken`
  (markdown and code), `ToolSuccess`, and `ToolError` entries; Surface theme
  tokens; benches, replay tests, and a terminal width probe.
- Out: user, thought, footer, and separator entries (they keep the old
  path); overlays, input, status bar; wiring Terminal Width Profile
  detection into startup; any config key; removing the old `Vec<Line>` path;
  daemon-owned sessions; modes becoming overlays. Default builds behave
  exactly as today.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/Cargo.toml` | `render-blocks` feature (off by default); `[[example]]` for the width probe |
| `apps/tui/src/lib.rs` | `#[cfg(feature = "render-blocks")] mod render;` |
| `apps/tui/src/render/mod.rs` | Module root and the `RenderBlock { id, kind, revision }` type |
| `apps/tui/src/render/document.rs` | `ChatEntry` → Render Blocks; markdown split into top-level segments by reusing `markdown/blocks.rs` |
| `apps/tui/src/render/grid.rs` | `BlockGrid`: rows of `GridCell { grapheme, style, width }` |
| `apps/tui/src/render/width.rs` | One width function per `TerminalWidthProfile` (`PerCluster`, `PerCodePoint`), using the grapheme rules from `markdown/wrap.rs` |
| `apps/tui/src/render/layout.rs` | Markdown, code, and tool-output layout into a `BlockGrid`; cache keyed by `(id, revision, width, profile)` |
| `apps/tui/src/render/surface.rs` | Background fill, padding, header, accent bar |
| `apps/tui/src/render/paint.rs` | Copy visible grid rows into `Buffer`, `ForcedWidth` on multi-cell graphemes |
| `apps/tui/src/theme.rs` | `surface.{code,tool,tool_error}` tokens with 256-color fallbacks |
| `apps/tui/src/view/chat.rs` | Under the feature, draw the three block kinds through `render::paint` inside the existing virtual layout |
| `apps/tui/src/markdown/{code,blocks,wrap}.rs` | Expose the highlight-span, block-split, and grapheme helpers as `pub(crate)` where needed; no behavior change |
| `apps/tui/benches/phase0.rs` | Transcript draw benches for both paths: warm redraw, streaming frames, scroll, resize |
| `apps/tui/examples/width_probe.rs` | Sends DECRQM `?2027` and XTVERSION, prints the answers and how wide `▶️`, a keycap (U+0031 U+FE0F U+20E3), a ZWJ family sequence (U+1F468 U+200D U+1F469 U+200D U+1F467), and `漢` render |

## Behavior and compatibility

None in default builds. With `--features render-blocks`, code blocks and
tool output drop their borders and render on Surfaces. No wire, persisted,
public API, config, or CLI change.

## Tests

- Success: a `BlockGrid`'s cell widths sum to the grid width on every row,
  for each profile, across the corpus (emoji, keycaps, ZWJ, flags, CJK,
  tabs).
- Success: layout of every streamed prefix of the corpus equals a full
  layout of that prefix, and finished segments are not laid out again
  (cache-hit count).
- Success: `terminal_model` replay of a scrolled transcript containing the
  `▶️` fixture from `scrolling_past_emoji_keeps_every_row_on_both_kinds_of_terminal`
  matches the expected rows on `PerCluster` and `PerCodePoint`.
- Success: a code Surface has no `▏`, `▕`, or box-drawing glyphs, shows the
  language in its header, and its highlight spans equal today's.
- Failure: a grapheme wider than the remaining row wraps to the next row
  instead of overflowing; a zero-width input produces an empty grid.

## Verification

```sh
cargo check -p koteli --all-targets --features render-blocks
cargo test -p koteli --features render-blocks
cargo test -p koteli                     # default path unchanged
cargo bench -p koteli --features phase0-bench,render-blocks --bench phase0
python .agents/skills/verify-change/scripts/gate.py
```

Manual: seed the 450-entry session (`scripts/seed_tui_markdown_session.py`),
run the TUI with and without `render-blocks`, and compare `RenderMetrics`
p50 and p99 for redraw, streaming, scroll, and resize. Run the width probe on
kitty, ghostty, foot, alacritty, WezTerm, tmux, and Windows Terminal, and look
at the `▶️` session on each while scrolling.

Go criteria (all must hold):

| Check | Threshold |
|---|---|
| Warm redraw, streaming p50, scroll p50, resize, restored first draw | no more than 10% worse than the 2026-10-19 baselines (0.72 ms, 1.8 ms, 0.76 ms, 6 ms, 20 ms) |
| Replay on both profiles | every row as expected |
| Prefix layout equivalence | holds on the whole corpus |
| Width probe | answers recorded for every listed terminal; profile choice is unambiguous for each |
| Code size | the three block kinds need less code in `render/` than in today's `view/chat/tool_calls.rs` and `markdown/code.rs` paths they replace |

## Risks and rollback

- `ForcedWidth` combined with `WidthGuardBackend` may double-handle trailing
  cells. The replay test catches it; fall back to blanking in paint only.
- Some terminals may not answer DECRQM or XTVERSION; record that and use env
  signals, which is a finding, not a failure.
- Per-cell grids use more memory than `Line`s; measure on the 450-entry
  session and record it.
- Rollback: everything is behind an off-by-default feature; drop the feature
  and `render/` if the spike is a no-go.

## Approvals needed

None: no new dependencies, deletions, renames, persisted schemas, or config
keys. Accepting ADR-0011 after the spike is the user's decision.

## Progress log

- 2026-10-20 — ADR-0011 drafted (proposed) and this plan written. Next:
  agreement on this plan, then the spike.
