# TUI render blocks spike (ADR-0011)

Status: in progress — 2026-10-21 (spike done; width probe and ADR decision open)

## Goal

Answer whether [ADR-0011](../../docs/adr/0011-tui-render-blocks.md) holds:
assistant markdown, code, and tool output render as Render Blocks laid out
into ratatui lines on Surfaces, without borders, and every line maps its
content columns to the block's Text Projection, so that selection, copy, and
search can be built on it, without regressing the 2026-10-19 performance
baselines. The result is a go/no-go recorded here and an accept or reject of
the ADR. Selection, copy, and search themselves ship in the later phases
below.

## Scope

- In: a new `apps/tui/src/render/` module (document, projection, lines,
  width, layout, surface, overlay) behind a `render-blocks` Cargo feature;
  `AssistantToken` (markdown and code), `ToolSuccess`, and `ToolError`
  entries; Surface theme tokens; headless copy and find over projections; the
  highlight overlay; benches, replay tests, and a terminal width probe.
- Out: user, thought, footer, and separator entries (they keep the old
  path); mouse handling, clipboard access, the search bar, and config keys
  (phases P2 to P4); wiring Terminal Width Profile detection into startup;
  removing the old per-entry path; daemon-owned sessions; modes becoming
  overlays. Default builds behave exactly as today.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/Cargo.toml` | `render-blocks` feature (off by default); `[[example]]` for the width probe |
| `apps/tui/src/lib.rs` | `#[cfg(feature = "render-blocks")] mod render;` |
| `apps/tui/src/render/mod.rs` | Module root and the `RenderBlock { id, kind, revision }` type |
| `apps/tui/src/render/document.rs` | `ChatEntry` → Render Blocks; markdown split into top-level segments by reusing `markdown/blocks.rs` |
| `apps/tui/src/render/projection.rs` | Text Projection per block revision: markdown text without markers, code verbatim, table cells separated by tabs |
| `apps/tui/src/render/lines.rs` | `RenderedLine { line: Line<'static>, segments: Vec<Segment { columns, text }> }` |
| `apps/tui/src/render/width.rs` | `TerminalWidthProfile` (`PerCluster`, `PerCodePoint`) and the display normalization each one needs, using the grapheme rules from `markdown/wrap.rs` |
| `apps/tui/src/render/layout.rs` | Markdown, code, and tool-output layout into `RenderedLine`s with segments; cache keyed by `(id, revision, width, profile)` |
| `apps/tui/src/render/surface.rs` | Background fill, padding, header, accent bar, all outside segments |
| `apps/tui/src/render/overlay.rs` | Projection ranges → segment columns; highlight painting with `Buffer::set_style`; headless `copy_text(selection)` and `find(query)` over projections |
| `apps/tui/src/theme.rs` | `surface.{code,tool,tool_error}` tokens with 256-color fallbacks |
| `apps/tui/src/view/chat.rs` | Under the feature, draw the three block kinds from the render module with `set_line` inside the existing virtual layout, then the overlay pass |
| `apps/tui/src/markdown/{code,blocks,wrap}.rs` | Expose the highlight-span, block-split, and grapheme helpers as `pub(crate)` where needed; no behavior change |
| `apps/tui/benches/phase0.rs` | Transcript draw benches for both paths (warm redraw, streaming frames, scroll, resize, redraw with a full-viewport selection); projection build and `find` over the 450-entry corpus |
| `apps/tui/examples/width_probe.rs` | Sends DECRQM `?2027` and XTVERSION, prints the answers and how wide `▶️`, a keycap (U+0031 U+FE0F U+20E3), a ZWJ family sequence (U+1F468 U+200D U+1F469 U+200D U+1F467), and `漢` render |

## Behavior and compatibility

None in default builds. With `--features render-blocks`, code blocks and
tool output drop their borders and render on Surfaces. No wire, persisted,
public API, config, or CLI change.

## Tests

- Success: the projection invariant holds for every corpus block at widths
  20 to 200 — each segment displays its projection slice grapheme for
  grapheme, segments are ordered and do not overlap, and no chrome column is
  inside a segment.
- Success: a selection from mid-paragraph into a code Surface copies the
  paragraph with soft wraps joined and hard breaks kept, then the code
  exactly, with no padding or header text; the same selection copies the
  same text at widths 40 and 100.
- Success: `find` is smart-case, finds a match in a block that was never laid
  out, and laying that block out gives highlight columns covering exactly the
  match; the overlay changes only those cells (buffer comparison).
- Success: layout of every streamed prefix of the corpus equals a full layout
  of that prefix, and finished segments are not laid out again (cache-hit
  count).
- Success: `terminal_model` replay of a scrolled transcript containing the
  `▶️` fixture from `scrolling_past_emoji_keeps_every_row_on_both_kinds_of_terminal`
  matches the expected rows on `PerCluster` and `PerCodePoint` through the
  new path.
- Success: a code Surface has no `▏`, `▕`, or box-drawing glyphs, shows the
  language in its header, and its highlight spans equal today's.
- Failure: a grapheme wider than the remaining row wraps to the next row
  instead of overflowing; a zero-width input produces no lines; a selection
  whose end lies in a removed block is clamped, not a panic; an empty query
  finds nothing.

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
| Warm redraw with a full-viewport selection | within the same 10% |
| Projection invariant | holds for every corpus block at every tested width |
| Copy and find | the copy and find tests above pass |
| Replay on both profiles | every row as expected |
| Prefix layout equivalence | holds on the whole corpus |
| Width probe | answers recorded for every listed terminal; profile choice is unambiguous for each |
| Projection build and memory for the 450-entry session | measured and recorded (sets the P3 budget) |
| Code size | the three block kinds need less code in `render/` than in today's `view/chat/tool_calls.rs` and `markdown/code.rs` paths they replace |

If width mismatches remain that normalization and `WidthGuardBackend` cannot
hide, record them; ADR-0011 Decision 10 then calls for the cell-grid fallback
before acceptance.

## Later phases

Each phase gets its own plan and agreement before code. P1 starts only after
ADR-0011 is accepted; P2 and P3 need P1 (every block kind must have a
projection); P4 needs P2.

| Phase | Delivers | Main files |
|---|---|---|
| P1 Switch over | User, thought, footer, separator, and tool-call blocks move to Render Blocks; the feature becomes the default and is then removed; the old per-entry rendering and its caches are deleted | `view/chat.rs`, `view/chat/{messages,tool_calls}.rs`, `app/state.rs` |
| P2 Selection and copy | Per-pane selection anchored at `(block id, projection offset)`; drag with edge auto-scroll, double-click word, triple-click line, `Shift`+click extend; copy on release, `Ctrl+C` while a selection exists, `Ctrl+Shift+C`, `/copy` (last answer as markdown); a clipboard worker that tries the platform tool (`wl-copy`, `xclip`, `xsel`, `pbcopy`, Windows), fills the tmux buffer inside tmux, and sends OSC 52 over SSH or as the fallback, then names the path in the status line; `[mouse] mode`, `[copy] on_select`, `[copy] clipboard` in `tui.toml` and `/preferences`; `tui.toml` saving keeps sections it does not own | `render/overlay.rs`, `update/chat.rs`, `model/chat/`, `app/config.rs`, new `clipboard` module |
| P3 Search | `Ctrl+F` search bar in place of the composer (draft kept); smart-case literal matching over cached projections; `current/total`; `Enter`/`↓` next, `Shift+Enter`/`↑` previous, `Esc` closes; a match inside a collapsed block expands it; visible matches highlighted, the current one distinctly; per-pane state | `render/overlay.rs`, `update/chat.rs`, `model/chat/input.rs`, `view/chat.rs` |
| P4 Reach | `/export` writes the transcript to `$PAGER` or a file; `mouse.mode = "scroll"` and `"off"` behaviors; optional keyboard selection in a transcript mode (`Ctrl+O`: `j`/`k`, `v` start, `y` copy, `/` search, `n`/`N`) | `update/chat.rs`, `model/chat/input.rs`, `runtime.rs` |

P2 tests: a selection survives resize, streaming, and scrolling; copied text
equals the projection slice; `Ctrl+C` copies with a selection and keeps its
current meaning without one; OSC 52 payload encoding; clipboard path chosen
per environment (local, tmux, SSH) with a fake environment; saving render
preferences keeps the `[mouse]` and `[copy]` sections. P3 tests: matches in
blocks never laid out; navigation wraps at both ends; highlight columns at
several widths; collapsed blocks expand; the draft is restored; the first
search on the 450-entry session stays within the budget the spike sets.

Out of scope in every phase: mouse selection inside the composer, regex or
cross-session search, an inline scrollback rendering mode, daemon-owned
sessions, and modes becoming overlays.

## Risks and rollback

- Some markdown may resist the projection invariant (links that also show a
  URL, footnotes, HTML blocks rendered as markdown). Such text is either in
  the projection exactly as displayed or treated as chrome; the property test
  finds the cases.
- Per-code-point normalization may not cover every sequence (skin tones,
  flags); the width guard stays, and leftovers are recorded for Decision 10.
- Projections add memory roughly the size of the transcript text; measured
  on the 450-entry session.
- Some terminals may not answer DECRQM or XTVERSION; record that and use env
  signals, which is a finding, not a failure.
- Rollback: everything is behind an off-by-default feature; drop the feature
  and `render/` if the spike is a no-go.

## Approvals needed

- Spike: none. No new dependencies, deletions, renames, persisted schemas,
  or config keys. Accepting ADR-0011 after the spike is the user's decision.
- P1: deleting the old per-entry rendering files and caches.
- P2: the new `tui.toml` keys (additive and optional, reviewed under
  rules/compatibility.md); base64 for OSC 52, either a direct `base64`
  dependency (already in `Cargo.lock` transitively) or a small local encoder;
  the Windows clipboard path, either `windows-sys` clipboard features or
  PowerShell `Set-Clipboard`.

## Progress log

- 2026-10-20 — ADR-0011 drafted (proposed) and this plan written. Next:
  agreement on this plan, then the spike.
- 2026-10-20 — Revised after comparing opencode, pi, Codex, and Claude Code,
  and at the user's request to include selection, copy, and search: blocks lay
  out to ratatui lines with segments over a Text Projection (the cell grid
  becomes a fallback); the spike adds headless copy and find and the highlight
  overlay; phases P1 to P4 deliver the switch-over, selection and copy,
  search, and the native-selection options. Next: agreement on this plan.
- 2026-10-21 — Spike done on `feat/tui-render-blocks-spike` (agreed
  2026-10-20: "go ahead with the spike"). `render/` lays out markdown and tool
  output into `RenderedLine`s with segments over a Text Projection; the view
  uses it for `AssistantToken`, `ToolSuccess`, and `ToolError` under
  `render-blocks`. Default builds are unchanged; the gate passed (10 steps),
  and with the feature 517 bin tests pass (17 new in `render/`).

  Go criteria:

  | Check | Result |
  |---|---|
  | Frame probe, medians of 3 alternating release runs (`render_probe`, 451 entries, 880 KB, 140x45) | first draw 21.4 → 20.5 ms, warm redraw p50 637 → 592 µs, scroll p50 696 → 673 µs, resize 5.74 → 6.08 ms (+6%), stream p50 783 → 767 µs: all within 10% |
  | Warm redraw with a full-viewport selection | viewport draw 76 → 86 µs (+10 µs, about 1.6% of a frame) |
  | Projection invariant | holds at widths 20 to 200, both profiles |
  | Copy and find | pass |
  | Replay on both profiles | pass |
  | Prefix layout equivalence | pass |
  | Width probe | not run: needs each terminal (`cargo run -p koteli --example width_probe`) |
  | Projection build, 887 KB | 37.9 ms for all 1,811 answers (about 21 µs each); 742 KB of projections; `find` over all 1.14 ms |
  | Code size | not met: 1,120 lines in `render/` against 1,024 in the paths it replaces (`markdown/{mod,blocks,wrap}.rs`, the code pane), plus 144 for selection, copy, and search; the old path is deleted only in P1 |

  Benches (`cargo bench ... -- "tui/(markdown|blocks)"`, warm line cache):
  final large 3.40 → 0.56 ms, restore 32 answers 5.10 → 2.82 ms, stream
  6.01 → 5.90 ms, resize 32 answers 3.00 → 2.97 ms.

  Findings and deviations:
  - Space-filled Surface backgrounds cost +11–12% on warm redraw, scroll,
    and stream frames; `RenderedLine::fill` paints the background past the
    text with `Buffer::set_style` instead (−7%, −3%, −2% after).
  - The first layout cost +69% on resize: a `Vec` per grapheme in wrapping
    and two allocations per cell. Wrapping now breaks only where a source
    grapheme starts, and cell symbols borrow ASCII from a static table.
  - A per-code-point layout split a ZWJ family across rows; wrapping keeps a
    source grapheme's cells together. Emoji modifier sequences (`👍🏽`)
    still differ there: the known gap for ADR-0011 Decision 10.
  - The emoji replay test diffed `TestBackend`'s patched buffer, which keeps
    stale symbols under wide glyphs; `draw_pane` now returns the rendered
    frame, the base the real `Terminal` diffs against. The old path passes
    it too.
  - Surface colors come from existing theme colors (`code_bg`, `surface`,
    `success`, `error`) instead of new `Theme` fields, which would change the
    saved custom-theme format.
  - Also touched: `app/state.rs` (`render_parts` and `fills` cache fields) and
    `view/chat/messages.rs` (`render_assistant_blocks`,
    `render_tool_output_block`). The overlay is benchmarked and tested but
    not drawn by the view, which has no selection yet (P2).
  - Tabs reach the projection as four spaces (`strip_terminal_controls`), so
    copied code has spaces, not tabs: a P2 decision.

  Next: run the width probe on each terminal, then decide whether to accept
  ADR-0011.
