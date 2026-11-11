---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-11
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-015
- **Status**: approved (2026-11-11; "approve all": the user also accepted S1's recommendations in advance)
- **Outcome**: you can see, from your own recorded tasks, where delegated work goes wrong and what it costs. `koteli-cli task stats` summarizes the tasks the daemon keeps: by mode and outcome, attempts and why each was rejected, re-plans, coordinator steps and how many targets each joined, parents that failed after a sub-task passed, where time went (queue, agent, human wait, checks), and cost. The first slice designs which numbers, from which records; the second builds it.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold, rechecked 2026-11-11). Among Partial gaps this one enables several others: ordered plan steps (S6) waits on "S1's numbers" showing long chains of coupled steps, and keeping a parent's staged work across its retry waits on how often a parent fails after a sub-task passed. AO8 lists tuning thresholds against real tasks as missing. The [evaluation](../docs/core/adaptive-orchestration.md#evaluation) design already says what to track ("how often work is retried or replanned", cost, completion time), but only the offline benchmark measures it; the task records (`crates/core/src/execution/task_record.rs`) already hold each task's parent, checks, and per-attempt timing, outcome, failure, and cost.
- **Source gaps**: [AO8 evaluation](gaps.md#adaptive-orchestration-adr-0013) ("real tasks and models, trends across runs, tuning thresholds"); [ordered plan steps (S6)](gaps.md#durable-execution-runtime-adr-0014) and the AO4 row's staged work across a retry, as consumers; owning page [adaptive orchestration](../docs/core/adaptive-orchestration.md#evaluation), with the [task system](../docs/core/task-system.md#timing) and [execution runtime](../docs/core/execution-runtime.md#task-records-and-restart).
- **Scope**: S1, design only, in the adaptive orchestration page's evaluation section: evidence (what task records, the usage log, and `task.list` hold today, with code citations; what is missing, such as re-plans or the plan's steps, and whether the 200 kept finished tasks are enough), the numbers S6 and the staged-work decision need, options (the CLI computes from `task.list`; a daemon `task.stats` RPC; an offline reader of the record files), constraints, unknowns, and a recommended build slice with observable acceptance; the gaps row. S2 builds it.
- **Non-goals**: deciding S6 or the staged-work change (they read the numbers later); a benchmark against real models; trends kept beyond the records the daemon already keeps; dashboards in the TUI or GUI; any code in S1.
- **Decisions to make**: after S1, which option to build; a new CLI command and any new RPC method are public surface (ask-first), and keeping more per task (for example re-plans) would change the task record's persisted format.
- **First Vertical Slice**: S1, the design with a recommended option and the build slice's acceptance.
- **Dependencies**: none.
- **Verification**: `python scripts/check_markdown_links.py`; the design cites code lines for each claim about today's behavior.
- **Feedback checkpoint**: after S1, you choose the option to build.
- **Feedback**: 2026-11-11, with the approval: "approve all", so S1's recommendations (option A, `koteli-cli task stats`, plans kept out of the task record) are accepted.
- **Exit criteria**: on a scratch daemon after scripted delegations (one single-file task, one split task, one whose parent fails after a sub-task passed, one rejected then retried), `koteli-cli task stats` prints counts that match those runs, shown live; design page and gaps row updated; feedback recorded.
- **Skipped candidates**: I-008's Design and Not Yet Documented candidates, as recorded there; ordered plan steps and keeping staged work across a retry wait on the evidence this Initiative produces. Partial: recovering an interrupted rollback and recording task workers' file-tool refusals (you declined adding each to I-013 and I-014 on 2026-11-11; they stay in their rows); outside edits (a file watcher needs a new production dependency); merge conflict resolution, routing by cost, and escalation by spend (no design); runtime mode escalation (AO6c, prose only); per-step roles and permissions (AO3, no design); a failed-append counter and journal task lookups without a scan (low user value); the rate-limiting leftovers (deferred by I-010).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The adaptive orchestration page's evaluation section holds a design for statistics over recorded tasks: today's records with code citations, the numbers S6 and the staged-work decision need, at least three options with trade-offs, unknowns, and a recommended build slice with observable acceptance. | T-106 | done |
| S2 | Unit tests compute `TaskStats` for a fixture with a single-file task, a split task with a coupled step, a re-planned split task, a parent that failed after a sub-task merged, and a task rejected once then committed, asserting each count, seen failing first. Live: a scratch daemon runs a single-file and a split delegation against the stub, and `koteli-cli task stats` counts them. | to create | pending |

## Last closed

I-014 (audit a file tool's link escape) closed 2026-11-11 on its exit
criteria. S1 (T-104) designed it and found that the working-tree store
followed links outside its root; the user chose option A with the three
recommended decisions. S2 (T-105): `RepoError::PathRefused` carries the
path policy's refusals; `read_file`, `write_file`, `edit_file`, and
`data_analyze` record it as `project_path`; the working-tree store
refuses link components. Verified live: a daemon chat turn's read and
write through a link to outside were refused and listed by
`koteli-cli audit`, a missing file was not recorded, and nothing outside
changed. Feedback 2026-11-11: the user approved. Deferred: recording task
workers' file-tool refusals, in the audit trail row.

## Overrides in force

None
