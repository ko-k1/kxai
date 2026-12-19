# I-101: the clients and the docs agree after the reset

Status: complete — 2026-12-19 (S1–S6 done, T-436 to T-441; I-101 closed)

## Goal

A name, an option, or a message for the same thing reads the same in
`koteli-cli` (its chat and `ask`), the TUI (`koteli`), and the GUI
(`koteli-gui`), or differs on purpose with the reason written; and the
docs state the behavior that ships, each page's Status line included.
This is the consistency and polish work the
[release milestones](../../docs/operations/release.md#release-milestones)
name for the reset phase, before the user's comparison at about 3,000
commits.

## Evidence

- I-048, the last consistency pass, closed on 2026-11-24
  ([audit](2026-11-24-consistency-audit.md)). The agentic core reset
  (I-087 to I-100, 2026-12-06 to 2026-12-17) then changed what a turn does
  and added side questions, forks, `/undo`, skills, extensions, and
  subagents client by client, and I-098 took the router, the compiled
  context, and the old pipeline off the default path.
- Slash commands, read from each client's table on 2026-12-17:
  - the TUI's `SLASH_COMMANDS` (`apps/tui/src/model/chat/input.rs:150`)
    has 37, the reset's among them (`/btw`, `/fork`, `/undo`, `/skills`,
    `/mcp`, `/memory`, `/plugins`, `/compact`, `/stop`);
  - the GUI's (`apps/gui/src/model.rs:49`) has 9 (`/agent`, `/graph`,
    `/help`, `/model`, `/new`, `/retry`, `/stop`, `/tasks`,
    `/unattended`), none of the reset's;
  - `koteli-cli chat`'s (`apps/cli/src/commands/chat/session.rs:29`) has
    10 (`/btw`, `/exit`, `/fork`, `/help`, `/mcp`, `/memory`, `/plugins`,
    `/skills`, `/thinking`, `/undo`), with no `/stop`, `/new`, `/retry`,
    or model choice;
  - one action, two names: showing the model's thinking is `/thinking` in
    `koteli-cli chat` and `/details` in the TUI (which takes `/thinking` as
    an alias); choosing a model is `/model` in the GUI and `/models` in the
    TUI (which takes `/model`).
- Whether each difference is on purpose is what S1 decides: `koteli-cli`
  is meant to stay simple, with few controls (the user, 2026-12-04), and
  the reset left the GUI out of its scope.

## Method

As I-048 S1: evidence from the code, the CLI's help, and the clients
driven against a scratch home (drive-cli-chat, drive-tui; the GUI from its
model and its docs, a guarded screen capture where it runs), each finding
with `file:line` or a command's output, a proposed fix, and its
compatibility cost. Where clients disagree on a name, the audit gives the
name opencode and Claude Code use, read from their docs.

Areas:

- (a) Names and options: slash commands, keys, `koteli-cli` flags, and
  config keys across the three clients.
- (b) Messages for the same event: a turn stopped, at its limit, repeating,
  interrupted, or failed; a question asked and answered; a write kept or
  undone; the daemon away; a side question and a fork.
- (c) Exit codes and `--output json`.
- (d) Docs against the code: each Current or Partial page's claims about
  what a client shows or accepts, and each page for a system off the
  default path, with its Status line.

## Scope

- In: the audit (S1); the fixes the user picks from it (S2 onward,
  grouped into slices at the checkpoint); `docs/` pages and
  `scripts/check_docs.py` surfaces where a check can hold a list to the
  code; the review.
- Out: deleting any system I-098 took off the default path, or any file
  (the user's separate decision; the audit lists their pages either way);
  wire, JSON, or persisted renames (a renamed flag or key keeps its old
  name as an alias); features a client lacks by design, unless the user
  picks one; the web dashboard; the Windows-only terminal acceptance.

## Approvals needed

- This Initiative.
- At the checkpoint, each picked item; a renamed `koteli-cli` flag, slash
  command, or config key is on the ask-first list and keeps an alias.

## Progress log

- 2026-12-17 — proposed (select-work after I-100 closed, I-100's stack
  #752–#755 still open).
- 2026-12-17 — approved ("approve I-101, start S1"). S1's plan (T-436),
  under the Initiative's approval: (1) slash commands, keys, and their
  descriptions, read from each client's tables and key handlers; (2)
  `koteli-cli` flags from `--help` of each command, and the config keys
  the docs name against the config's parser; (3) the strings each client
  shows for the same event, read from their renderers, and the CLI's and
  TUI's driven on the mock provider (drive-cli-chat, drive-tui) where a
  string is built at run time; (4) exit codes and `--output json` from
  `koteli-cli` run against a scratch home with and without a daemon; (5)
  the docs: the interaction model's client sections against (1)–(4), and
  each page for a system off the default path, with its Status line; (6)
  opencode's and Claude Code's names, from their docs and the installed
  binaries, for each name the clients disagree on. Written to
  `.agents/plans/2026-12-17-i101-consistency-audit.md`; no code changes.
- 2026-12-17 — S1 done (T-436): the audit, picked by the user ("take the
  recommendations, start S2"); the queue split into S2 (`koteli-cli chat`),
  S3 (messages and output), S4 (docs), S5 (the review).
- 2026-12-18 — S2 (T-437) built N1, N3, N4, N6, N7, N8 with three
  departures from the picks, each for a reason found while building: (a)
  N3's `chat --model <provider/model>` is not built: LM Studio, OpenRouter,
  and Kilo name models with a slash (`openai/gpt-oss-20b`), so splitting
  `--model` at its slash would send `chat --model openai/gpt-oss-20b` to
  the `openai` provider, a break for the user to decide; (b) N8's `Ctrl+J`
  is not taken in the TUI, where it moves the focus to the pane below
  (`Ctrl+H/J/K/L`); the GUI already had it, so the GUI takes `Alt+Enter`
  instead and `Alt+Enter` adds a line in all three; (c) N1's Ctrl+C at a
  prompt in the input box's terminal needs one Enter after the stop: that
  answer is read by the terminal's own line reading, which cannot be
  called off, and left running it would take the box's first keys.
  The live checks (a slow stub model, in a pty and against a scratch
  daemon) found three more, fixed here with tests seen failing first: the
  stop's line now says what the daemon kept, for a turn stopped before any
  tool call completed is dropped (I-092 D33) and the first line claimed it
  was kept; a resumed chat finishes its `cancel_turn` request before it
  goes on, for one dropped mid-request left its answer on the control
  connection and the next request failed ("response ID mismatch", then
  exit 1); and `chat --resume` flushes its `> ` prompt, which waited in
  std's buffer until the next line (older than this Initiative). For S3:
  `ask`'s Ctrl+C says "keeping what it changed" whatever the daemon kept,
  for it exits before the turn's end arrives, and an `ask` whose turn
  another client stops exits 1 with `daemon chat error: Invalid response:
  chat session interrupted`.
- 2026-12-18 — S2 done (T-437), PR #758: the user, "skip both, close S2
  and start S3": `chat --model <provider/model>` and the TUI's `Ctrl+J`
  are not built, and S4 writes both as on purpose beside N2 and N9.
- 2026-12-18 — S3 starts (T-438), its plan under the Initiative's
  approval, each behavior with a test seen failing first:
  - N5: the GUI already takes `/models` (`apps/gui/src/model.rs:133`,
    since `31177b6f`, 2026-12-01; the audit read only its command table
    and an unrelated `input.rs` line). A GUI test pins `/models` with and
    without a model, seen failing with the alias taken out.
  - N10: the help lines of `task`, `agent`, `trace`, `world`, `memory`,
    `peer`, and `grant` (`apps/cli/src/lib.rs`) name `[subagents]
    run_coding_task = true`; a `koteli-cli --help` test.
  - M1: `koteli_protocol::wording::undo` holds the `/undo` sentences in
    the CLI's words, whose verb the shared description uses ("Took back
    the last turn …"): the files restored, the delegated task's merged
    change kept, each change not taken back, a refused undo, a daemon that
    cannot undo. `koteli-cli chat` (`render.rs`, `session.rs`,
    `resume.rs`) and the TUI (`app/chat/turn.rs`) use them; the TUI words
    a daemon it cannot reach with `daemon_not_reachable`. Tests: the TUI's
    `undo_notices` and the CLI's `undo_line` on the shared words.
  - M2: one sentence in `koteli_protocol::wording` for a daemon that runs
    no coding tasks; the daemon's refusals (`NO_WORLD` in
    `daemon/application.rs`, a peer's task in `peers.rs`) use it. The
    daemon's status gains an optional `coding_tasks` (`false` without the
    task runtime, absent from older daemons, of which a client says
    nothing); `DaemonClient` keeps it at connect; `task list`, `task
    stats`, `agent list`, and `world status` print the sentence on such a
    daemon and exit 0, their JSON unchanged. Compatibility: an additive
    optional field, the compatibility rule's default; `--output json
    status` gains it. Tests: the four renderers with a gateway answering
    `false`, `true`, and nothing; the daemon's status with and without
    the runtime; a status without the field reads as unknown.
  - M3: a daemon that answers and refuses this client is a new
    `ClientError::Refused` from connecting, and discovery returns it
    instead of "no daemon endpoint was reachable"; one sentence in
    `koteli_protocol::wording` names the address, the daemon's reason, and
    how to get a token; `koteli-cli` (exit 3 kept), the TUI, and the GUI
    show it through one `ClientError` helper. Tests: connecting to a
    listener that refuses; the CLI's mapping and exit status.
  - M4: one style: a list with nothing in it prints `No <things>.` and
    its hint on one line, as `mcp list`, `skills list`, and `extension
    list` print, and as Claude Code and opencode word an empty list; a
    part of a listing of several parts keeps `(none)` under its header.
    `session list`, `audit`, `clients`, `remote list`, `memory list` with
    both parts empty, and `world entity` move to it. I-048 dropped its M3
    ("empty-list wording stays as it is"), so the `(none)` style the audit
    calls I-048's choice never was one. Tests: each renderer's empty case.
  - J1: `--output json peer list` prints one JSON line per peer (name,
    address, node id, public key, fingerprint; never its token) and
    nothing when there is none, as `remote list` does. Test: both cases.
  - Docs: the interaction model's passages for these, and `CHANGELOG.md`.
- 2026-12-18 — S3 done (T-438), PR #759, built as planned except:
  - M3: the TUI kept a connect failure's reason in `status_message` but
    drew it only while connected, so the planned helper alone would have
    shown nothing (seen driving it in a pty against a daemon refusing its
    token). `ConnectionState` now keeps the refusal, and the disconnected
    screen and the notice of a message sent name it.
  - M4: `world entity`'s all-empty case is not built: a daemon gives every
    tracked file a `file:` entity and refuses an untracked one (seen live),
    so the line could never show; `(none)` stays under its parts.
  - M2: a peer's refusal in `peers.rs` keeps its own sentence, which also
    covers a daemon with coding tasks and no project on disk
    (`repository_mode = "memory"`), where the shared one would be wrong.
    Five linked tests that found `No tasks.` on a default daemon to show
    that no task was made now read the JSON's empty list.
  - The work was built in one tree and pushed once as a WIP commit
    (`feat/i101-s3-messages`); the PR's branch holds it as one commit per
    concern on `origin/dev`, PR #758 having merged.
- 2026-12-18 — S4 done (T-439), PR #760: D1–D4 and the four differences
  written as on purpose. The `check_docs.py` surfaces hold each client's
  commands to its own section, as the TUI's were; the GUI's found
  `/unattended` written only with its argument inside the backticks, and its
  list also gained `/model`. The five Status lines keep their labels and
  dates, since how much is built did not move. S5, the review, is next.
- 2026-12-18 — S5 (T-440) reviewed `b10f9f65..abd3897b` and fixed F1
  (`/undo` after a stop that dropped the turn), F2 (`CHAT_COMMANDS`), F3
  (the CLI chat's missing commands written as on purpose), and a nit, each
  in T-440. Run live, the review found F4: a stop while a command runs
  takes the daemon's 10 s grace, the command runs on, and the chat cannot
  quit until it ends. Its cause is in the daemon's turn and command code,
  older than this Initiative, so S5 stays open until the user picks: fix
  it here, or defer it.
- 2026-12-19 — the user chose to fix F4 here ("yes"), as S6 (T-441), and
  agreed its plan ("agree"). A stop now ends the host command it
  interrupts (`e7986726`): its test failed first, and live the stop line
  showed at once, the chat quit at once, `kotelid` stopped on `SIGTERM`,
  and `/undo` still took back what the stopped command changed. S5 and S6
  done; the exit criteria are evidenced; I-101 closed.
