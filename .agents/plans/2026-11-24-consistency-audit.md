# Consistency audit (I-048 S1)

Status: complete — audit written and picked 2026-11-24 (T-217); the fixes run as I-048 S2 to S5.

Where each mismatch shows across `koteli-cli`, the TUI (`koteli`), and the GUI (`koteli-gui`), with a proposed fix and its compatibility cost. Evidence was gathered from the code, the CLI help snapshot, and commands run against a scratch home with no daemon.

## (a) Names and options

| ID | Mismatch | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| N1 | One stored conversation has three names: **conversation** (CLI `conversation list`, `chat --resume`, the protocol), **session** (TUI `/session`, `/sessions`, `/new` "New session", the session picker, `/rename` "Rename the current saved session"), **thread** (GUI sidebar, `/new` "Start a new thread"). | `apps/cli/src/lib.rs:52`; `apps/tui/src/model/chat/input.rs:143-183`; `apps/gui/src/model.rs:49-80` | Say **conversation** in every user-facing text; add TUI `/conversations` with `/session(s)` kept as aliases; GUI labels "conversation". A TUI tab that is not in the daemon stays a local session. | TUI and GUI wording only; slash aliases kept. |
| N2 | Stopping a running turn: GUI `/stop`; TUI `Esc` twice (no command); `koteli-cli ask` `Ctrl+C` or `--timeout`. | `apps/gui/src/model.rs:75`; `apps/tui/src/app/chat/sync.rs:352` | Add TUI `/stop` (same as `Esc` twice); keep the keys. | None (additive). |
| N3 | Bare list commands: `koteli-cli clients` lists, but `conversation` and `remote` require `list` (bare is a usage error, exit 2). | `apps/cli/src/commands/clients.rs`, `conversation.rs`, `remote.rs` | Make bare `conversation` and `remote` list too, as `clients` does. | None (additive). |
| N4 | The same slash command is described differently: `/help` "Show this help" vs "Show slash commands"; `/new` "New session" vs "Start a new thread"; `/retry` "Re-send last message" vs "Retry the failed turn"; `/graph`, `/tasks`, `/agent` likewise. | `apps/tui/src/model/chat/input.rs:141-184`; `apps/gui/src/model.rs:49-80` | One description per shared command, used by both. | None. |
| N5 | An agent profile is "agent" in the TUI and GUI (`/agent`) and "profile" in the CLI (`ask --profile`) and config (`[agent.build]` is a profile). | `apps/cli/src/commands/ask.rs`; `/agent` in both clients | Accept `ask --agent` as the documented name and keep `--profile` as an alias; docs say "agent profile". | CLI alias kept; no break. |

## (b) Messages for the same event

| ID | Mismatch | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| M1 | A prompt settled elsewhere: CLI `· write_file allowed by laptop` / `by automation`; TUI `` `laptop` allowed write_file. `` / `Unattended automation allowed write_file.`; GUI `Allowed once by laptop` / `Denied by automation`. A text answer is "answered" (CLI) or "answered with a message" (TUI). | `apps/cli/src/commands/chat/render.rs:87`; `apps/tui/src/model/chat/events.rs:1110`; `apps/gui/src/model.rs:681` | One sentence everywhere: `<tool> <allowed\|denied\|answered> by <client or automation>`, and `the <tool> prompt expired unanswered`. | Display text only. |
| M2 | Daemon not reachable: CLI `daemon unavailable: … Start one with kotelid and retry`; TUI `Daemon not found — start kotelid`, `Daemon connection failed: …`, `daemon not connected; start kotelid or reconnect from the TUI`; GUI `Disconnected · click to retry`, `Daemon disconnected; reconnect to send`, `Cannot send while the daemon is disconnected.` With `--daemon <remote>` the TUI and GUI still advise starting `kotelid`, which is wrong there (the CLI was fixed in I-047). | `apps/cli/src/gateway/daemon.rs:543`; `apps/tui/src/app/state.rs:46`, `apps/tui/src/daemon/chat.rs:24`; `apps/gui/src/views.rs:307,664` | One wording per state (not connected, connecting, lost), and for a remote the CLI's remote advice (`remote daemon <name> … check that it runs and its tunnel is open`). | Display text only. |
| M3 | Empty lists: `No results.` (`task list`, tables), `(none)` (`conversation list`), `(none; issue one with …)` (`clients`), `(none; add one with …)` (`remote list`). | `apps/cli/src/output/format.rs:49`; the three commands | `(none)` plus a hint where one exists, in every list. | Text output only; JSON unchanged. |

## (c) Exit codes and output

| ID | Finding | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| E1 | No mismatch found. Without a daemon, `status`, `task list`, `conversation list`, `dashboard`, `metrics`, `clients`, `ask` exit 3; a bad task id, a missing argument, an unknown remote, and a refused `remote add` exit 2; `--output json chat` exits 4; `config show` and `remote list` exit 0. | `koteli-cli` against a scratch home | None. | — |
| J1 | JSON list shape differs: `task list`, `task stats`, `agent …` print one pretty JSON document (an array); `conversation list`, `audit`, `clients`, `remote list` print one object per line (NDJSON). | `apps/cli/src/output/format.rs:38`; the four NDJSON commands | Choose one for lists. Either keep both and document which list uses which (no break), or move the array commands to NDJSON (a break for scripts: needs a migration note and one release of the old shape behind a flag). | Documenting: none. Changing: a CLI output break, ask-first. |

## (d) Docs against the code

| ID | Finding | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| D1 | The TUI's slash commands (29 with aliases, in `/help`) are not listed in the interaction model's TUI section; the GUI's are. | `docs/agents/interaction-model.md#tui-koteli`; `apps/tui/src/model/chat/input.rs:141-208` | Add the TUI command table, and extend `check_docs.py` to hold it against `input.rs` as it holds CLI commands. | None. |
| D2 | Mechanical checks found no drift: every `koteli-cli <command>` a Current or Partial page names exists, no page uses `koteli <subcommand>`, and the GUI's slash commands match its docs. Prose claims were not checked page by page. | `docs/` | Optional: a page-by-page pass over Current pages' claims as its own slice. | None. |

## User's picks

Recorded 2026-11-24 at the S1 checkpoint:

- Fix: N1, N2, N3, N4, N5 (S2); M1, M2 (S3); J1 by documenting both shapes, no break (S3); D1 (S4); D2 (S5).
- Dropped: M3 (empty-list wording stays as it is).
- No change needed: E1.

## D2 pass (I-048 S5, 2026-11-24)

Mechanical, over all 25 pages labelled Current (design sections and code fences skipped): every cited file exists and every cited line is within its file; every `koteli_<crate>::…` path names a declared module or item; every `--flag` beside `koteli-cli` exists in the CLI. Nothing drifted; the 52 raw hits were examples (`src/a.rs`, a user's `.koteli/`, code being indexed) or relative links.

By hand, the oldest pages by their `as of` date, each claim against the code:

| Page | Found | Done |
|---|---|---|
| `docs/core/scheduler.md` (2026-07-26) | Matches (heap, priority formula, overlap, capacity yielding). | Re-dated. |
| `docs/core/web-tools.md` (2026-09-21) | Matches (providers and their variables, limits, cache TTL and directory). | Re-dated. |
| `docs/architecture/smart-compaction.md` (2026-07-26) | Described the TUI compacting locally; it compacts through the daemon's `conversation.compact` and applies the cut locally, compacting alone only when the daemon cannot. | Current behavior rewritten. |
| `docs/operations/self-contained.md` (2026-11-12) | "Commands … take no daemon setting" predates `--daemon`; the local state list missed `clients.json`, `remote-key.pem`, and `remotes.json`. | Fixed. |
| `docs/quality/testing-strategy.md` (2026-11-04) | Matches `gate.py`, `rust.yml`, and the pinned `rust-toolchain.toml`. | Re-dated. |
| `docs/architecture/architecture.md` (2026-11-12) | Listed two listeners and said no client transport module exists; I-047 added the TLS listener and `koteli_client::socket::Transport`, and `--daemon` skips discovery. | Fixed. |

Not read line by line: the pages checked since 2026-11-12 by the slices that changed them; their lists (RPC methods, routes, CLI and TUI commands, events, config keys, metrics, states) are held by `check_docs.py`.

