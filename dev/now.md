---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-17
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-027
- **Status**: approved (by the user, 2026-11-17)
- **Outcome**: a delegated coding task on a large file stays inside its token budget for what the worker reads, not for how many turns it re-sends it. The tool loop adds each turn's whole prompt to `max_total_tokens` (`crates/core/src/tool_loop.rs:341-356`), and the conversation keeps every earlier tool result, so a `read_file` window (up to 2,000 lines or 80,000 bytes, `crates/agents/src/repository_tools.rs:198-206`) is billed again on every later turn of the attempt. S1 measured the larger cost: every target is preloaded in full and re-sent on every turn (62–92% of the billed tokens, against 4–25% for re-sent tool results; [design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)).
- **Why now**: I-026's runner-up. In I-024 S3's [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2), three attempts went over the 200,000-token task budget while reading koteli's large files, and failed as `budget`. `read_file` already pages (offset, limit), so reading part of a file is not the missing piece; re-billing what was read is the likely cause. That is UNVERIFIED until S1 measures it. The tie-breakers favor it over the other Partial rows: direct user value (a real-repository task fails for cost, not for its change), and it makes the paid live runs that I-024's and I-025's deferrals wait on cheaper and readable.
- **Source gaps**: [Execution plans per mode (AO3)](gaps.md#adaptive-orchestration) (Partial: steps share the task's token budget). Owning pages: [worker agent](../docs/agents/worker-agent.md) and the [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2).
- **Scope**:
  - S1 (design, no production code): measure where an over-budget attempt's tokens go (per-turn prompt size, the share that is earlier tool results, from the attempt's recorded usage and a scripted large-file scenario), then write the design in the worker agent page with options, for example: an earlier tool result superseded by a later read or edit of the same file becomes a one-line stub; tool results older than K turns are elided past a byte budget, the newest read of each file kept; cached prompt tokens are charged apart from new ones; the budget grows with the targets' size. Recommend one, with its effect on the recorded numbers and on workers resumed from a checkpoint. The user decides.
  - S2: build the accepted option, with unit tests seen failing first.
  - S3: evidence: an offline scenario with a large target, whose tokens per attempt fall by the measured share and whose change still merges; a paid replay of one recorded task set 2 change only if the user asks.
- **Non-goals**: chat compaction ([smart compaction](../docs/architecture/smart-compaction.md)); provider rate limits; changing the 200,000-token default; the per-step budget split (AO3); keeping staged work across a retry.
- **Decisions to make**: S1's option (the user); whether a stub may drop text a later turn needs (S1 states the risk).
- **First Vertical Slice**: S1: the measured split of an over-budget attempt's tokens, and the accepted design.
- **Dependencies**: none.
- **Verification**: S1 by the measurement's commands and verbatim output, and the docs checks. S2 by tests seen failing first, the full gate, and Clippy on the newest stable. S3 by the scenario's tokens before and after, verbatim.
- **Feedback checkpoint**: after S1 (the design).
- **Exit criteria**: the accepted design is built; an offline large-file task spends fewer tokens per attempt by the share S1 measured and still merges; the worker agent page and the gaps row say so; feedback recorded.
- **Deferred**: a paid replay of task set 2; keeping passed steps' staged work across a resume; I-025's push-back rate on a real model; I-024's deferrals (trends across runs, threshold tuning, the TUI and GUI complexity display, one shared `allow_destructive` resolution, Podman).
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) waits on evidence of long chains of coupled steps, and the recorded run showed none (14 of 18 plans one coupled step); the others as I-017 recorded them, rechecked 2026-11-17: since I-026 only the interaction model, configuration, release, and testing strategy pages changed, and none owns a Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model to design against).
  - Partial: the re-plan and staged-work numbers (measurable since I-026, but a paid run, cheaper after this one); I-025's push-back rate (a paid measurement, not a defect); the provider 429s (configuration); the others unchanged from I-026.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The measured split of an over-budget attempt's tokens (earlier tool results vs. the rest), verbatim, and a design in the worker agent page with options and a recommendation; the user accepts one. | T-135 | in_progress |
| S2 | The accepted option built; tests seen failing first; gate passes. | to create | pending |
| S3 | An offline large-file scenario: tokens per attempt before and after, verbatim, falling by the measured share, and the change merges. | to create | pending |

## Last closed

I-026 (a split delegated task that a model-provider outage failed is
resumed like one that did not split) closed 2026-11-14 on the user's word.
`run_coding_task` had skipped split tasks because "a split task's merged
sub-tasks have landed", a reason from before I-012 S3 made a split task's
steps stage. S1 (T-133, #272) resumes a split task when every failed step
failed on the provider and every merged step staged its change; the
resumed coordinator re-plans from the project as it was. S2 (T-134, #273)
saw it live on a scratch daemon: a stub answered one step with 429 until
the provider client gave up, and after 30 s the resumption merged both
steps in one commit, each file changed once. Feedback: the user closed it
after S2. Deferred: keeping passed steps' staged work across a resume;
the token budget on large files (runner-up, design first); I-025's
push-back rate on a real model; I-024's deferrals (trends across runs,
threshold tuning, the TUI and GUI complexity display, one shared
`allow_destructive` resolution, Podman).

## Overrides in force

None
