# TUI terminal performance: focus loop, session load, scroll throughput

Status: in progress — 2026-11-17 (phase 4 build profiles await the user's choice)

## Goal

The TUI no longer spins in a focus-report loop on terminals that answer
`?1004h` (ghostty), opens a large saved session without a long first frame,
and scrolls a long transcript at a per-frame cost that does not grow with the
transcript's total size.

## Evidence (before)

- `~/.koteli/session/tui.log` (156k metric lines): draw max up to 101 s,
  frequent 1.8 s / 3.7 s stalls, typical scroll frames 13 ms p50 / 17.6 ms p99.
  Only `target/debug/koteli` exists, so those numbers are debug-build numbers.
- Real ghostty 1.3.1 through a pass-through pty proxy (debug build): 3762 frames
  in the first 5 s (about 750 fps against the 60 fps cap). The same script draws
  12 to 24 frames in kitty and alacritty.
- Pty driver answering `?1004h` with `ESC [ I` as ghostty does (release build):
  startup 2.36 s and 4.1 MB of output, against 0.02 s and 16 KB without the reply;
  253 focus round trips, each with a full-screen repaint.
- perf, release build with debug info, 600-message 1.5 MB synthetic session at 160x48:
  - load: first frame 0.21 s (release), 0.87 s (debug); 72% of it in
    `render_tool_call -> command_output_block -> wrap_line_skip`, which wraps
    every tool output in full, even collapsed, and turns every line into a
    grapheme vector before checking whether the line fits at all.
  - scroll: 53% of every frame in `entry_render_inputs`, which SipHashes every
    entry's full text and tool output on every frame (O(transcript bytes)).

## Scope

- In: `apps/tui/src/runtime.rs`, `apps/tui/src/view/chat.rs`,
  `apps/tui/src/view/chat/tool_calls.rs`, `CHANGELOG.md`, this plan.
- Out: issue 1 (alacritty input), which the user called a known terminal-side
  issue. Release profile (`opt-level = "z"`), the dev profile, and the
  synchronized-output default stay unchanged unless Phase 4 is approved
  separately. No persisted, wire, config, or public API change.

## Phases and changes

| Phase | File | Change and why |
|---|---|---|
| 1 focus loop | `apps/tui/src/runtime.rs` | A `FocusGained` recapture no longer re-sends `?1004h`: a focus report proves reporting is on, and ghostty answers each `?1004h` with another focus report. A `FocusGained` while the loop already counts itself focused (a report, not a focus change) skips the recapture and the forced full repaint. Resize keeps the full recapture. |
| 2 session load | `apps/tui/src/view/chat.rs` | `wrap_line_skip` returns a line that fits and has no newline before building the per-grapheme vector. |
| 2 session load | `apps/tui/src/view/chat/tool_calls.rs` | If a collapsed (`LiveTail`) command output still dominates after the early return: count the rows of lines above the tail by width only, and wrap only the tail it shows. The hidden-row count stays exact. |
| 3 scroll | `apps/tui/src/view/chat.rs` | The entry render key uses an in-tree multiply-rotate hasher (FxHash scheme, no new dependency) in place of SipHash, and drops the per-entry `format!("{:?}", kind)` allocation where a plain discriminant hash is equivalent. |
| all | `CHANGELOG.md` | `Fixed` entries under `[Unreleased]`. |

## Behavior and compatibility

Visible: no focus-loop repaint storm in ghostty; faster session open and scroll.
Rendered output must be identical. No wire, persisted, config, or API change.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| FocusGained recapture leaves focus reporting alone | unit (`RecordingControl`) | updated `focus_and_resize_reassert_capture_without_pushing_keyboard_state`: no `EnableFocus` on FocusGained, still on Resize; seen failing on the old code |
| A duplicate FocusGained while focused triggers no recapture or repaint; one after FocusLost does | unit (pure helper extracted from `run_loop`) | new test, both branches |
| Wrapping output unchanged | unit | existing `wrap_line*` and render tests; new test that a fitting line and a `\r\n` line wrap as before |
| Tool output rows and hidden count unchanged | unit | existing tool-call render tests; new test comparing preview rows and hidden count for long-line output against the full-wrap result |
| Render key still changes on text, output, theme, mode | unit | existing `render_cache_key_tracks_theme_changes` and key tests, plus one for a text change of equal length |

## Verification

- `cargo test -p koteli`, `render_probe` before/after (release), the full gate.
- Runtime: pty driver `--focus-echo` (startup bytes and frame count), the
  synthetic-session driver (first-frame time, frame avg/p99 while scrolling),
  perf before/after, and the real ghostty proxy run (frames in the first 5 s).
- Not observable here: the user's own ghostty and alacritty setup by hand.

## Risks and rollback

- Phase 1: a terminal that drops mouse or paste modes on focus and sends no
  FocusLost would lose the duplicate-focus recapture; Resize and the Windows
  console-mode health check still recapture. Revert the one commit.
- Phase 3: a weaker hash raises the odds of a key collision, which would show
  a stale render; single-word differences cannot collide under this scheme.

## Approvals needed

- Agreement on this plan (more than two files).
- Phase 4, separately and only if wanted: `[profile.dev.package."*"] opt-level`
  in the workspace `Cargo.toml` (debug builds run the TUI about 8x slower on the
  same frames), release `opt-level`, the synchronized-output default after
  measuring it in ghostty with Phase 1 in place, and skipping redraws on mouse
  moves that change no hover target.

## Progress log

- 2026-11-16 — Investigated and measured (evidence above); plan drafted, awaiting agreement.
- 2026-11-16 — Agreed (phases 1-4). Phase 1 `87eea0a`: ghostty 1.3.1 drew 2012
  frames in the first 5 s and about 590 per idle 5 s before, 12-117 after; the
  focus-echo pty went from 2.35 s / 4.1 MB at startup to 0.02 s / 16 KB.
  Phase 2 `cdff7a5`: first frame 0.21 s to 0.12 s (release); the tail-only
  wrap was dropped because tool calls no longer dominate the load profile.
  Phase 3 `a62ebbb`: four-lane FxHash-style render key; scroll frames avg
  about 8.5-9 ms to 5-7 ms (noisy); 1.5 MB hashes in 79 us at opt-level 3
  against 505 us for SipHash, but no faster than one chain at opt-level "z".
- 2026-11-17 — Phase 4. `bf2f335`: a pointer move that changes no hover
  target draws no frame (400-move sweep: 137 frames before, 36 after).
  Synchronized output in ghostty after phase 1: no difference between auto
  and off (182 frames, 2.5-2.8 ms avg either way), so the default stays.
  Build profiles, measured but not changed:
  - release opt-level 3 vs "z": first frame 0.13 to 0.08 s, scroll avg 5.1
    to 1.9 ms, p99 13.4 to 7.7 ms; binaries +37 to +45% (koteli 7.0 to
    9.5 MB, kotelid 8.7 to 12.4 MB, koteli-cli 8.7 to 12.7 MB), past the 10%
    threshold in the phase-12 evidence. A per-package override for the TUI
    and its rendering deps was larger (11.7 MB) and slower, so it is out.
  - dev profile: deps at opt-level 2 cut render_probe warm 7.0 to 5.2 ms;
    adding koteli opt-level 1 cuts it to 1.6 ms but raises an incremental TUI
    rebuild from 8.3 to 22 s. CI builds cold (no cache), so deps optimization
    lengthens every CI run.
  Gate passed (12 steps). Open: the user's choice on the two profiles; the
  pull request.
