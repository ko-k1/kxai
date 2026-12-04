# TUI client refactor: verified bugs, session-load throughput, one copy of each rule, smaller modules

Status: complete — 2026-12-04

## Goal

The TUI loads, opens, and saves sessions with a fraction of today's work,
keeps one implementation of each duplicated rule, and its oversized modules
split along their seams, with every change behavior-preserving except the
verified bugs below, each fixed with a regression test seen failing first.

## Evidence gathered before planning

Baseline on `origin/dev` 36ab15d2: `cargo test -p koteli --bins` 852 passed,
2 ignored. Criterion baseline saved as `before`
(`cargo bench -p koteli --features phase0-bench --bench phase0`).

New ignored probe `view/chat/restore_probe.rs` (shipping `release` profile,
120 tool-heavy turns, 720 messages, 2.3 MB log, plus 40 other sessions):

| Step | Time |
|---|---|
| append 720 messages one by one | 432 ms |
| session store startup | 34 ms |
| open (recover + load) | 12 ms |
| `restore_session` | 1.2 ms |
| first draw | 32.6 ms, settle frames up to 15 ms |
| warm frame p50 / scroll p50 | 0.9 ms / 1.0 ms |

The release profile builds the TUI at `opt-level = "z"` (size). The same
benches at `opt-level = 3` (bench profile override, everything else equal):

| Bench | `z` (shipping) | `3` |
|---|---|---|
| restore 32 answers | 3.57 ms | 1.81 ms |
| resize 32 answers | 3.59 ms | 1.82 ms |
| draw viewport | 85 µs | 44 µs |
| find in 887 KB | 1.92 ms | 1.01 ms |
| session load, 64 messages | 162 µs | 82 µs |
| projection of 887 KB | 44.9 ms | 35.9 ms |
| streaming answer | 7.50 ms | 7.37 ms |

Profile of the projection bench (`perf`, `opt-level = 3`): 33% grapheme
iteration and 18% `Walker::push_content`, which, building only the projection,
copies each grapheme cluster one at a time and skips everything else.

Each of A1-A3 and A6 below has a regression test that fails on `origin/dev`
(A1 panics at `editing.rs:313:47`; A2 startup returns `InvalidData`; A3
separators read `["12/04/2026", "18:25", ""]` for `07/01..07/03`; A6 a
60-column diff row draws 76 columns).

Claims checked and refuted (not planned): `UnicodeWidthStr::width`
(unicode-width 0.2.2) agrees with the renderer's per-cluster width on every
emoji sequence measured; only control characters differ (`"a\tb"` 3 vs 2),
which wraps early, never overflows. `markdown/` and `render/markdown.rs` are
layers, not copies.

## Scope

- In: `apps/tui/src/**`, `apps/tui/benches/phase0.rs`, `CHANGELOG.md`, this plan.
- Out: daemon, protocol, persisted formats (every file written stays
  byte-compatible), the GUI, new dependencies, redesigning the restore-vs-live
  entry mapping (two inputs by nature: stored messages and stream deltas),
  per-entry revision counters for render keys (per-frame hashing measures
  under 1 ms), `Cargo.toml` profiles unless the user picks it (see Approvals).

## Changes

### A. Verified bugs (behavior changes; CHANGELOG `Fixed`)

| # | Bug, as seen | Files |
|---|---|---|
| A1 | Ctrl+R panics: a session deleted from another pane resets this pane's history while its search stays open on match `n`; the next Ctrl+R indexes `0 - 1 - n`. Fix: `show_history_match` reads with `checked_sub`/`get`; `reset_chat_state` and `restore_session` close the search. | `model/chat/editing.rs`, `model/chat/session.rs` |
| A2 | One session log with a torn final line (a crash mid-append, which the docs say loading skips) fails the startup migration pass, so the store falls back to empty: no sessions listed, later sessions unmigrated, placeholders unpruned. Fix: the startup check skips a torn tail as loading does, and one session's migration error is logged and that session skipped instead of emptying the catalog. | `session/messages.rs`, `session/index.rs` |
| A3 | After `/undo`, a persisted compaction, or observing a daemon turn, every prompt separator is stamped `Utc::now()`: the first shows today's date and the rest go blank, losing a multi-day session's dates. Fix: the model keeps each prompt's time beside it (set on restore and send, trimmed on undo and compaction) and `render_transcript` uses it. | `model/chat/session.rs`, `model/chat/mod.rs`, `model/chat/events.rs` |
| A4 | `raw_message_count` turns a read error into `0`, a plausible anchor passed to `/undo` and turn recovery. Fix: return `io::Result` and propagate. | `session/messages.rs` |
| A5 | After a failed compaction, the fallback token-usage and telemetry writes drop their errors (`let _ =`). Fix: log them. | `app/chat/compaction.rs` |
| A6 | A side-by-side diff row of CJK or emoji text overflows its pane (76 columns in 60): `fit_cell` budgets by `char`s, so the right column shifts and its tail is clipped. Fix: fit by display width (C2). | `view/chat/tool_calls.rs` |

### B. Session-load throughput (no behavior change)

| # | Change | Files |
|---|---|---|
| B1 | A stored-message line is parsed once, typed; the `Value` path runs only for legacy lines. The startup migration check parses each line once (today three times: `Value`, then `Value` + typed again). | `session/messages.rs` |
| B2 | Opening a session reads and parses its log once: orphan-turn recovery and the loader share the loaded messages. | `session/messages.rs`, `session/retry.rs`, `app/chat/session.rs` |
| B3 | Saving a turn appends its messages with one log read and one index write (`append_chat_messages`), keeping one synced append per message so a failure still counts exactly the messages on disk. Used by turn sync and daemon adoption. | `session/messages.rs`, `app/chat/sync.rs`, `app/chat/daemon_list.rs` |
| B3b | An index write compares sessions with `==` (a `PartialEq` derive; every field type has one) instead of serializing both sides of each pair to `serde_json::Value`, and reads `sessions.json` with one typed parse (the first byte tells the legacy array apart). | `session/index.rs`, `session/mod.rs` |
| B4 | The per-frame session catalog is built from borrowed sessions without deep-cloning every `SessionInfo` (its telemetry manifest included) and without the O(local x daemon) scan; picker keys read the same catalog. | `app/state.rs`, `app/chat/daemon_list.rs`, `model/chat/daemon_list.rs`, `view/chat.rs`, `update/chat/session_picker.rs` |
| B5 | A projection-only walk copies each text piece whole instead of grapheme by grapheme (collapsed thoughts on every layout, transcript search over every answer). | `render/markdown.rs` |
| B7 | Optional, the user's choice: build the TUI package at `opt-level = 3` (`[profile.release.package.koteli]`, dependencies stay `"z"`). Measured below. | `Cargo.toml` |

The first draw after opening a session is mostly syntect on the visible
answers' code, already bounded by the 8 ms per-frame highlight budget and
cached after; tool-call layout is under 1% of the profile, so no slice targets
it beyond B5.

B7 measured, three alternating rounds on an idle machine (`restore_probe`
tool-heavy session; `render_probe` 451 answers, 880 KB):

| Measure | `"z"` (shipping) | TUI crate at `3` |
|---|---|---|
| first draw, tool-heavy session | 31.9 ms | 12.0 ms |
| resize, 451 answers | 6.7 ms | 2.3 ms |
| streaming frame p50 | 0.81 ms | 0.54 ms |
| scroll p50, tool-heavy / answers | 0.98 / 0.68 ms | 0.58 / 0.46 ms |
| session store startup | 34.4 ms | 25.4 ms |
| `koteli` binary (Linux x86-64, stripped) | 7.3 MB | 12.4 MB |

### C. One copy of each rule

| # | Duplicate | Single home |
|---|---|---|
| C1 | Session picker filter + sort + title/short-id/timestamp written twice (model over `SessionInfo`, view over `SessionListItem`); keys and drawing must agree on order. | one filter on the catalog, used by update and view |
| C2 | Four "cut to N columns with `…`" helpers: `view/chat.rs` `truncate_to_width` (grapheme, width), `view/tasks/list.rs` `ellipsized` (per `char` width: can cut inside an emoji sequence), `tool_calls.rs` `fit_cell` (per `char` count: A6), `confirmation.rs` `clip_line` (per `char` count). The answer row estimate keeps its fast `UnicodeWidthStr` heuristic on purpose. | one width-correct `fit`/`truncate` pair beside `str_display_width` |
| C3 | Tool-call entry text `"[name] {pretty args}"` built separately by live events and restore. | one helper in `model/chat` |

### D. Split oversized modules (pure moves, then the long reducer)

| # | File (production / tests lines) | Split |
|---|---|---|
| D1 | `view/chat/tool_calls.rs` (2209 / 1399) | `tool_calls/{mod, heading, output, diff, tests}.rs` |
| D2 | `view/chat/overlays.rs` (1895 / 826) | `overlays/{mod, composer, help, pickers, session_picker, suggestions, tests}.rs` |
| D3 | `model/chat/events.rs` (1164 / 2946) | `events/{mod, tests}.rs`; `poll_events` (300 lines) dispatches to one handler per event |
| D4 | `update/chat.rs` (509 / 2831) | inline tests to `update/chat/tests.rs` |

## Behavior and compatibility

User-visible: A1-A5 only. No wire, persisted, config, or CLI change: B1-B3
read and write the same JSONL and index bytes (a test compares batch and
one-by-one output byte for byte). The bench library's `session` module keeps
its paths; `raw_message_count` changes signature inside the binary only.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A1 Ctrl+R after a reset shows the draft, never panics | reducer | stale-match test panics before, passes after |
| A2 a torn log at startup keeps every session listed | session store | restart test with a torn tail fails before; a corrupt session is skipped, others listed |
| A3 re-rendered separators keep each prompt's date | reducer | multi-day restore then `/undo` and compaction: dates equal the restored ones |
| A4 count error propagates | session store | unreadable log: `persist_undo` errors, writes nothing |
| A6 a wide-text diff row fills exactly its pane | view | CJK/emoji side-by-side row width equals the pane, right gutter in place |
| B1-B3 same bytes, same counts | session store | batch vs one-by-one byte equality; partial-failure count; legacy line parse table |
| B4/C1 keys and drawing agree | reducer + view | filtered order and selected id identical; existing picker tests |
| D1-D4 no behavior change | all | the full suite unchanged before and after each move |

## Verification

Per slice: `cargo check -p koteli --all-targets`, `cargo test -p koteli`.
Throughput: `restore_probe` and `render_probe` before/after in release, the
criterion `before` baseline compared. At the end: `python
.agents/skills/verify-change/scripts/gate.py` under `timeout`. A1 and A3 seen
in the running TUI under a pty where possible; otherwise UNVERIFIED there.
`terminal_acceptance` is Windows-only and covers no changed terminal handling.

## Risks and rollback

B3 touches the write path: guarded by byte-equality and partial-failure tests;
each slice is its own commit, so any one reverts alone. D-slices are large
diffs with no logic change: moved verbatim, reviewed by `git diff --stat` and
`git log --follow`.

## Approvals needed

- File splits D1-D4 turn files into directories (renames).
- B7: a `Cargo.toml` profile change trading 5 MB of binary for the speed above.
- The temporary `restore_probe` stays as an ignored timing probe beside
  `render_probe` (test-only), so later changes can be compared the same way.

## Progress log

- 2026-12-04 — Surveyed `apps/tui`, verified each explorer claim in code,
  measured baselines; plan drafted.
- 2026-12-04 — Agreed by the user: A, B, C, and D; B7 as the TUI crate at
  `opt-level = 3`; one PR with a commit per slice.
- 2026-12-04 — A1-A6 built, each regression test seen failing before its
  fix, each with a CHANGELOG `Fixed` entry. B1-B5 built: B3 also moved the
  stored-message staging in `app/chat/stored.rs` onto the batch append; B3b
  reads `sessions.json` typed first and falls back to the legacy array; B4
  removed `with_daemon`, the `From` conversion, and `awaiting_by_id`. B7
  shipped as agreed. `restore_probe` lives in `app/chat/restore_probe.rs`,
  so it times the real open path from the app layer.
- 2026-12-04 — C1-C3 built. Beyond the plan, C2 found three more places that
  measured text in `char`s and fixed them, each with a view test at 80x24 and
  wide and a CHANGELOG entry: the session picker's title padding, its search
  and rename cursors, and the status bar's right-aligned part. Kept on
  purpose: `truncate_summary` caps length in `char`s (a length, not a width);
  the composer cursor was already width-correct.
- 2026-12-04 — D1-D4 built without renames: each root file stays
  (`tool_calls.rs`, `overlays.rs`, `events.rs`, `update/chat.rs`) and its
  parts sit in a directory beside it, so the rename approval went unused.
  Each move was compared with its parent commit line for line (as a
  multiset) or token for token. `poll_events` dispatches to one handler per
  event, bodies moved verbatim; a loop `continue` reads `return`, and with
  `on_token`'s removed a turn-log test fails.
- 2026-12-04 — Criterion medians at the shipping `"z"` level, base commit
  against B5: projection 887k -48.8%, session load (64 messages) -33.9%,
  compaction transaction -10.8%, append transaction -9.6%, final large
  -3.0%, find 887k +1.6% (the one slower bench), the rest within 1%. The
  means of draw viewport and resize 32 answers read +19% from a few slow
  samples taken beside other builds; their medians did not move.
- 2026-12-04 — Live, the real `koteli` in a pty rendered by pyte, a scratch
  HOME, no daemon, its own network namespace: with a torn tail and a corrupt
  middle line among four sessions, `/sessions` listed `4 of 4`, and the
  corrupt one reported `Session recovery failed: invalid message at …:2`
  when opened (A2). A CJK title row matched the ASCII rows at 80x24 (`Build`
  at column 63 in each), and `ctx 0` ended at column 80 under a CJK working
  directory (C2). After `/undo` the remaining separators read `11/28/2026`
  and `11/30/2026` (A3). The markdown fixture opened at 140x40; `/quit`
  exited 0.
- 2026-12-04 — Found, not fixed. `main` builds the app, whose session store
  runs the startup check, before `init_tracing`, so the A2 startup warning
  never reaches `session/tui.log` (seen live): A2's "logged" holds only for
  the error the session reports when opened. A regression test needs the
  binary started off the developer's terminal, so it is left for its own
  change. Pre-existing picker layout: titles pad to at least 24 cells and cut
  at `width - 36`, so at wide sizes a longer title pushes the later columns
  right, and at 80 columns each row's date wraps to a second line.
- 2026-12-04 — Live against a scratch `kotelid` on the offline `mock`
  provider, in the same namespace: two prompts answered `[mock response to:
  …]`; the saved session's index said `message_count` 4 and its log held 4
  lines (user, assistant, user, assistant) with no temp file left (B3); a
  second TUI start listed it as `4 msg` and reopened both turns (B1, B2);
  every TUI and the daemon exited 0 and no endpoint record was left.
- 2026-12-04 — Verification: `python .agents/skills/verify-change/scripts/gate.py`
  → `gate passed: 12 steps`, run after `cargo clean` with
  `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`
  because the disk was full (the first run failed with `No space left on
  device` in Clippy); `cargo test -p koteli` → 878 passed, 3 ignored. NOT
  RUN: the release probes after D3 and D4 (an LTO release build was not
  attempted with 3.7 GB free on a disk other work was filling; neither slice
  touches the restore or render path, so the B7 numbers above stand). UNVERIFIED live: A1 (needs a second pane deleting
  the session under an open Ctrl+R search; the reducer test covers it), A4,
  A5, and A6 (their tests run the session store and the view directly); the
  GUI shares no code with this change.
- 2026-12-04 — Agreed with the user and fixed in a follow-up PR (the
  refactor PR merged first): problems found while the TUI starts reach
  `session/tui.log`. `start()` in
  `main.rs` opens the log before the theme and the app load, `App::log_dir`
  resolves the directory without an app, and `SessionStore::sessions_dir_in`
  names the folder once. The test re-runs the test binary as a child under
  a scratch HOME (one global subscriber per process): with the old order
  its `tui.log` came back empty, with the fix it holds the store's and the
  settings' warnings. Live, a fresh binary in a pty under a scratch HOME in
  its own namespace: `tui.log` held `left a session message log
  unmigrated` and `invalid TUI configuration` with a corrupt log and a bad
  `tui.toml`, and `failed to load chat sessions` with an unreadable
  `sessions.json`; `/quit` exited 0. `cargo test -p koteli` → 879 passed,
  3 ignored; the gate (low-disk settings as above) → `gate passed: 12
  steps`.
