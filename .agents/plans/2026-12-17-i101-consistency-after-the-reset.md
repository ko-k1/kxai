# I-101: the clients and the docs agree after the reset

Status: approved — 2026-12-17 (the user: "approve I-101, start S1"; S1, T-436)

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
