---
description: Rendering, input, and test rules for the TUI, GUI, and web dashboard clients.
paths:
  - "apps/tui/**"
  - "apps/gui/**"
  - "apps/kotelid/web/**"
---

# Client rules

What each client must not import or own: [architecture](architecture.md). The rules for all Rust code and tests: [rust](rust.md).

## Rendering and input

- TUI: fade a thought body by mixing each RGB foreground toward `theme().muted` (`thought_style`), which keeps its hue; use `Modifier::DIM` only for palette colours. Reason: WezTerm draws DIM as a thinner font, so DIM-only thoughts read as loud as the answer.
- TUI: leave an already-muted thought rail at its default colour. Reason: `Modifier::DIM` on it makes the rail disappear.
- TUI: `handle_key` and every per-mode `on_key` return `true` to quit the app, not to mean the key was consumed; a sub-handler's consumed flag must map to `false`.
- GUI: a completion or command list mirrors the TUI picker — rendered above the composer, Up/Down move a wrapping highlight, Tab completes, and Esc trims the command before it stops a turn.
- Before folding a log or command output, decide whether its head or its tail stays visible. Reason: a settled command first kept its first rows where the user wanted the last.
- Apply a user's visual instruction only to the elements they named ("remove code block borders" does not cover tables), and check a redesign against the old renderer's widths before deleting it.
- TUI: divide screen regions (split panes, terminal pane, sidebar) with one-cell line separators, not `Borders::ALL` frames. Reason: the user rejected full frames because they cost every region two columns and two rows of content.
- TUI: put a listing (`/plugins`, `/mcp`, `/skills`) in one notice of several lines, never a notice a line: the notice pane keeps 4 notices of at most 8 rows, newest on top. Reason: a notice-a-line listing loses its head and reads upside down; `/plugins` lost its header this way, and `/mcp` and `/skills` still do.
- TUI: mark a chosen row with a soft tint of its panel (at most 1.5:1 contrast against it), never a solid accent fill or reverse video. Reason: the user found the accent-filled slash highlight glaring, and wants the chosen slash command in the accent even where that reads under 3:1 on the tint.
- TUI: a tab or chip row on a panel draws its labels as plain text with no background of its own. The chosen label is all accent: its text in the accent (a text-colour shimmer band over it while it works) and its underline in the accent (`underline_color`); state marks keep their own colours. A working label not chosen runs the chat thinking shimmer (`thinking_colors`); the rest are muted. A hovered label brightens with `brighten_text` as a fold row does. Reason: the user rejected tinted tabs, then asked that the active tab, and only it, be all accent.

## Tests

- TUI: reducer tests dispatch `Action -> state + Effect` without a terminal or daemon; view tests render into ratatui test buffers. Bounded chat tests produce and receive concurrently (never fill a full turn before receiving). Test a terminal-output change by replaying frame diffs against a non-blank previous frame on both the per-cluster and the per-code-point terminal model (`runtime/terminal_model.rs`): a diff from a blank screen hides trailing-cell bugs.
- TUI: replay test frames from the buffer `Terminal::draw` returns, not `TestBackend::buffer()`. Reason: the backend keeps stale symbols under wide glyphs that a real diff would resend.
- TUI: render a view test at 80x24 as well as wide, and with the fields a real task carries. Reason: a 40-row buffer hid a task detail that overflowed a 24-row screen until the pty check.
- GUI: test key routing with small pure helpers. Reason: instantiating `App` under `cfg(test)` overflows rustc's stack even after raising `recursion_limit`.
- Client fixtures: build each from its source's real wire form. Graph cards send `AgentId` as `Display` (`agent-<uuid>`) but events send its serde form (a bare uuid); one id on both sides hid a dashboard that dropped every live event.
