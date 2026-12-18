# Consistency audit after the reset (I-101 S1)

Status: picked 2026-12-17 (T-436); the fixes run as I-101 S2 to S4.

Where `koteli-cli` (its chat and `ask`), the TUI (`koteli`), and the GUI
(`koteli-gui`) disagree after the agentic core reset, and where the docs
no longer state what ships. Each finding gives its evidence, a proposed
fix, and the fix's compatibility cost. Evidence comes from the code, from
`koteli-cli` run in a scratch home against a default `kotelid` on the
offline `mock` provider (built at `4d740dda`, I-100 S4's code), and from
the docs. The names opencode and Claude Code use come from their docs,
read 2026-12-17: Claude Code's
[commands](https://code.claude.com/docs/en/commands) and
[interactive mode](https://code.claude.com/docs/en/interactive-mode), and
opencode's `services/site/src/docs/content/cli/tui.mdx` and `keybinds.mdx`
at its `HEAD`.

The vocabulary is fixed since 2026-11-30 (`ba30e115`, `98f73e28`, the
glossary): **session** for the unit of work, **conversation** for its
messages. I-048 N1 had chosen "conversation" for both; the change was on
purpose, so the TUI and GUI saying "session" is not a finding. Claude
Code's and opencode's docs use the words the same way.

## The same action in each client

| Action | `koteli-cli chat` | TUI | GUI | Claude Code | opencode |
|---|---|---|---|---|---|
| Stop the running turn | nothing (see N1) | `Esc` twice, `/stop`; `Alt+i` from the graph's root card | `Esc`, `/stop` | `Esc`, `Ctrl+C` | `Esc` |
| Add a line | nothing; only a paste keeps its lines | `Alt+Enter`; `Shift+Enter`, `Ctrl+Enter` on kitty-protocol terminals | `Shift+Enter` | `\`+`Enter`, `Ctrl+J`, `Shift+Enter` where the terminal sends it | `Shift`, `Ctrl`, or `Alt`+`Enter`, `Ctrl+J` |
| Choose the model | `--provider` and `--model` at start | `/models` (`/model` an alias) | `/model` | `/model` | `/models` |
| Open an earlier session | `chat --resume <id>` | `/sessions` | the sidebar | `/resume` (`/continue`) | `/sessions` |
| Start a new session | a new process | `/new` | `/new` | `/clear` (`/new`, `/reset`) | `/new` |
| Take back the last turn | `/undo` | `/undo` | nothing | `/rewind` (`/undo`, `/checkpoint`), `Esc` twice | `/undo`, `/redo` |
| Ask aside | `/btw` | `/btw` | nothing | `/btw` | `/btw` |
| Fork | `/fork` | `/fork` | nothing | `/fork`, `/branch` | "fork session from message", no default key |
| Show the model's thinking | `/thinking` | `/details` (`/thinking` an alias), thoughts and tool details | nothing | `Ctrl+O`, the transcript | "toggle thinking blocks", no default key |

## (a) Names and options

| ID | Mismatch | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| N1 | `koteli-cli chat` cannot stop a running turn. Nothing under `apps/cli/src/commands/chat/` calls `cancel_turn`, and only `ask` handles `Ctrl+C` (`apps/cli/src/commands/ask.rs:228`); the composer owns `Ctrl+C` only while the user types (`composer.rs:6-8`). So `Ctrl+C` during a turn kills the process, and with `--resume` the daemon's turn would go on. Every other client and both references stop a turn with one key. | `apps/cli/src/commands/chat/session.rs`, `resume.rs`; `ask.rs:228` | `Ctrl+C` while a turn runs stops it (`cancel_turn`, as `ask` does) and leaves the chat open; `Ctrl+C` at an empty box still quits. | None (additive). What `Ctrl+C` does now is read from the code; the slice drives it first. |
| N2 | The TUI stops a turn on `Esc` twice, the GUI on `Esc` once, as Claude Code and opencode do. | `apps/tui/src/update/chat.rs:253`; `docs/agents/interaction-model.md:974` | Keep the TUI's two presses and write why (its `Esc` also leaves pickers and the composer's state), or stop on one, as the GUI. | None either way. |
| N3 | `chat` and `ask` start the same turn with different options: destructive tools without asking are `chat --allow-destructive` and `ask --yes`; the model is `chat --provider` with `--model <name>` and `ask --model <provider/model>`; only `chat` takes `--api-key` (a secret on a command line, which every process here can read; `login` reads a key on stdin), `--temperature`, `--system`, and `--workers` and `--repo-path` "for coding tasks", which only matter with `[subagents] run_coding_task = true`. | `koteli-cli chat --help`, `koteli-cli ask --help` | `chat` takes `--yes` (`--allow-destructive` kept as an alias) and `--model <provider/model>` (the two-flag form kept); `--api-key` warns that it is visible and names `login`; `--workers` and `--repo-path` hidden from the help. | Aliases kept, no break. Removing `--api-key` later would be a break (ask first). |
| N4 | Showing the model's thinking is `/thinking` in `koteli-cli chat` ("show the model's thinking in full, or fold it") and `/details` in the TUI ("Toggle thoughts and tool details", `/thinking` an alias). | `apps/cli/src/commands/chat/session.rs:29`; `apps/tui/src/model/chat/input.rs:181,247` | `koteli-cli chat` takes `/details` as an alias; each description says what it shows. | None. |
| N5 | Choosing the model is `/model` in the GUI and `/models` in the TUI (which takes `/model`); Claude Code says `/model`, opencode `/models`. | `apps/gui/src/model.rs:49`; `input.rs:239` | The GUI takes `/models` as an alias, as the TUI takes `/model`. | None. |
| N6 | `koteli-cli chat` breaks the vocabulary: `/fork` "go on in a copy of this conversation" copies the session (the TUI says "a copy of this session"); `/btw`'s usage line says "the answer is not added to the session", its own table "not added to this conversation" (the table is right); `ask --unattended` sets "the conversation's unattended mode", a session's. | `apps/cli/src/commands/chat/session.rs:29-80` and its `/btw` usage line; `ask --help` | The three phrases follow the vocabulary. | None (text). |
| N7 | One command, three descriptions: `koteli-cli chat` writes them in lower case ("show the commands", "take back the last turn"), the TUI and GUI capitalized ("Show slash commands", "Take back the last turn and its file changes"); I-048 N4 made the TUI and GUI agree, before `koteli-cli chat` had commands. | the three tables | One description per shared command for all three clients, kept in `koteli_protocol::wording` as I-048's shared sentences are. | None (text). |
| N8 | Adding a line: the TUI uses `Alt+Enter` (and `Shift+Enter` or `Ctrl+Enter` where the terminal speaks the kitty protocol), the GUI `Shift+Enter`, `koteli-cli chat` nothing. `Ctrl+J` works in any terminal for Claude Code and opencode. | `interaction-model.md:755`, `:993`; `composer.rs` | `Ctrl+J` and `Alt+Enter` add a line in `koteli-cli chat` and the TUI, and `Ctrl+J` in the GUI. | None (additive). |
| N9 | The GUI has none of the reset's commands (`/btw`, `/fork`, `/undo`, `/skills`, `/mcp`, `/plugins`, `/memory`, `/compact`); the reset left the GUI out of its scope. | `apps/gui/src/model.rs:49` | Keep, with the reason written in the interaction model's GUI section, or pick commands to build. | None to keep; building one is new work. |
| N10 | Seven top-level commands serve systems a default daemon does not run (they need `[subagents] run_coding_task = true`): `task`, `agent`, `trace`, `world`, `memory`'s project part, `peer`, and `grant`. `koteli-cli --help` lists them beside the rest without saying so. | `koteli-cli --help`; `crates/application/src/daemon/application.rs:746` | Their help lines say "(with `[subagents] run_coding_task = true`)". Hiding or removing them waits on the user's decision about the systems I-098 took off the default path. | None (text). |

## (b) Messages for the same event

| ID | Mismatch | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| M1 | The same `/undo` result, two wordings. Nothing changed: the TUI's "Removed the last turn; it left no file changes to undo.", the CLI's "Took back the last turn; it changed no files."; files restored: "Undid the last turn and restored …" and "Took back the last turn and restored …"; a delegated task's merge: "The turn's delegated coding task merged its change; that stays." and "The coding task it delegated keeps its merged change.". Only "Not taken back: …" is shared. The TUI also words a missing daemon here itself ("Cannot reach the daemon; nothing was undone: …"), not with `daemon_not_reachable`. | `apps/tui/src/app/chat/turn.rs:337-420`; `apps/cli/src/commands/chat/render.rs:45-70` | One set of sentences in `koteli_protocol::wording`, used by both. | None (text). |
| M2 | A system that is off says so in one command and not in the next. On a default daemon `world status` prints "World v0: 0 entities tracked" and exits 0, while `world entity src/lib.rs` exits 2 with "this daemon keeps no world: a daemon keeps one under its home only with `[subagents] run_coding_task = true`"; `task list` and `task stats` print "No tasks." and `agent list` "No agents.", though creating a task fails with "this daemon runs no tasks: set [subagents] run_coding_task = true". | `koteli-cli` against a default daemon; `application.rs:746` | Each command for such a system says, in one shared sentence, that this daemon does not run it and how to turn it on; lists keep exit 0. | Text only; JSON unchanged. |
| M3 | A daemon that answers but refuses the client's token is reported as missing: "daemon not reachable: daemon not found: no daemon endpoint was reachable; default endpoint (127.0.0.1:42137): daemon error: authentication required". Seen from a scratch home while another home's daemon held the default port. | `koteli-cli status` from a home with no endpoint record | Say that a daemon answered at that address and refused this client's token, and how to get one (`koteli-cli pair`, or the home it belongs to). | Text only; exit 3 kept. |
| M4 | Empty lists in two styles: a header and `(none)`, with a hint where one exists (`session list`, `memory list`, `audit`, `clients`, `remote list`: I-048 M3's choice), and `No …` with a hint (`mcp list`, `skills list`, `extension list`, `peer list`, `task list`, `task stats`, `agent list`). | `koteli-cli` against a default daemon | One style for every list. | Text only; JSON unchanged. |

## (c) Exit codes and output

| ID | Finding | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| J1 | `koteli-cli --output json peer list` prints the text `No peers.`, not JSON. | `koteli-cli --output json peer list`, a default daemon | Print what the other lists print in JSON when empty. | A JSON change that fixes a bug. |
| E1 | No other mismatch. On a default daemon every list exits 0, a bad task id 2, `ask` with no model 3, as documented (`interaction-model.md:405-412`); the empty JSON lists are an array (`task list`, `agent list`) or no line (the NDJSON lists), as I-048 J1 documented. The exit codes with no daemon at all were not rerun: the user's daemon holds the default port (I-048 E1 recorded them). | the same runs | None. | — |

## (d) Docs against the code

| ID | Finding | Where | Proposed fix | Compatibility cost |
|---|---|---|---|---|
| D1 | Pages for systems that run only with `[subagents] run_coding_task = true` do not say so in their Status lines: the model router's task routing (`docs/operations/model-router.md`, as of 2026-11-19), adaptive orchestration (`docs/core/adaptive-orchestration.md`, 2026-11-28), the task system (`docs/core/task-system.md`, 2026-11-12), workflows (`docs/core/workflow.md`, 2026-11-14), and the scheduler (`docs/core/scheduler.md`, 2026-11-24). The execution runtime, Semantic World, project memory, context compiler, and interaction routing pages do. | the five Status lines | Each Status line says what of its system runs on a default daemon and what only with the option. | None. |
| D2 | The `ask` exit status names "calls that keep failing" among the stops a turn completes after; I-098 A5 removed that stop. | `docs/agents/interaction-model.md:408-409` | List the stops that exist: the turn limit and a repeated call (I-100 S2). | None. |
| D3 | The stopped-turn list names `Alt+i` as the TUI's interrupt. `Alt+i` works only from the graph view's root card (`docs/operations/node-graph.md:237`); in the chat view it is `Esc` twice or `/stop` (`interaction-model.md:923`). ADR-0017 says the same, as accepted text, and is left. | `docs/agents/conversational-agent.md:1004` | Name the chat view's keys, then the graph's. | None. |
| D4 | `koteli-cli chat`'s ten slash commands are not listed in the interaction model's CLI section: only `/thinking` and `/undo` are named. `check_docs.py` holds the TUI's table to its docs (I-048 D1), but not `koteli-cli chat`'s or the GUI's, whose section names its nine unchecked. | `interaction-model.md` §CLI; `scripts/check_docs.py` `SURFACES` | List them, and add `check_docs.py` surfaces for `koteli-cli chat`'s and the GUI's tables. | None. |

## Checked, not mismatches

- "Session" in the TUI and GUI, and `koteli-cli session list`: the 2026-11-30 vocabulary.
- Every flag in `koteli-cli`'s help is named in the interaction model, and `check_docs.py` holds the CLI's commands, the daemon's config keys and options, protocol methods, and HTTP routes to their docs.
- The daemon's own stop lines (the turn limit, a repeated call) are the turn's answer, so every client shows the same text.

## User's picks

2026-12-17, the user: "take the recommendations, start S2".

- Fix, S2 (`koteli-cli chat`): N1, N3, N4, N6, N7, N8.
- Fix, S3 (messages and output): N5, N10, M1, M2, M3, M4, J1.
- Fix, S4 (docs): D1, D2, D3, D4.
- Keep, each with its reason written in the interaction model (S4): N2
  (the TUI stops a turn on `Esc` twice) and N9 (the GUI has none of the
  reset's commands; building them is not picked).

2026-12-18, the user: "skip both, close S2 and start S3": N3's `chat
--model <provider/model>` and N8's `Ctrl+J` in the TUI are not built; S4
writes both as on purpose.

Corrections found in S3 (T-438): N5's GUI already took `/models`
(`apps/gui/src/model.rs:133`, since `31177b6f`, 2026-12-01), so only a
test was missing; M4's `(none)` style was never I-048's choice, as I-048
dropped its M3 and kept the wording as it was.
