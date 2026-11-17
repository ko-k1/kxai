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

- **ID**: I-028
- **Status**: approved
- **Outcome**: one capped, paid replay of task set 2 on a model and provider whose rate limit lets split tasks and retries finish, and whose recorded numbers decide what four deferrals wait on: re-plans and staged work across a retry (S6 and keeping a parent's staged sub-task work), I-025's push-back rate, and whether a real worker reads past I-027's cut outline.
- **Why now**: the open question on the [adaptive orchestration page](../docs/core/adaptive-orchestration.md#open-questions) ("a model and provider whose rate limit lets split tasks and retries finish") blocks two decisions, and the [recorded run](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2) could not answer it: 51 of 64 attempts failed on Mistral's 429s, 3 on the token budget. Both blockers I-026 and I-027 recorded are now removed: a split task an outage failed is resumed (I-026), and a large target no longer spends the budget on re-sends (I-027). The tie-breakers favor it over the other Partial rows: it enables several capabilities (one run feeds the S6 Design row, the staged-work decision, threshold tuning, and two quality questions), and its First Vertical Slice is clear.
- **Source gaps**: [Evaluation (AO8)](gaps.md#adaptive-orchestration) (Partial: re-plan and staged-work numbers missing); [Commit proposal + merge](gaps.md#workflow-pipeline) (I-025's push-back on a real model); [Code worker agent](gaps.md#agent-hierarchy) (I-027's outline on a real model). Owning pages: [real-model benchmark](../docs/core/adaptive-orchestration.md#real-model-benchmark-design), [worker agent](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design).
- **Scope**:
  - S1 (offline, no paid call): the task set 2 runner's scorecard also reports, per run, the push-backs given and the empty-change (`files_written`) failures, whether the worker read a line range of a target preloaded as an outline, and the sub-tasks a parent's retry or resume ran again after they had staged; each counted from the run's task records and events, tested on the offline runner.
  - S2 (paid): replay task set 2 (6 changes × 3 repeats) on the profile and model the user picks, under the dollar cap the user sets; the scorecard and `task stats` kept verbatim.
  - S3 (docs): record the run beside the 2026-11-14 one and answer each question it can: S6 stays Future or gets a design; keeping staged work across a retry gets a design or stays deferred, with the numbers; I-025's and I-027's real-model questions answered or marked UNVERIFIED with the reason.
- **Non-goals**: building S6 or staged-work retention (a later Initiative, if S3's numbers ask for it); tuning thresholds; task set 1; changing the benchmark's changes or repeats.
- **Decisions to make**: (the user) the profile, provider, and model for S2, and the dollar cap; whether S2 may run before S1 if the counts can be read by hand from `task status`.
- **First Vertical Slice**: S1: the runner's scorecard shows the four new counts on an offline run.
- **Dependencies**: a `~/.koteli` profile with a key and prices for the chosen model (the user's environment).
- **Verification**: S1 by tests seen failing first, the offline runner's scorecard verbatim, the full gate, and Clippy on the newest stable. S2 by the run's command, scorecard, and `task stats`, verbatim. S3 by the docs checks.
- **Feedback checkpoint**: after S2 (the run's numbers, before S3 draws conclusions).
- **Exit criteria**: a recorded task set 2 run where split tasks and retries finished (provider failures not the majority of attempts); the docs answer each of the four questions or say why the run could not; feedback recorded.
- **Deferred**: trends across runs; threshold tuning; Option 2 of I-027 (stubbing superseded tool results); I-024's other deferrals (the TUI and GUI complexity display, one shared `allow_destructive` resolution, Podman).
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) waits on this Initiative's evidence; the others as I-017 recorded them, rechecked 2026-11-17 against I-027's: no page owning a Design row changed since.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model to design against).
  - Partial: recovering an interrupted rollback (no production path calls `Repository::rollback`: chat and workspace rollbacks only clear pending writes, so no rollback can be interrupted mid-install); merge-conflict resolution, outside edits, AO3 per-step roles, AO6 low-risk criteria, repository operations in a container, the rate-limit config key, and the journal's failed-append counter, unchanged from earlier Initiatives (each needs a design first, and none enables as much as this run).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The offline task set 2 runner's scorecard shows push-backs, empty-change failures, outline follow-up reads, and re-run staged sub-tasks; tests seen failing first; gate passes. | T-138 | done |
| S2 | A paid task set 2 run on the user's chosen model under their cap: the command, scorecard, and `task stats`, verbatim. | T-139 | done |
| S2b | (user, after S2: investigate the failures offline first) Each benchmark run keeps its failed tasks' messages, the key and ids masked, and the live runner prints them grouped with counts and writes them to the scorecard; offline tests pin it; the 32,000-token hypothesis checked. | T-140 | done |
| S3 | The run recorded on the adaptive orchestration page, and each of the four questions answered or marked UNVERIFIED with the reason. | to create | pending |

## Last closed

I-027 (a delegated task on a large target file no longer spends its token
budget re-sending it) closed 2026-11-17 on the user's word. S1 (T-135,
#284) measured with the real worker on koteli's files that every target
was preloaded whole and re-sent each turn, 62–92% of the billed tokens,
against 4–25% for re-sent tool results; the user accepted the
recommendation, an outline above 32 KiB
([design](../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design)).
S2 (T-136, #285) built it in `worker::outline`: a target above 32 KiB is
preloaded as a numbered outline of its definitions, or its first 200
lines; S1's scenarios fell from 332,021 to 60,533 tokens and from 616,786
to 87,892. S3 (T-137) added a 165 KB target to the offline orchestration
benchmark: it merges at 21,519 worker input tokens, where preloaded whole
it overflowed the 32,000-token window, or billed 99,122 in a larger one.
Feedback: the user closed it after S3. Deferred: Option 2 (stubbing
superseded tool results) until a real run shows long read chains; whether
a real model reads before it edits, and finds a definition past a cut
outline (a paid replay of task set 2); keeping passed steps' staged work
across a resume; I-025's push-back rate on a real model; I-024's
deferrals (trends across runs, threshold tuning, the TUI and GUI
complexity display, one shared `allow_destructive` resolution, Podman).

## Overrides in force

None
