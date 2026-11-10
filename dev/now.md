---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-10
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-009
- **Status**: approved (2026-11-10; the user chose to reuse `TaskStaleByChat`, no schema change)
- **Outcome**: under `kotelid`, taking back a chat turn (`chat_agent.undo`, which the TUI's `/undo` calls) is treated like a chat turn's commit: running task workers keep reading the versions the undo replaced until their next model turn, and each worker that read a reverted file, or a file that depends on one, is told through the existing stale-read notice (`TaskStaleByChat`, `chat_stale` in `task status`).
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold; rechecked 2026-11-10), so the next class is Partial. Chat undo is the last daemon write that bypasses the stable snapshot reads I-006 and I-007 built: today an undo during a task worker's turn is read live mid-turn and only caught as a retry at the worker's commit, and nobody is told. Its design is the accepted pins-plus-notice of I-007, so the slice needs no design round. Runners-up: edits outside the daemon (need a file watcher, which would be a new production dependency), the HTTP connection bound (narrow, loopback only), validation in OCI (no design), resuming from execution snapshots (ADR-0014 later phase, unplanned), and merge conflict resolution (no design).
- **Source gaps**: [File-level snapshot isolation](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd) ("Chat undo and outside edits are still read live"); owning page [consistency model](../docs/core/consistency-model.md#current-limits), which lists chat undo as uncovered.
- **Scope**: the undo's commit (`crates/application/src/chat_undo.rs`, which opens its own `FilesystemRepository`) goes through the same `PinningRepository` and `ChatPins` a daemon turn uses (`crates/application/src/daemon/chat.rs`), so it pins and notifies exactly as a turn's commit does; the consistency model's limits, the gaps row, and CHANGELOG.
- **Non-goals**: edits outside the daemon; `koteli-cli chat`'s in-process undo (no task workers share it); pins across a whole attempt; rebase; TUI/GUI task-detail rows for chat stale reads.
- **Decisions**: the notice reuses `TaskStaleByChat` with `by_session` naming the conversation whose turn was taken back; no wire or persisted schema changes (user, 2026-11-10).
- **Plan**: S1 in [chat undo pins](../.agents/plans/2026-11-10-chat-undo-pins.md).
- **First Vertical Slice**: S1, chat undo pins and notifies.
- **Dependencies**: none; no new production dependency.
- **Verification**: a focused test where a running worker's turn holds its read across a chat undo and gets the notice, seen failing without the change; a scratch `kotelid` (stub model) where a task worker reads a file, a chat turn changes it and is taken back during the worker's run, and the journal shows `TaskStaleByChat` for the undo; the full gate.
- **Feedback checkpoint**: after S1, you check `task status` for the task (its `chat_stale` line) and whether the notice says enough without saying it was an undo.
- **Exit criteria**: S1 verified live, the consistency model and gaps row updated, feedback recorded.
- **Skipped candidates**: as recorded for I-008 (spawn conditions need your call on complexity; ordered plan steps wait on evidence; semantic conflict detection, semantic locking, deadlock detection, the semantic-world family, Domain Lead and Reviewer/Planner/Tester agents, OpenTelemetry, microVM, signed grants, MCP nodes, A2A, the distributed log store, log-driven context, mailboxes and ADR-0014's later phases, domain resource limits, complex priority scoring), plus the Partial runners-up above.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Under `kotelid`, a chat undo during a task worker's run leaves the worker reading the replaced version for the rest of its model turn, and the journal and `task status` show `TaskStaleByChat` for each reverted file it read. | T-095 | done |

## Deferred

- Edits outside the daemon (a file watcher), and the other items in the snapshot-isolation row.

## Last closed

I-008 (audit tool-level points) closed 2026-11-10 on its exit criteria. A
daemon chat turn's refusals are now recorded as `SecurityDecision` events:
a command the shell policy refuses (`shell_policy`, S1, T-092), a value an
operator command tool refuses (`command_value`, S2, T-093), and an
agent-supplied path a file tool or `bash` workdir refuses (`project_path`,
S3, T-094). Each was verified live in a scratch `kotelid`, and the daemon's
event replay that `koteli-cli audit` reads returned all three denials with
their session, subject, and reason and no refused value; the CLI's text
listing itself was not run live (unit-tested). Feedback 2026-11-10: the
user said the records say enough without the values. Deferred: retention
longer than the journal's, a per-task cap on repeated denials, tamper
evidence, authenticated approver identity, and recording link escapes
through file tools, in the
[Audit trail](gaps.md#security-model-aspirational-docscoresecurity-modelmd)
row.

## Overrides in force

None
