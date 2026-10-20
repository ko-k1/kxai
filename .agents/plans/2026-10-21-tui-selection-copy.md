# TUI selection and copy (ADR-0011 P2)

Status: complete — 2026-10-21 (real-terminal checks still to be run by the user)

## Goal

A mouse drag in the chat transcript selects text by content, not screen
cells. The selection survives scrolling, streaming, and resizing. Copying puts
the projection slice on the clipboard and the status line names the path it
used. This is ADR-0011 decisions 5, 6, and 8. Search (decision 7) is P3, and
`/export` and keyboard transcript mode are P4.

## Scope

- In: `apps/tui` (selection model, mouse and key handling, painting, the
  clipboard paths, `tui.toml` keys, `/copy`, `/preferences` rows), plus the docs
  and changelog for that behavior.
- Out: search, `/export`, keyboard-driven selection, selecting in panes other
  than the transcript (composer, overlays, shell surface), and width profile
  detection (P1d).

## Design

- **Selection state:** `TranscriptSelection { anchor, head: Anchor, dragging }`,
  with one per pane in `ChatPaneRenderState`. An `Anchor` is
  `(entry index, projection offset)` (`render::Anchor`).
  - The selection clears when an anchored entry no longer exists (the
    entries were truncated or cleared), or when that entry's render key
    changes for any reason other than the streaming tail growing.
  - The streaming tail only appends, so offsets stay valid. Offsets past the
    end are clamped, as `copy_text` already does.
- **Hit testing:** each draw stores the transcript `area`, the scroll, and
  `entry_starts` in the pane state.
  - A new `render::offset_at(line_meta, projection, column, profile)` maps a
    cell to a projection offset.
  - A column in chrome snaps to the nearest segment edge on that row. A row
    with no segments snaps to the entry's start or end, depending on drag
    direction.
- **Gestures:**
  - Left-down starts a selection, but toggle rows, the scrollbar, the sticky
    header, and tabs keep their current click behavior first.
  - Dragging moves the head. Dragging above or below the transcript scrolls one
    row per drag event and keeps extending.
  - Double-click selects a word (`unicode-segmentation` word bounds, already a
    dependency). Triple-click selects the projection line.
  - `Shift`+click extends from the existing anchor.
  - A plain click with no drag clears the selection.
- **Painting:** in `render_transcript`, each visible row intersects the
  selected range of its entry with the row's segments.
  - The covered columns come from `render::columns` and are painted with
    `render::paint` in a new derived `Theme::selection` style.
  - No layout is invalidated. `Theme::selection` is computed from the palette,
    so theme files don't change.
- **Copy triggers:**
  - Mouse release, if `[copy] on_select` (default `true`).
  - `Ctrl+C` while a selection exists. Today `Ctrl+C` is ignored in chat, and
    the shell surface still gets it first.
  - `Ctrl+Shift+C`, where the keyboard protocol distinguishes it.
  - `Esc` clears an existing selection before any other `Esc` handling.
  - `/copy` copies the last assistant answer's markdown source.
- **Copy text:**
  - Entries in the selected range may never have been laid out (estimated
    rows). Copy lays them out at the pane's last width through the existing
    `render_entry`, then calls `copy_text` over the projections.
  - Entries are joined with a blank line.
- **Clipboard paths** (`[copy] clipboard = "auto" | "native" | "osc52"`), with
  `auto` in this order:
  1. Over SSH (`SSH_CONNECTION` or `SSH_TTY`) outside tmux: OSC 52.
  2. Inside tmux (`TMUX`): `tmux load-buffer -w -`, plus the local tool when
     not over SSH.
  3. Locally:
     - Linux: `wl-copy` (`WAYLAND_DISPLAY`), else `xclip -selection clipboard`
       or `xsel --clipboard --input` (`DISPLAY`).
     - macOS: `pbcopy`.
     - Windows: Win32 `CF_UNICODETEXT`.
  4. If no tool is found or one fails: OSC 52.

  How copying runs:
  - Tool processes run on a short-lived thread. The result returns over a
    channel polled in the maintenance tick and becomes a status notice, for
    example `Copied 1,234 chars (wl-copy)` or `Copy failed: …`.
  - OSC 52 is queued on the app. The runtime writes `ESC ] 52 ; c ; <base64>
    BEL` to stdout after the next `terminal.draw`, so it never lands inside a
    frame.
  - OSC 52 payloads over 100,000 encoded bytes are refused with a warning,
    because many terminals drop them silently.
- **Mouse modes** (`[mouse] mode`):
  - `full` (the default) is everything above.
  - `scroll` keeps the wheel, clicks, and toggles but no drag selection.
  - `off` calls `DisableMouseCapture`, so the terminal's own selection works.
  - Changing it in `/preferences` applies immediately through the runtime.
- **`tui.toml`:**
  - Loading accepts a file without `[render]`; every section defaults.
  - Saving reads the file as a `toml::Table`, replaces only the sections it
    owns (`render`, `mouse`, `copy`), and keeps all others. The ADR names this
    as a consequence that is due now.
  - Comments are lost on save, as they are today.

## Changes

| File | Change and why |
|---|---|
| `apps/tui/src/clipboard.rs` (new) | Path choice from env and config, the tool spawn thread, the Win32 path, the base64 encoder, and the OSC 52 sequence. |
| `apps/tui/src/main.rs`, `lib.rs` | Declare `clipboard`. |
| `apps/tui/src/render/overlay.rs` | `offset_at`, `word_at`, and `line_at` over a projection. |
| `apps/tui/src/render/mod.rs` | Re-export them. Narrow the dead-code allow once the selection uses them. |
| `apps/tui/src/app/state.rs` | `TranscriptSelection`, and the hit-test fields (`transcript_area`, `transcript_scroll`, `entry_starts`) on `ChatPaneRenderState`. The last click (time, position, count) for multi-click. |
| `apps/tui/src/app/config.rs` | `MousePreferences`, `CopyPreferences`, defaulted sections, and a section-preserving save. |
| `apps/tui/src/app/mod.rs` | Apply mouse and copy preferences, the OSC 52 queue, and copy-result polling. |
| `apps/tui/src/update/chat/selection.rs` (new) | Mouse down, drag, and up handling, multi-click, edge scroll, copy, and clear. |
| `apps/tui/src/update/chat.rs` | Route to `selection` after the existing hit areas. `Ctrl+C`, `Ctrl+Shift+C`, and `Esc` for a selection. New preference rows. |
| `apps/tui/src/update/chat/slash.rs`, `model/chat/input.rs` | `/copy`. |
| `apps/tui/src/view/chat.rs` | Store the hit-test fields, paint the selection, clear a stale selection, and lay out the selected range for copy. |
| `apps/tui/src/view/status_bar.rs` | Preference rows for mouse mode, copy on select, and clipboard path. |
| `apps/tui/src/theme.rs` | A derived `selection` color. |
| `apps/tui/src/runtime.rs` | Write queued OSC 52 after a draw. Switch mouse capture when the mode changes. |
| `apps/tui/Cargo.toml` | `windows-sys` features `Win32_System_DataExchange` and `Win32_System_Memory`. |
| `apps/tui/benches/phase0.rs` | A `blocks_*` frame with an active selection. |
| `docs/agents/interaction-model.md`, `docs/architecture/configuration.md` | Selection, copy, and the new `tui.toml` keys. |
| `docs/adr/0011-tui-render-blocks.md` | Fix the stale Status line: the feature flag is gone since P1c. |
| `CHANGELOG.md` | "Added": transcript selection and copy, `/copy`, and the `tui.toml` keys. |

## Behavior and compatibility

- **New user-visible behavior:** a drag in the transcript now selects instead
  of doing nothing. Before, native selection needed the terminal's bypass
  modifier, and it still does under `full`.
- **`Ctrl+C`** copies while a selection exists. Otherwise it is unchanged
  (ignored in chat, sent to the shell surface).
- **`tui.toml`** gains optional `[mouse]` and `[copy]` tables. Old files load
  unchanged. A file without `[render]` now loads instead of failing, and saving
  stops dropping sections the TUI does not own. Nothing is removed, so no
  migration guide is needed.
- **No wire or session format change.**

## Tests

- **render:**
  - `offset_at` round-trips with `columns` at every column of the corpus at
    widths 20, 40, and 100.
  - Chrome columns snap to segment edges.
  - `word_at` and `line_at` on CJK, emoji, and code.
- **Selection:**
  - A drag from mid-paragraph into a code block, then copy, gives the same text
    at widths 40 and 100. This is the ADR verification case, now through the
    mouse path.
  - The selection survives scrolling and a streamed append.
  - It clears when its entry is truncated.
  - `Shift`+click extends it. Double-click and triple-click select a word and a
    line.
  - A click on a tool toggle still toggles and does not start a selection.
- **Painting:** the selected cells carry `Theme::selection` and the others are
  unchanged (rendered `Buffer`). A selection over unlaid entries copies their
  text.
- **Copy routing:**
  - With injected env and a fake runner, the expected path is chosen for SSH,
    tmux, Wayland, X11, and none.
  - A failing tool falls back to OSC 52 and the notice names it.
  - The base64 encoder matches the RFC 4648 vectors.
  - An OSC 52 payload over the cap gives a warning and no write.
- **Config:**
  - Old `[render]`-only files load.
  - A file without `[render]` loads.
  - Saving keeps unknown sections and tables.
  - An invalid mode value falls back with a warning.
- **Keys:** `Ctrl+C` copies with a selection and is ignored without one. `Esc`
  clears the selection before its other uses.

## Verification

- `nix develop -c cargo test -p koteli` and
  `nix develop -c cargo clippy -p koteli --all-targets` (with and without
  `phase0-bench`).
- The bench and `RenderMetrics` probe with an active selection, within 10% of
  P1c.
- The gate: `nix shell nixpkgs#python3 -c python3 .agents/skills/verify-change/scripts/gate.py`.
- Terminal acceptance (the run-terminal-acceptance skill) in a real terminal,
  which you need to run: drag, copy, paste elsewhere; the `wl-copy` and tmux
  paths; OSC 52 over SSH; `mouse.mode = "off"`.

## Risks and rollback

- **Overlapping gestures:** a click meant for a toggle or link might start a
  selection. Existing hit areas run first, and a drag only begins after the
  pointer moves.
- **No auto-scroll timer:** edge scrolling moves only while the mouse moves,
  because crossterm sends no repeat events. A timer is a follow-up if it feels
  stuck.
- **Silent OSC 52 failures:** terminals may block OSC 52 without saying so. The
  notice says "sent via OSC 52", not "copied".
- **Windows:** the Win32 clipboard path can't be tested on this machine.
  Compile checks only run under `cfg(windows)` in CI.
- **Rollback:** revert the branch. Older builds ignore `[mouse]` and `[copy]`,
  because the current `TuiConfig` has no `deny_unknown_fields` (checked). But
  an older build that saves a preference drops those sections again.

## Approvals needed

1. **Persisted config schema:** the new `tui.toml` keys `[mouse] mode`,
   `[copy] on_select`, and `[copy] clipboard`, plus the section-preserving save.
2. **base64 for OSC 52:** a ~25-line encoder in `clipboard.rs` (recommended,
   because ADR-0011 says the clipboard path needs no new crate), or `base64` as
   a new direct dependency (already in the lockfile transitively).
3. **Windows clipboard:** Win32 `OpenClipboard` and `SetClipboardData` through
   the existing `windows-sys` with two more features (recommended, because
   there is no new crate), or `clip.exe` fed UTF-16LE with a BOM (no Cargo
   change, but a process spawn and less control over errors).
4. **New files:** `apps/tui/src/clipboard.rs` and
   `apps/tui/src/update/chat/selection.rs`. Nothing is deleted or renamed.

## Commits

1. `feat(tui): select transcript text with the mouse`: the model, hit testing,
   painting, and gestures, with copy to OSC 52 only.
2. `feat(tui): copy through the platform clipboard`: the paths, the thread, the
   notices, and `/copy`.
3. `feat(tui): mouse and copy preferences in tui.toml`: the config, the
   preference rows, mouse modes, and docs.

## Progress log

- 2026-10-21: plan drafted on `feat/tui-selection-copy`.
- 2026-10-21 — Done in three commits: `ad0d34c` selection, `cf41d3b`
  clipboard paths and `/copy`, `6ce7ffb` `tui.toml` keys and mouse modes.
  Gate passed (10 steps); 525 bin tests; clippy is clean with and without
  `phase0-bench`. Probe medians over 3 release runs (451 entries, 140x45):
  warm 613 µs, warm with the whole transcript selected 629 µs (+2.6%),
  scroll 698 µs, resize 6.0 ms, stream 797 µs, first draw 22.9 ms. All are
  within 10% of P1c.
  Deviations from the plan:
  - Copy takes only the drawn bytes (`render::copy_shown`), not the
    projection slice, so a collapsed thought's hidden body is never copied.
    Whitespace gaps such as soft-wrap spaces are kept.
  - Entries are joined with one newline, as `copy_text` already did, not a
    blank line.
  - UAX #29 makes each CJK ideograph its own word for double-click.
  - A file without `[render]` used to fail as a whole. Now each table loads
    on its own and an invalid table is reported.
  - The `/preferences` popup is sized to its rows.

  Not verified:
  - The Win32 clipboard path. No Windows target is installed here; the
    signatures were checked against the windows-sys 0.61.2 source.
  - Real-terminal checks. The ConPTY acceptance suite is Windows-only, so
    the user still needs to try drag, copy and paste, `wl-copy`, tmux, OSC 52
    over SSH, and `mouse.mode = "off"`.
  - Edge scrolling has no timer yet.

  Next: P3 search.

