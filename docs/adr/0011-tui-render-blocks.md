---
title: "ADR-0011: TUI Transcript Renders Retained Blocks onto a Cell Grid"
tags: [adr, decision, tui, rendering, markdown, terminal]
related: [../agents/interaction-model.md, ../agents/conversational-agent.md, 0005-daemon-owned-agent-loop.md]
glossary: [Render Block, Surface, Terminal Width Profile]
priority: recommended
reading_order: 11
---

# ADR-0011: TUI Transcript Renders Retained Blocks onto a Cell Grid

Status: **Future proposed decision, not yet accepted** as of 2026-10-20. It is
accepted or rejected on the result of the spike in
[`.agents/plans/2026-10-20-tui-render-blocks-spike.md`](../../.agents/plans/2026-10-20-tui-render-blocks-spike.md).

**Date:** 2026-10-20

## Context

The TUI chat transcript (`apps/tui`) is drawn by view functions that build
ratatui `Line`s for each `ChatEntry` and cache them per entry
(`ChatEntryRenderCache`, `ChatPaneRenderState` in `app/state.rs`). The
2026-10-19 rework ([plan](../../.agents/plans/2026-10-19-tui-markdown-rework.md))
added a per-line syntect cache, a top-level markdown block cache, and a
virtual transcript with an anchored scroll. Measured on a 450-entry session
(release build), it is already fast: warm redraw 0.72 ms, streaming p50
1.8 ms, scroll p50 0.76 ms, resize 6 ms, restored first draw 20 ms.

What is wanted next is a richer look with a simpler structure, which the
line-based structure resists:

- **Rich output is styled line by line.** Code blocks draw a top label and
  `▏`/`▕` side borders (`markdown/code.rs`); tool output draws its own copy
  of the same frame (`view/chat/tool_calls.rs`). A per-kind background,
  padding, or header has to be rebuilt in each widget.
- **The view files carry layout, caching, and styling together.**
  `view/chat.rs` (3.3k lines) and `view/chat/tool_calls.rs` (2.8k lines) mix
  them, and every caller must bump the right cache generation.
- **Terminals disagree with the app on grapheme widths.** ratatui and the
  wrapper in `markdown/wrap.rs` agree that `▶️` is two cells; kitty and
  ghostty draw two, wcwidth-style terminals (tmux, screen, alacritty) draw
  one. `runtime/width_guard.rs` repairs the output after the fact; nothing
  chooses widths for the terminal in use.

## Decision

1. **The transcript is a document of Render Blocks.** Each `ChatEntry`
   becomes one or more Render Blocks `{ id, kind, revision }` (markdown
   segment, code, tool call, tool output, user message, thought, error,
   footer). A block is the unit of caching, layout, and invalidation; its
   revision changes when its content, collapsed state, or theme changes.
2. **Layout turns a block into a cell grid once per width.** A block's
   layout is a `BlockGrid`: rows of cells holding a grapheme, a style, and
   the width layout chose for it. It is cached by `(id, revision, width,
   Terminal Width Profile)`. A finished block is never laid out again at the
   same width; a streaming answer re-lays out only its unfinished tail, using
   the top-level split that `markdown/blocks.rs` already performs. The syntect
   line cache is reused unchanged.
3. **Widths are decided once.** Layout measures every grapheme through one
   width module under the active Terminal Width Profile. Paint writes cells
   into `ratatui::buffer::Buffer` directly, setting
   `CellDiffOption::ForcedWidth` on multi-cell graphemes so ratatui's diff
   uses the layout's width instead of measuring again. The transcript no
   longer goes through `Paragraph` or `Line`.
4. **Surfaces replace borders.** A Surface fills a block's full width with a
   background, adds one column of padding on each side, and may carry a
   dimmed header line and a one-column accent bar. No box-drawing glyphs.
   Code blocks keep today's highlighting and wrapping on a code Surface with
   the language in the header. Tool output, user messages, thoughts, and
   errors each get their own Surface; a tool's accent shows pending, success,
   or error. Assistant prose stays on the default background. The theme gains
   `surface.{user,code,tool,tool_error,thinking}` tokens with 256-color
   fallbacks.
5. **The Terminal Width Profile is detected, not assumed.** At startup the
   TUI picks per-cluster or per-code-point widths from DECRQM `?2027`
   (grapheme cluster mode), XTVERSION, and `TMUX`, `STY`, and
   `TERM_PROGRAM`, the signals opentui uses. `WidthGuardBackend` stays as the
   safety net. A user override is a new config key and needs its own
   compatibility review; it is not part of this decision.
6. **ratatui stays as the frame buffer, diff, and backend.** crossterm, the
   CSI 2026 synchronized output in `runtime.rs`, the alternate screen, and the
   virtual-scroll anchor logic in `view/chat/transcript.rs` are kept. Other
   widgets (input, status bar, overlays) keep using ratatui widgets until each
   one moves.

## Rationale

- **One place per concern.** Content lives in the document, geometry in
  layout, color in Surfaces, and widths in one module, so a rich block is a
  layout function, not a widget with its own cache.
- **Cost stays proportional to change.** A frame costs the visible rows
  plus the blocks whose revision changed, as it does today, but the
  invariant is structural instead of maintained by each caller.
- **Width bugs get a root fix.** Choosing widths for the terminal in use
  removes the class of bug that the width guard patches.
- **No rewrite of what works.** ratatui's diff and backend, the highlight
  cache, the block split, and the scroll anchor are reused.

## Consequences

- `view/chat.rs`, `view/chat/messages.rs`, and `view/chat/tool_calls.rs`
  shrink to building Render Blocks; their `Vec<Line>` rendering is removed
  once every block kind has moved.
- Copying text no longer picks up border glyphs; Surface padding still adds
  trailing spaces, which a copy mode must strip.
- Backgrounds show a ragged right edge whenever a width is wrong, so width
  errors become visible instead of silent.
- Startup sends terminal queries and must not block when a terminal never
  answers (a short timeout, then a per-code-point default).
- Snapshot tests that assert border glyphs change.

## Alternatives considered

### 1. Move to OpenTUI (TypeScript with a Zig core)

Same model (double-buffered cells and a diff) in another language, behind an
FFI boundary and a Bun runtime, splitting a Rust workspace. Rejected.

### 2. Inline rendering into terminal scrollback, as pi does

Simplest scrolling and native selection, but printed output cannot change:
no collapsing a tool call afterwards, no overlays, weak resize. Rejected
because the UI should stay rich.

### 3. Keep `Vec<Line>` and add backgrounds per widget

Smallest change, but it repeats the Surface in every widget and keeps width
measured by ratatui at draw time. Rejected.

### 4. tree-sitter highlighting

More accurate, but per-language grammar crates and a C toolchain; syntect's
line state already suits streaming. Kept as a later option.

### 5. A general layout engine (taffy)

The transcript is a vertical stack and overlays are rectangles. Not needed.

## Verification

Before acceptance, the spike must show, against the 2026-10-19 baselines:

- Warm redraw, streaming p50, scroll p50, resize, and restored first draw
  regress by no more than 10% (`cargo bench -p koteli --features
  phase0-bench --bench phase0` plus the probe).
- `runtime/terminal_model.rs` replays a scrolled transcript with `▶️`,
  keycaps, ZWJ sequences, and CJK on both per-cluster and per-code-point
  terminals with every row as expected.
- Markdown laid out on every streamed prefix of the corpus equals a full
  layout of that prefix.
- DECRQM `?2027` and XTVERSION answers are recorded for kitty, ghostty,
  foot, alacritty, WezTerm, tmux, and Windows Terminal.

## Related documents

- [Interaction Model](../agents/interaction-model.md)
- [Conversational agent](../agents/conversational-agent.md)
- [ADR-0005: Daemon-Owned Agent Loop](0005-daemon-owned-agent-loop.md)
