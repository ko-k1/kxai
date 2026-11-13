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

- **ID**: I-018
- **Status**: approved (the user, 2026-11-13: "approve")
- **Outcome**: a delegated task's code workers (single, small multi-agent, and coordinator children) and its independent reviewer receive the project root's `AGENTS.md` as untrusted guidance, as a daemon chat turn already does, so delegated changes follow the conventions the chat sees.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-017's skipped candidates, rechecked 2026-11-13; only I-017 merged since). Among Partial and limited rows this has the most direct user value: it shapes every delegated change, in every orchestration mode, through one bounded context input that already has a sibling (`CodeWorkerInput::with_code_map`, `crates/application/src/agent/factory.rs:782`) and a loader (`crates/application/src/daemon/chat/instructions.rs:36`).
- **Source gaps**: [Project instructions](gaps.md#daemon-kotelid) ("Task workers do not receive it"); owning pages [project instructions](../docs/agents/conversational-agent.md#project-instructions) and [worker agent](../docs/agents/worker-agent.md).
- **Scope**: S1, code workers: one loader shared by chat and workers (same 32 KiB cap, link refusal, untrusted source label); the worker's context carries it after the task instruction, counted in the worker's context byte budget; a resumed attempt reads the file anew rather than an old copy. S2, the independent reviewer gets the same guidance. Docs and the gaps row per slice.
- **Non-goals**: `AGENTS.md` files in subdirectories; guidance granting any permission or tool; the coordinator's planning call; showing the guidance in clients; changing the chat path's behavior.
- **Decisions to make**: none expected. If a worker checkpoint would have to store the guidance, or its shape change, that is a persisted change and I ask first.
- **First Vertical Slice**: S1, seen live with [live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md): with an `AGENTS.md` in the scratch project, the stub model's log shows the worker's first request carrying it under `project_instructions:AGENTS.md`; without one, no such message.
- **Dependencies**: none.
- **Verification**: unit tests per slice, each seen failing first; the live stub-model check; the full gate.
- **Feedback checkpoint**: after S1.
- **Feedback**: after S1 (#244, merged), the user said "next" (2026-11-13).
- **Exit criteria**: live, a delegated worker's and its reviewer's model requests carry the project's `AGENTS.md`, and a project without one sends none; design pages and gaps row updated; feedback recorded.
- **Deferred**: subdirectory `AGENTS.md` files; a separate budget for guidance against small context windows.
- **Skipped candidates**: Design and Not Yet Documented as I-017 recorded them. Partial: recovering an interrupted rollback (declined twice); I-017's deferrals (residue and stores from older builds, the Windows filesystem check: narrow, no data at risk); `config show` sources and the GUI's `.koteli/daemon.json` hint (smaller user value); keeping a parent's staged work across its retry (cost, not integrity); chat stale reads in TUI and GUI task details; merge conflict resolution and routing by cost (no design); outside edits (a file watcher needs a new dependency); the rest of I-015's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A code worker's first model request carries the project's `AGENTS.md` as untrusted guidance (capped, links refused) and none when the project has no file: unit tests seen failing first; live, the stub model's log of a delegated task shows it. | T-118 | done |
| S2 | The independent reviewer's request carries the same guidance: a unit test seen failing first; live, a reviewed task's review request in the stub log shows it. | T-119 | in_progress |

## Last closed

I-017 (recovery of commits staged outside the project root) closed
2026-11-13 on the user's word. S1 (T-115) designed it; the user accepted
all four decisions. S2 (T-116) added `FilesystemRepository::with_staging_root`:
every daemon chat turn stages at the project root and records in the
project's store, and start-up recovery also runs at the project root when
`repo_path` differs. S3 (T-117) made a daemon chat undo commit the same way,
so it leaves no `.koteli/store` in the project. Verified by unit tests seen
failing first and live on scratch daemons and homes: a planted crash under
the root's transaction directory for a `sub/` commit was undone and logged
at the next start, a turn from `sub/` then ran, and an undo sent to
`kotelid` left the project holding only its files. CI did not run on #239
or #240 (GitHub billing blocked the jobs); the local gate passed on the
merged tree. Feedback: "approve" after S1; the user closed it after S3.
Deferred: the other-filesystem refusal is unverified and absent on Windows;
residue older builds left under a subdirectory stays a named refusal;
stores older builds wrote under a subdirectory's hash are not cleaned up;
recovery at the project root when `repo_path` differs is not run live;
an interrupted rollback is still refused.

## Overrides in force

None
