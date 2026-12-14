---
title: "ADR-0025: Commands and writes in the project"
tags: [adr, decision, workspace, shell, undo, writes, security, interruptions]
related: [0017-interrupted-work-resumes.md, 0024-subagents.md, ../agents/conversational-agent.md, ../core/security-model.md, ../core/workflow.md, ../quality/parity-baseline.md]
priority: recommended
reading_order: 25
---

# ADR-0025: Commands and writes in the project

Status: **Current — accepted decision; Decisions 1 to 6 built on the
default path (I-098 S4, S4b), and S7's review built `/undo` naming what it
could not take back (Decision 3's limits)** as of 2026-12-14. It answers findings B1–B3 and C2 of the
[process audit](../../.agents/plans/2026-12-13-process-audit.md#b-commands-and-writes),
which the user sent to an ADR at S1's checkpoint ("all as recommended").
The user accepted its six Decisions as proposed on 2026-12-13 ("yes"),
with the security-boundary, persisted-format, and configuration changes
its Consequences list. Built with the user's choices of 2026-12-14 (each
as recommended): under `[subagents] run_coding_task = true` chat turns
stage as before; undo records stay format
version 1 (each file's earlier content), written again after each write and
command, and there is no version 2. As built: a command is snapshotted
before and after itself rather than per batch, one write or command of a
turn at a time, and the file tools record earlier contents as they write;
without `git` an agent's command is refused, since nothing could hold it
to its files; a turn's runs of the project's checks reach only the world,
so a default turn keeps none (C1, S5). As built in S7, the review of
I-098, each finding as the user chose on 2026-12-14: `/undo` names what it
could not take back, its record keeping the notes in an optional field of
format version 1; an agent's command in place keeps what it changed
outside its part, named and in `/undo`, where putting it back reverted a
file the user saved while it ran; a default daemon's `/undo` writes the
working tree, where the store's commit copied the whole project, build
output included, into the content store; and each turn's end prunes the
snapshots' objects older than a day that the index no longer holds. As
built in S4b: an `oci` command's changes are
written when it ends, each file only if the project did not change it
meanwhile, and recorded with no snapshot; `run_checks` in place has the
cold limit per check and validation's host environment, without its
credential-named variables; the hidden-path check splits a command's words
at the shell's separators, `=`, `,`, and braces, matches their globs, and
asks of a `[[command_tool]]`'s values too; and, for the cap the
Consequences ask, a snapshot leaves out a file over 16 MiB that no
snapshot holds (one untracked 1 GiB file made the first take 19.8 s and
store 1,024 MiB), a command that changes one saying `/undo` cannot take
that change back.

**Date:** 2026-12-13

## Context

A chat turn's writes go to an in-memory overlay, committed to the project
when the turn ends. That covers the file tools' writes, a command's,
`create_image`'s, and its change agents' (ADR-0024 Decision 4). Commands
have to see those writes, so each `bash` call copies every file the workspace lists into a
new temporary directory, runs there, reads every file back, and stages
what changed. The copy leaves out what the agent policy hides (`.env`,
keys, `target/`, `node_modules/`) and `.git/`. `run_checks` builds the
project with the turn's staged files in validation's warm slot, a second
checkout with its own `target/` and cargo home. Each commit also writes
koteli's content store (`store/`: blobs, trees, `commits.jsonl`) beside
git.

What that costs, as measured by the audit:

- `bash true` took 514–628 ms on this repository, every call.
- `git` fails in every call ("not a git repository"): 30 of the 667
  commands in the kept parity runs ran `git`, in 10 runs, and one model
  went on to probe `ls -a .git`.
- Every `cargo` command starts cold: `cargo check -p koteli-shared` took
  7.7 s twice through `bash`, and 6.7 s then 0.24 s in the project. 196 of
  the 667 commands ran `cargo`.
- `npm test` would find no `node_modules`.
- Warm slots took 20 GB and 305 MB in two of the user's projects, the
  content store 17 MB in one.
- [P30](../quality/parity-baseline.md#p30-2026-12-13), a fix and its test
  in a project with dependencies under git, then what `git status` shows.
  The five reference harnesses passed, each naming the user's uncommitted
  `README.md` edit from its own `git status`. koteli was PARTIAL: its fix
  and test were right, but it answered that the project "isn't a git
  repository". Its `run_checks` took 5.9 s, cold in the warm slot, though
  the project's own `target/` held the build.

What the overlay buys today:

1. Commands see the turn's writes. This is why the copy (B1) and the warm
   slot (B2) exist.
2. `/undo` takes a whole turn back, a command's changes included.
3. Commands do not see what the policy hides, unless they name it by an
   absolute path, which the risk check confirms first.

Since I-092 a stopped or failed turn commits its writes too
([ADR-0017](0017-interrupted-work-resumes.md) Decisions 6 and 7). The
overlay therefore no longer keeps an unfinished turn's work off the
project. Only a turn stopped before any tool call is rolled back, and it
has nothing to roll back. A kill or crash still loses the staged writes:
D34 recorded that as a limit, and declined writing through as the
reference harnesses do because "it gives up the turn's single commit and
its transactional shell, a security boundary". This ADR takes that up.

How the reference harnesses do it, read from each one's docs and its
installed build:

| Harness | Commands run in | Writes | Undo |
|---|---|---|---|
| Claude Code 2.1.346 | the project; its sandbox is opt-in ("Sandboxing is off until you turn it on") | to the files as made | `/rewind` (alias `/undo`): "Every prompt you send that starts a turn creates a new checkpoint" of the files its edit tools changed, with later command changes to those files; "A file that only Bash commands changed isn't tracked"; kept about 30 days |
| opencode 2.4.6 | the project ("where it searches files and runs shell commands") | as made | `/undo` reverts the latest message and the work after it, from snapshots in a git directory of its own (`--git-dir` in its data, `--work-tree` the project, its own index, `write-tree`); "Project is not a Git repository" and "Snapshots are disabled" in its build |
| Kilo 7.8.18 | the project (an opencode fork) | as made | `/undo` from snapshots, "enabled by default": `git write-tree` "before and after each agent step", in a git directory outside the project, following `.gitignore`; skipped "if Git is unavailable or the workspace is not a Git repository"; "Modifications made outside of tasks ... aren't included" |
| Codex 0.174.0 | the project, in its sandbox | as made | none: no `/undo`, and its build skips "legacy ghost_snapshot" lines, so the earlier ghost-commit undo is gone (read from the build; UNVERIFIED in its source, whose paths moved) |
| pi 1.8.0 | the project | as made | none built in; an example extension runs `git stash create` at each turn and applies it on a fork |

Sources: Claude Code's
[checkpointing](https://code.claude.com/docs/en/checkpointing) and
[sandboxing](https://code.claude.com/docs/en/sandboxing) pages, Kilo's
[checkpoints](https://kilo.ai/docs/code-with-ai/features/checkpoints) page,
opencode's [TUI](https://opencode.ai/docs/tui/) page, and the strings of
the installed opencode and Codex builds and pi's installed package. In
I-092 S1 each of them kept the files it had written before a stop, as each
writes them as it goes
([interruptions](../quality/parity-baseline.md#interruptions-2026-12-10)).

## Decision

1. **Commands run in the project.** `bash` and `[[command_tool]]` run with
   the turn's root, or the call's `workdir` under it, as their directory.
   `git` then sees the repository, `cargo` reuses `target/`, and `npm`
   finds `node_modules`; nothing is copied or read back.
   - `[agent_shell] mode = "transactional_host"` becomes `"host"`, the
     default. The old name is read as `"host"` with a warning, and a
     migration guide says so.
   - `mode = "oci"` keeps its container and its filtered copy, the
     confinement for a user who asks for one. What the command changed is
     written to the project when it ends, as the file tools write.
   - `mode = "disabled"` is unchanged.
2. **Every write lands as it is made.** The file tools, `create_image`, a
   command, and change agents write the project's files at once. There is
   no turn overlay and no turn commit.
   - A turn's later calls, its agents, `run_checks`, the user's editor,
     and another session see each write as it is made, as in every
     reference harness.
   - A change agent's write outside its part's files is still refused
     (ADR-0024 Decision 4).
   - A turn's runs of the project's checks are kept against the files as
     the turn left them, as today they are kept against what it committed.
   - Chat turns no longer use the content store (C2) or the multi-file
     transaction and its recovery at start. Both stay for
     `run_coding_task`'s pipeline, whose workers keep their overlays under
     `[subagents] run_coding_task = true`.
3. **`/undo` restores what the turn changed, from snapshots.**
   - **When.** Before and after each tool batch that may write (a file
     tool's write, a command, an `agent` call), the daemon records the
     project's tree, as opencode and Kilo do.
   - **Where.** A git directory of its own under
     `~/.koteli/runtime/<project-hash>/snapshots/` (`--git-dir` there,
     `--work-tree` the project, its own index). The project's own `.git`
     is never touched and need not exist.
   - **What.** A snapshot follows `.gitignore` and the agent policy, so it
     copies neither build output nor secrets.
   - **The record.** The turn's undo record names, for each file a batch
     changed, its content before the turn's first change to it and after
     its last (format version 2; version 1 records still load). It is
     written at the turn's first such batch, so a turn whose daemon was
     killed can be undone after the restart.
   - **The undo.** `/undo` takes the turn back as it does today. Each such
     file goes back to its earlier content and each file the turn created
     is deleted. The whole undo is refused before anything is written if
     any of them changed since the turn left it. Turns go newest first.
   - **Limits.** A file the policy or `.gitignore` hides is not undone, and
     `/undo` names it. Without `git` on the `PATH`, the daemon keeps only
     the file tools' earlier contents, as Claude Code does, and `/undo`
     names what it could not take back.
4. **A stop or a crash keeps what is on disk.** An interrupted, failed, or
   stopped turn has nothing left to commit. ADR-0017 Decisions 6 and 7
   keep their conversation rules (the completed calls kept, "go on"
   offered) and lose their commit step. D34's limit, that a kill or crash
   loses the staged writes, goes.
5. **`run_checks` runs where `bash` runs**: in the project with its own
   `target/` on the host, or in the container under `oci`. A check after
   the model's own `cargo test` is then warm. The warm slot serves only
   `run_coding_task`'s validation. Slots that chat turns made are the
   user's to delete, and the migration guide says where they are.
6. **The risk check asks before a command that names a hidden path.**
   With commands in the project, a known command such as `cat .env` would
   read what the policy hides from the file tools. The check asks before
   any command whose words name a path the agent policy hides, or `.git/`.
   Like the rest of the check, this is a usability guard, not a boundary.
   An auto turn already asks before every command unless the session
   allowed them (I-087 D1), and `mode = "oci"` remains the confinement.

## Rationale

- The overlay's costs fall on every command (B1) and on disk (B2, C2), and
  it breaks `git` and installed packages. None of the five reference
  harnesses pays them.
- Most of what it protected is gone. Since I-092 an unfinished turn's
  writes land anyway, and a command could always reach outside its copy by
  an absolute path once confirmed.
- Snapshots keep `/undo` covering a command's changes, which Claude Code's
  checkpoints do not. They cost less than the copy every call takes today.
  Measured on this repository (1,148 files, `target/` ignored):
  - the first snapshot took 0.55 s and 11 MB;
  - an unchanged one took 9 ms, and one with a file changed 15 ms;
  - restoring one file took 5 ms.
- Snapshots are taken per batch rather than per turn. A change the user or
  another session makes while the model is thinking then falls between
  batches, and the turn's undo leaves it alone.
- git, not koteli's own store, because git's index skips files whose size
  and time have not changed. That is what makes an unchanged snapshot near
  free. Building the same in the content store would keep C2.

## Consequences

- **The security boundary changes; this is the user's to approve.**
  - On the host, commands can read the files the agent policy hides, and
    `.git/` with its hooks, as in every reference harness.
  - Their writes land at once, with no review before they land.
  - The file tools still refuse hidden paths, Decision 6 asks before a
    command names one, and `mode = "oci"` confines commands as before.
- Two turns running at once in one project, such as two tabs or a fork,
  see each other's writes as they are made. An undo refuses a file that
  either turn changed since.
- A file the user saves during one of the turn's batches is in that
  batch's change, so `/undo` may take it back. Claude Code's docs say the
  same of its checkpoints. The undo is refused if the file changed again
  after the turn.
- A project whose untracked, unignored files are large (a dataset without
  a `.gitignore`) makes the first snapshot slow and large. S4 measures it
  and sets a cap on what a snapshot takes.
- Persisted and configured formats change, which needs the user's
  approval: the undo record (version 2), the snapshot directory, and
  `[agent_shell] mode`'s default and name, the old name still read. S4 adds
  a migration guide and amends ADR-0017's Status for Decisions 6 and 7.
- Pages S4 changes: the
  [conversational agent](../agents/conversational-agent.md) (tools, undo,
  stops), the [security model](../core/security-model.md) (process
  execution), [workflow](../core/workflow.md) (`run_checks`),
  [configuration](../architecture/configuration.md), and the
  [interaction model](../agents/interaction-model.md).

## Alternatives considered

- **Keep the overlay and make the copy cheaper**, for example by copying
  `.git` and pointing `CARGO_TARGET_DIR` at the project's `target/`. `git`
  would still show a different tree from the user's, and cargo keys its
  fingerprints by path, so the project's own crates would still rebuild in
  every copy. Every cost but part of the first remains.
- **Commands in the project, file tools still staged.** A command would
  then not see the turn's edits, which is the reason the copy exists.
- **Write as made, undo only the file tools' writes**, Claude Code's
  shape, without git. This is simpler, but `cargo fmt`, `sed -i`, or a
  generator's changes would stop being undone, which `/undo` covers today.
  It is kept as the fallback when `git` is missing.
- **Snapshot only at the turn's start and end.** A turn's undo would then
  take back whatever anyone changed while it ran.
- **Snapshots in koteli's content store.** This rebuilds git's index for
  the same result and keeps C2.
- **Keep `transactional_host` as an option beside `host`.** That means two
  write paths to keep correct, and neither the audit nor P30 shows a user
  who needs it. It is not proposed unless the user asks.

## Verification

S4 shows each Decision where it happens, in linked tests on the fixture
model:

- `git status` run by `bash` shows the turn's write.
- A second `cargo test` reuses the first one's build.
- `run_checks` builds in the project's `target/`.
- `/undo` takes back a file tool's write and a command's, and is refused
  after a later edit by the user.
- A turn stopped mid-way, and one whose daemon was killed with `SIGKILL`,
  keep their writes, and `/undo` after the restart takes them back.
- `cat .env` is asked first.
- `mode = "oci"` still runs in its copy.

S6 ran P1–P10 and P30 live on LM Studio and Kilo against the baseline
([I-098 live](../quality/parity-baseline.md#i-098-live-2026-12-14)): P30 passed on
both, each answer naming the user's edit from `git status`.

## Related documents

- [ADR-0017: interrupted work resumes](0017-interrupted-work-resumes.md)
- [ADR-0024: subagents](0024-subagents.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Security model](../core/security-model.md)
- [Parity baseline](../quality/parity-baseline.md)
