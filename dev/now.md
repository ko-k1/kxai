---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-13
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-017
- **Status**: approved (2026-11-13; the user chose "Subdir staging recovery" over designing complexity into the mode policy, from a one-line summary of this scope)
- **Outcome**: a crash in the middle of any daemon commit is recovered at the next `kotelid` start, wherever the commit staged. Today a chat turn rooted in a subdirectory stages its commit under `<subdirectory>/.koteli/store/transactions` (`crates/infrastructure/src/repository/transaction.rs:15`), but start-up recovery runs for the project root only (`crates/application/src/daemon/bootstrap.rs:258`). A crash there leaves half-installed files that nothing undoes, and every later turn rooted in that subdirectory fails with `RepoError::InterruptedTransaction`. Also, a daemon chat undo commits through `FilesystemRepository::try_create` (`crates/application/src/chat_undo.rs:315`), so its blobs and commit log land in `<root>/.koteli/store`, inside the project I-016 emptied.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below). Among Partial and reopened rows this is integrity of the user's working tree: a half-applied change with no recovery path. Found during I-016 S2 and deferred at its close.
- **Source gaps**: [Rollback](gaps.md#workflow-pipeline) (Done; reopened by this finding) and [Tree store](gaps.md#repository) (undo's store); owning page [repository model](../docs/core/repository-model.md#recovering-an-interrupted-commit-design).
- **Scope**: S1 designs it in the repository model page: evidence with code citations (every caller that commits under a root other than the project root, which store each uses, what recovery reads), options (for example, stage under the project root for every root; record each root that staged in the project's runtime directory and recover each at start; scan the project at start), constraints (rename stays on one filesystem; links; a second daemon), unknowns, and a recommended build slice with observable acceptance. S2 builds it. S3 makes a daemon chat undo commit through the runtime store.
- **Non-goals**: recovering an interrupted rollback or snapshot apply (still fails closed, AO4 row); moving staging off the project's filesystem; a recovery command; task worker commits (they commit at the project root already).
- **Decisions to make**: after S1, which option to build; a change to where staging or the commit log lives is a persisted-layout change (ask-first), and any migration guide needs its own yes.
- **First Vertical Slice**: S2, seen on a scratch daemon: a commit by a chat turn rooted in a subdirectory, stopped by a fault after its first file is installed, is undone at the next start, and the next turn in that subdirectory runs.
- **Dependencies**: none.
- **Verification**: unit tests per slice, each seen failing first; a live run on a scratch project and scratch home with a fault-injected stop; the full gate.
- **Feedback checkpoint**: after S1's design (its decisions), and after S2.
- **Feedback**: after S1, "approve" (2026-11-13): all four [decisions](../docs/core/repository-model.md#decisions-to-accept) accepted (build option A; refuse a turn root on another filesystem; older subdirectory residue stays a named refusal; no migration guide). After S2: none yet.
- **Exit criteria**: on a scratch daemon and home, an interrupted commit staged under a subdirectory is recovered at start and logged, a later turn there runs, and a chat undo leaves no `.koteli/store` in the project; design page and gaps rows updated; feedback recorded.
- **Skipped candidates**: Design: ordered plan steps (waits on real-use `task stats` numbers; the only local store holds 3 tasks); spawn conditions (the user chose 2026-11-13 not to add complexity to the mode policy; the row is corrected to what AO2 covers); the rest as I-008 recorded them, rechecked 2026-11-13 (semantic world, memory, routing, MVCC rebase, consistency levels: proposed designs with no bounded slice; semantic conflicts and locks, deadlock detection: no index or locks; OpenTelemetry: new dependency; microVM, signed grants, MCP, A2A, distributed log, mailboxes: distributed or unplanned). Not Yet Documented: domain resource limits (no domain model); complex priority scoring (no consumer: every delegation is submitted at priority 100, `crates/application/src/daemon/tasks.rs:361`). Partial: recovering an interrupted rollback (fails closed; declined twice); the other I-016 deferrals (`config show` sources, the GUI's `.koteli/daemon.json` hint, `AGENTS.md` for task workers: user value, no integrity risk); I-015's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The repository model page holds a design for recovering commits staged outside the project root: today's callers and stores with code citations, at least three options with trade-offs, constraints, unknowns, and a recommended build slice with observable acceptance. No code. | T-115 | done |
| S2 | Build S1's accepted shape: a unit test interrupts a subdirectory-rooted commit after its first install and the start-up recovery undoes it; live on a scratch daemon, the next start logs the recovery and a turn in that subdirectory runs. | T-116 | done |
| S3 | A daemon chat undo commits through the project's runtime store: a test asserts no `.koteli/store` under the root after an undo; live, an undo on a scratch daemon leaves the project holding only its files. | to create | pending |

## Last closed

I-016 (state outside the repository) closed 2026-11-13 on the user's
word. S1 (T-108) designed it. S2 (T-109) moved the store and the web
cache to `~/.koteli/runtime/<project-hash>/`; S3 (T-110) moved the
daemon's endpoint record there, with an older `.koteli/daemon.json` still
read; S4 (T-111) made `/init` write only `allow_destructive`, the
`.agentignore`, and no `agents.toml`; S5 (T-112) made `/init` write an
`AGENTS.md` that a daemon turn sends as bounded, untrusted context; S6
(T-113) designed a committed `.koteli/`, and S7 (T-114) built the
accepted shape: the shared `.koteli/koteli.toml` may only tighten, "allow
for this directory" writes `koteli.local.toml`, and `/init` writes
`.koteli/.gitignore`. Verified by unit tests seen failing first and live
on scratch daemons and homes per slice (two daemons for S3, the TUI
through a pseudo-terminal for S4 and S7). Not run live: a web fetch after
the cache move. Feedback: "approve" after S2 (#233) and after S3 to S6
(#234); the user closed it. Deferred: `koteli-cli config show` naming
each key's source (an output change), in the project chat settings row;
the GUI's manual-connect field still suggests `.koteli/daemon.json`; a
chat turn rooted in a subdirectory stages there, which daemon-start
recovery does not look at; task workers do not receive `AGENTS.md`.

## Overrides in force

None
