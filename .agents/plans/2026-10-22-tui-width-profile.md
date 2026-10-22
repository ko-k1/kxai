# TUI Terminal Width Profile detection (ADR-0011 P1d)

Status: complete — 2026-10-22 (other terminals still to be probed by the user)

## Goal

The transcript is laid out with the width the terminal in use actually gives
a multi-code-point grapheme such as `▶️`, instead of always assuming
per-cluster widths. This is ADR-0011 decision 9 and the last open step (P1d)
of the switch-over plan. `TerminalWidthProfile` and its per-code-point
normalization exist and are tested; nothing chooses the profile yet, and
every call site passes `TerminalWidthProfile::default()` (`PerCluster`).

## Evidence that changes the ADR's signal list

Decision 9 picks the profile from DECRQM `?2027`, XTVERSION, and `TMUX`,
`STY`, and `TERM_PROGRAM`, treating tmux as per-code-point. The width probe
(`cargo run -p koteli --example width_probe`) run inside tmux 3.7c on this
machine says otherwise:

| Signal | tmux 3.7c answer |
|---|---|
| DECRQM `?2027` | `ESC[?2027;0$y` (unsupported) |
| XTVERSION | `tmux 3.7c` |
| `▶️`, keycap, ZWJ family, skin tone, flag | each advances 2 cells (per cluster) |

So the env rule would pick the wrong profile for current tmux, and the
DECRQM answer says nothing about it. The comments in `render/width.rs` and
`runtime/width_guard.rs` that list tmux as per-code-point are out of date.

Second constraint: crossterm 0.29 parses cursor position reports but not
DECRPM (`$y`) or XTVERSION (DCS) replies. Reading those would need a second
stdin reader racing crossterm's, which can swallow keys typed at startup.

## Design

- **Measure, don't infer.** At startup, after the alternate screen is
  entered and before the first frame, the TUI homes the cursor, prints
  `▶️` (U+25B6 U+FE0F), and asks for the cursor position through
  `crossterm::cursor::position()`. An advance of 2 cells is `PerCluster`,
  1 is `PerCodePoint`. crossterm keeps any other input that arrives while it
  waits, so typed keys are not lost. The first frame overwrites the glyph.
- **Fallback:** no answer, an error, or any other advance gives
  `PerCodePoint`, as the ADR specifies (its normalization only drops
  VS16 and ZWJ, so a wrong guess costs emoji presentation, never a corrupt
  row). Startup never fails on the measurement; a failure is logged at
  debug level. The measurement is skipped when stdout is not a terminal or
  `TERM=dumb`.
- **Once per process.** The profile is fixed after startup: `suspend` (the
  pager) and recapture after focus or resize do not measure again. It is
  stored process-wide behind `render::active_profile()` (a `OnceLock`, as
  `theme()` is), so layout caches need no new key: the profile cannot change
  under a cached layout.
- **One profile everywhere.** The eleven `TerminalWidthProfile::default()`
  call sites in `view/chat.rs`, `view/chat/messages.rs`, and
  `view/chat/tool_calls.rs` use `active_profile()`, including the mouse hit
  test (`view/chat.rs`), so selection offsets match the drawn columns.
  `markdown_projection` keeps its explicit profile: it never lays out.
- **Windows:** crossterm answers `position()` from the console API there.
  The same code runs; whether Windows Terminal reports 2 cells is unverified
  and listed below for the user to run.
- `WidthGuardBackend` stays as the safety net (decision 9 unchanged on that).
- No override key: a `tui.toml` override would be a new config key and needs
  its own review (as the switch-over plan says).

## Changes

| File | Change and why |
|---|---|
| `apps/tui/src/render/width.rs` | `TerminalWidthProfile::from_advance`; `active_profile()` / `set_active_profile()`; fix the tmux comment |
| `apps/tui/src/render/mod.rs` | Re-export the two functions |
| `apps/tui/src/runtime.rs` | `TerminalControl::measure_advance` (real: print + `cursor::position()`; fakes in tests); measure once in `TerminalSession::start` after the alternate screen |
| `apps/tui/src/runtime/width_guard.rs` | Comment only: tmux is per-cluster since the probe |
| `apps/tui/src/view/chat.rs`, `view/chat/messages.rs`, `view/chat/tool_calls.rs` | Use `active_profile()` |
| `docs/adr/0011-tui-render-blocks.md` | Revise decision 9: measured advance replaces the DECRQM/XTVERSION/env signals, with the tmux evidence; status line notes P1d |
| `docs/glossary.md`, `docs/agents/interaction-model.md` | Terminal Width Profile becomes Current |
| `.agents/plans/2026-10-21-tui-render-blocks-switch-over.md` | Progress line: P1d done |
| `CHANGELOG.md` | One entry |

## Behavior and compatibility

On a per-cluster terminal (kitty, ghostty, tmux 3.7c) nothing changes. On a
per-code-point terminal, or one that does not answer, VS16 and ZWJ are
dropped from the displayed grapheme, so `▶️` draws as one-cell `▶` and rows
stop shifting; copies and search still use the original text. No wire,
persisted, config, CLI, or public API change.

## Tests

- `from_advance`: 2 → `PerCluster`, 1 → `PerCodePoint`, 0 and 3 → `None`.
- Session start with a fake `TerminalControl`: measures once after entering
  the alternate screen; advance 2 sets `PerCluster`; advance 1, no answer,
  and an error set `PerCodePoint` and start still succeeds; `suspend` does
  not measure again.
- A chat answer containing `▶️` drawn with `TestBackend` under
  `PerCodePoint` shows `▶` without U+FE0F and keeps the next character in
  its column; a mouse drag over it copies the original `▶️` (frames from
  `Terminal::draw`, per L4).

## Verification

`cargo check -p koteli --all-targets`, `cargo test -p koteli`, the full gate,
and markdown links. Manual: the TUI with a seeded `▶️` session in tmux
(per-cluster) and, as a per-code-point case, foot or alacritty if a probe
there reports 1 cell.

Probe runs needed from the user (needs a display; `cargo run -p koteli
--example width_probe` in each): kitty, ghostty, foot, alacritty, WezTerm,
and Windows Terminal. The detection does not depend on them; they confirm the
fallback is rare and fill the ADR's record.

## Risks and rollback

- A terminal that never answers a cursor position report delays startup by
  crossterm's 2 s timeout. Every VT terminal listed answers it; `TERM=dumb`
  and non-terminals skip the query.
- The glyph flashes for one frame at most, on the alternate screen.
- Rollback: revert the commit; nothing persisted changes.

## Approvals needed

- Revising ADR-0011 decision 9 (signals change from DECRQM/XTVERSION/env to
  a measured advance).
- No new files, dependencies, deletions, renames, persisted schemas, or
  migration guides.

## Commits

1. `feat(tui): detect the terminal width profile at startup` — own PR.

## Progress log

- 2026-10-22 — plan drafted on `feat/tui-width-profile` after the tmux probe
  run above. Next: agreement.
- 2026-10-22 — agreed ("go ahead") and done. Gate passed (10 steps); 594
  bin tests (6 new). Real terminal (tmux 3.7c, isolated `HOME`, test daemon
  on 42237): with `variation-selector-always-wide on` the log read
  `measured=Some(2) profile=PerCluster` and the prompt drew `go ▶️ next`;
  with it `off`, `measured=Some(1) profile=PerCodePoint` and the prompt drew
  a one-cell `go ▶ next` on an aligned row.
  Deviations from the plan:
  - The profile is per thread, as `theme()` is, not a `OnceLock`, so tests
    that set one cannot leak it; the UI draws on the thread that measured.
    Unset (tests, headless renders) it stays `PerCluster`.
  - The test fake answers 2 cells unless a test says otherwise, so the
    existing session tests leave the thread as an unmeasured one.
  Not covered: the tab title row is outside the transcript and keeps
  ratatui's widths (the width guard keeps it from corrupting); Windows and
  the other terminals' probe runs.
