---
title: "ADR-0011: TUI Transcript as Render Blocks with Selection, Copy, and Search"
tags: [adr, decision, tui, rendering, markdown, terminal, selection, search]
related: [../agents/interaction-model.md, ../agents/conversational-agent.md, ../architecture/configuration.md, 0005-daemon-owned-agent-loop.md]
glossary: [Render Block, Text Projection, Surface, Terminal Width Profile]
priority: recommended
reading_order: 11
---

# ADR-0011: TUI Transcript as Render Blocks with Selection, Copy, and Search

Status: **Current — accepted decision; the renderer is built** as of
2026-11-11. Accepted on the spike in
[`.agents/plans/2026-10-20-tui-render-blocks-spike.md`](../../.agents/plans/2026-10-20-tui-render-blocks-spike.md):
frame times within budget and the projection, copy, search, and replay
checks passing. Two checks were open at acceptance: the terminal width probe
had not been run, and the spike's code was larger than the paths it replaces
until they are deleted. The renderer replaced the line renderer on
2026-10-21 and the old paths were deleted; selection and copy (decisions 5,
6, and 8 without `/export`) followed the same day, and search (decision 7)
on 2026-10-22, its first pass reading entries 8 ms a frame, and `/export`
and the keyboard transcript mode (P4) the same day. Terminal Width Profile
detection (P1d) followed on 2026-10-22, revising decision 9: the profile is
measured, not inferred. Revised on 2026-10-21:
an answer's code block fits its content, tables keep their box, and blocks
are inset with tool status at the right. Revised before acceptance on 2026-10-20:
blocks lay out to ratatui lines instead of a custom cell grid, and
selection, copy, and search were added.

**Date:** 2026-10-20

## Context

The TUI chat transcript (`apps/tui`) is drawn by view functions that build
ratatui `Line`s for each `ChatEntry`, cache them per entry
(`ChatEntryRenderCache`, `ChatPaneRenderState` in `app/state.rs`), and paint
them with `Buffer::set_line`. The 2026-10-19 rework
([plan](../../.agents/plans/2026-10-19-tui-markdown-rework.md)) added a
per-line syntect cache, a top-level markdown block cache, and a virtual
transcript with an anchored scroll. On a 450-entry session (release build) it
is fast: warm redraw 0.72 ms, streaming p50 1.8 ms, scroll p50 0.76 ms,
resize 6 ms, restored first draw 20 ms.

What is wanted next is a richer look with a simpler structure, plus the
reading tools other agent TUIs have:

- **Rich output is styled line by line.** Code blocks draw a top label and
  `▏`/`▕` side borders (`markdown/code.rs`); tool output draws its own copy
  of the same frame (`view/chat/tool_calls.rs`). `view/chat.rs` (3.3k lines)
  and `view/chat/tool_calls.rs` (2.8k lines) mix layout, caching, and
  styling, and every caller must bump the right cache generation.
- **No selection, copy, or search.** The TUI captures the mouse at startup
  (`runtime.rs`) but has no in-app selection, so a drag selects nothing
  unless the terminal's bypass modifier (usually `Shift`) is held; the
  terminal's own selection then copies padding and borders and stops at the
  viewport edge. There is no transcript search.
- **Terminals disagree with the app on grapheme widths.** ratatui and
  `markdown/wrap.rs` agree that `▶️` is two cells; kitty and ghostty draw
  two, wcwidth-style terminals (tmux, screen, alacritty) draw one.
  `runtime/width_guard.rs` repairs the output; nothing chooses widths for the
  terminal in use.

A source comparison on 2026-10-20 found that opencode, pi (since 1.0),
Codex, and Claude Code (for users who started on or after 2026-05-06) all
start in the alternate screen with an application-owned transcript and
in-app selection that copies on release, and keep inline scrollback
rendering only as an option. pi, Codex, and Claude Code also find text in
the transcript; opencode searches a message timeline instead. Codex builds
its transcript on ratatui 0.30 from retained history cells that return
`Line`s per width;
opencode and Claude Code use their own cell renderers because their runtimes
had none.

## Decision

1. **The transcript is a document of Render Blocks.** Each `ChatEntry`
   becomes one or more Render Blocks `{ id, kind, revision }` (markdown
   segment, code, tool call, tool output, user message, thought, error,
   footer). A block is the unit of caching, layout, and invalidation; its
   revision changes when its content, collapsed state, or theme changes.
2. **Every block has a Text Projection.** The projection is the block's
   width-independent plain text: what a reader sees, without chrome. Prose
   loses its markdown markers, code is exactly as written, and table cells are
   separated by tabs. It is computed once per revision. Selection, copy, and
   search work on projections, never on screen cells.
3. **Layout turns a block into lines with a text map, once per width.** A
   block's layout is a list of `RenderedLine`s: a ratatui `Line` plus
   segments mapping its content columns to byte ranges of the projection.
   Chrome (Surface padding, headers, accent bars, borders, gutters, list
   markers, wrap indents) lies outside every segment. Invariant: each segment
   displays its projection slice grapheme for grapheme. Layout is cached by
   `(id, revision, width, Terminal Width Profile)`; a finished block is never
   laid out again at the same width, and a streaming answer re-lays out only
   its unfinished tail, using the top-level split `markdown/blocks.rs`
   already performs. The syntect line cache is reused unchanged.
4. **Surfaces replace borders around code and output.** A Surface fills a
   block's width with a background, adds one column of padding on each side,
   and may carry a dimmed header line and a one-column accent bar, with no
   box-drawing glyphs. Code blocks keep today's highlighting and wrapping on
   a code Surface with the language in the header; an answer's code block is
   as wide as its longest line or label (at least 8 columns), as before.
   Blocks are inset rather than edge to edge: an answer's code blocks and
   tables sit 2 columns in from its prose, a tool's body 2 columns in under
   its heading, each a column short of the right edge and set apart by a
   blank row. A tool heading puts its status at the right. Tables keep their
   box-drawn border, separators, and header rule. Tool output, user messages, thoughts, and
   errors each get their own Surface; a tool's accent shows pending, success,
   or error. Assistant prose stays on the default background. The theme gains
   `surface.{user,code,tool,tool_error,thinking}` tokens with 256-color
   fallbacks.
5. **Selection is anchored in content.** A selection's ends are
   `(block id, projection offset)`, so it survives scrolling, streaming,
   resizing, and blocks leaving the virtual window. The mouse drags a
   selection (auto-scrolling at the viewport edges), double-click selects a
   word, triple-click a line, and `Shift`+click extends. Selection and search
   highlights are painted after the lines, with `Buffer::set_style` over the
   covered segment columns, so they never invalidate a layout.
6. **Copy takes the projection slice.** Soft wraps join, hard line breaks
   stay, and chrome is never copied. Copying happens on mouse release (on by
   default), on `Ctrl+C` while a selection exists, and on `Ctrl+Shift+C`
   where the keyboard protocol tells it apart; `/copy` copies the last answer's
   markdown source. Locally the TUI hands the text to the platform's
   clipboard tool, inside tmux it also fills the tmux buffer, and over SSH or
   without a tool it sends OSC 52. The status line names the path used,
   because an OSC 52 write is never acknowledged. Copying runs off the UI
   thread.
7. **Search finds matches in projections.** `Ctrl+F` replaces the composer
   with a search bar (the draft is kept). Matching is literal and smart-case
   (an uppercase letter makes it case-sensitive) over every block's
   projection, whether laid out or not, including collapsed tool output and
   thoughts, which expand when a match inside them becomes current. `Enter`
   or `↓` moves to the next match, `Shift+Enter` or `↑` to the previous, and
   `Esc` closes the bar; the bar shows `current/total`. Only the current
   match's block is laid out to scroll to it through the existing scroll
   anchor; visible matches are highlighted, the current one distinctly.
8. **Native selection stays reachable.** New optional `tui.toml` keys:
   `[mouse] mode = "full" | "scroll" | "off"` (`off` hands selection back to
   the terminal), `[copy] on_select`, and `[copy] clipboard = "auto" |
   "native" | "osc52"`, also editable from `/preferences`. `/export` writes
   the whole transcript to `$PAGER` or a file for the terminal's own tools.
9. **The Terminal Width Profile is measured, not assumed.** At startup, on
   the alternate screen, the TUI prints `▶️` and reads the cursor position
   back: an advance of 2 cells is per-cluster, 1 per-code-point; no answer
   gives the per-code-point default. *Revised 2026-10-22:* this replaced
   inferring the profile from DECRQM `?2027`, XTVERSION, and `TMUX`, `STY`,
   and `TERM_PROGRAM`. tmux 3.7c answers `?2027` as unsupported yet advances
   `▶️`, keycaps, ZWJ sequences, and flags 2 cells, so the env rule picked
   the wrong profile, and crossterm parses cursor reports but not the DECRPM
   or XTVERSION replies. Under a per-code-point profile layout normalizes
   the displayed grapheme (for example, it drops U+FE0F after a text-default
   symbol); projections keep the original text, so copies are exact.
   `WidthGuardBackend` stays as the safety net.
10. **ratatui stays.** Its buffer, diff, and backend, crossterm, the CSI 2026
    synchronized output, the alternate screen, and the scroll anchor in
    `view/chat/transcript.rs` are kept. A custom cell grid painted with
    `CellDiffOption::ForcedWidth` is the fallback, adopted only if the spike
    finds width mismatches that normalization and the guard cannot hide.

## Rationale

- **The model the field converged on.** Application-owned, full-screen
  transcripts with in-app selection are the default in all four compared
  agents, three of them also search the transcript, and Codex shows the
  model on ratatui at scale.
- **One mechanism for three features.** With projections, a selection is a
  range, a copy is a slice, and a search is a string find; none depends on
  width, scroll position, or what is laid out.
- **Cost stays proportional to change.** A frame costs the visible rows plus
  the blocks whose revision changed. Selection and search only repaint
  styles over drawn rows.
- **Width bugs get a root fix.** Choosing widths for the terminal in use
  removes the class of bug the width guard patches.
- **No rewrite of what works and no new library.** ratatui's line painting,
  the highlight cache, the block split, and the scroll anchor are reused;
  the clipboard path needs no new crate.

## Consequences

- `view/chat.rs`, `view/chat/messages.rs`, and `view/chat/tool_calls.rs`
  shrink to building Render Blocks; their per-entry rendering is removed once
  every block kind has moved.
- Every layout function must emit segments that satisfy the projection
  invariant; a property test checks it over the markdown corpus at many
  widths.
- Mouse capture stays on by default, so terminal-native selection needs the
  bypass modifier or `mouse.mode = "off"`; native selection still includes
  Surface padding.
- Copying depends on a clipboard tool or on the terminal allowing OSC 52;
  a failure is shown, never silent.
- The first search in a long session builds every projection; its cost is
  measured in the spike.
- `tui.toml` persistence must keep sections it does not own: today
  `persist_render_preferences_to` rewrites the file with only `[render]`.
- Startup sends terminal queries and must not block on a terminal that never
  answers.
- Snapshot tests that assert border glyphs change.

## Alternatives considered

### 1. Move to OpenTUI (TypeScript with a Zig core)

Same model (double-buffered cells and a diff) in another language, behind an
FFI boundary and a Bun runtime, splitting a Rust workspace. Rejected.

### 2. Inline rendering into terminal scrollback by default

Native scrolling, selection, and search for free, but printed output cannot
change: no collapsing afterwards, no overlays, weak resize. Every compared
agent keeps it only as an option. Rejected as the default; a later option.

### 3. A custom cell grid painted with `ForcedWidth`

This ADR's first draft. It makes the layout the only width authority, but
adds a paint layer and a second text model, and Codex shows lines are
enough. Kept as the fallback in Decision 10.

### 4. Selection by screen cells, as in tmux copy mode

Simple, but a selection is lost on scroll or resize, cannot reach past the
viewport, and copies chrome. Rejected.

### 5. Terminal-native selection only

Exact terminal behavior, but no wheel scrolling, clicks, or selection beyond
the viewport while the mouse is not captured. Kept as `mouse.mode = "off"`,
not the default.

### 6. The `arboard` crate for the clipboard

Codex's choice. It needs a new production dependency and, on X11 and some
Wayland compositors, a clipboard handle held for the TUI's lifetime.
Platform tools plus OSC 52 avoid both; `arboard` is the fallback if they
prove insufficient.

### 7. Regex or cross-session search, tree-sitter, a layout engine

Regex and cross-session search are Future. tree-sitter needs per-language
grammar crates and a C toolchain while syntect's line state suits streaming.
A layout engine such as taffy is not needed for a vertical transcript.

## Verification

Before acceptance, the spike must show, against the 2026-10-19 baselines:

- Warm redraw, streaming p50, scroll p50, resize, and restored first draw
  regress by no more than 10%, with and without an active selection
  (`cargo bench -p koteli --features phase0-bench --bench phase0` plus the
  `RenderMetrics` probe).
- The projection invariant holds for every block of the corpus at widths 20
  to 200.
- A selection from mid-paragraph into a code Surface copies the paragraph
  with soft wraps joined and the code exactly, without padding or the header;
  the same selection copies the same text at widths 40 and 100.
- A search finds a match in a block that has not been laid out, and the
  highlight covers exactly the matched columns.
- `runtime/terminal_model.rs` replays a scrolled transcript with `▶️`,
  keycaps, ZWJ sequences, and CJK on both per-cluster and per-code-point
  terminals with every row as expected.
- Markdown laid out on every streamed prefix of the corpus equals a full
  layout of that prefix.
- DECRQM `?2027` and XTVERSION answers are recorded for kitty, ghostty,
  foot, alacritty, WezTerm, tmux, and Windows Terminal.

Each later phase in the plan lists its own tests.

## Related documents

- [Interaction Model](../agents/interaction-model.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Configuration](../architecture/configuration.md)
- [ADR-0005: Daemon-Owned Agent Loop](0005-daemon-owned-agent-loop.md)
