---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-18
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-035
- **Status**: approved (by the user 2026-11-18: "Approve")
- **Outcome**: a third recorded real-model run of the orchestration benchmark, on a model and provider whose limits let retries finish, answers from evidence the questions the last three Initiatives deferred, and the decisions waiting on them are settled or re-deferred with numbers.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the work comes from the Partial class; the user chose this one on 2026-11-18. It enables the most: five open questions wait on it. (1) Whether a real worker writes its change after I-034's budget warning (I-034 S3). (2) How often real retries repeat a failure, which decides whether I-034's no-progress stop matters (S2). (3) AO8's re-plan numbers. (4) S6's evidence of long chains of coupled steps. (5) Whether provider failures still hide the rest: the last run lost 34 of 71 attempts to the provider and recorded "a model and provider whose rate limit lets retries finish" as what would answer it ([recorded run 2026-11-17](../docs/core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2)).
- **Source gaps**: [Evaluation (AO8)](gaps.md#adaptive-orchestration) (Partial). Owning page: [adaptive orchestration](../docs/core/adaptive-orchestration.md#real-model-benchmark-design) (the real-model benchmark design, accepted 2026-11-13, and the recorded runs). Code: `orchestration_benchmark_live` (`crates/application/src/daemon/chat/coding_task/benchmark/live.rs`), the scorecard's `Signals` (`benchmark.rs`).
- **Scope**:
  - S1 (offline, code): the scorecard counts what I-034 added: budget warnings sent and the attempts that then wrote a file, retries stopped for no progress, and retries refused for budget, in the live table, its JSON, and the offline benchmark; tests seen failing first; gate passes. No product format change.
  - S2 (paid run): the user picks the profile (provider and model) and the cap; the run uses task set 2 as recorded twice, so results compare. Run by the user, or by the agent only with the user's explicit yes for that run and cap.
  - S3 (docs): the run recorded verbatim on the adaptive-orchestration page, with each of the five questions answered or marked UNVERIFIED and why, and the deferred decisions settled or re-deferred.
- **Non-goals**: new scenarios or a task set 3 (S6's question is read from task set 2 again; a set built to show chains is a later decision); changing product behavior from one run's numbers within this Initiative; asserting on model quality.
- **Decisions to make**: S2's profile and cap, and who runs it.
- **First Vertical Slice**: S1, seen in the offline benchmark's table (the new columns with the scripted scenarios' expected counts).
- **Dependencies**: the user's provider key in a `~/.koteli` profile and a `[prices]` entry for its model (the runner refuses without them).
- **Verification**: S1: tests seen failing first, focused `cargo test`, the full gate, and the offline table printed. S2: the runner's own assertions (every task final, every call priced, the cap held) and its verbatim output. S3: doc checks, each claim tied to a line of the output.
- **Feedback checkpoint**: after S1, before any money is spent (the user picks the profile and cap); again after S3.
- **Exit criteria**: S1 built; S2 run and recorded, or the user declines the spend and that is recorded; S3's answers and decisions written; feedback recorded.
- **Deferred**: I-034's other deferrals (mode escalation, asking mid-task, repeated re-plans); I-033's (staleness through dependents); whether delegating models write I-032's criterion forms (the benchmark scripts the delegation, so this run cannot tell); merge-conflict resolution and resuming from snapshots (offered 2026-11-18, not chosen).
- **Skipped candidates**:
  - Design: S6 (ordered plan steps) still waits on evidence, which this Initiative gathers. The rest are as I-017 recorded them and later Initiatives rechecked; since I-034's proposal only the adaptive-orchestration page changed, in AO6 and its design section, which own no Design row.
  - Not Yet Documented: domain resource limits and complex priority scoring, unchanged (no domain model; no consumer of priority).
  - Partial: merge-conflict resolution (Commit proposal + merge) and resuming from execution snapshots (R1), offered to the user with this one, not chosen; the rest as I-033 recorded them.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The benchmark scorecard (live table, JSON, offline table) counts budget warnings sent and attempts that wrote after one, retries stopped for no progress, and retries refused for budget; the offline benchmark prints them with the scripted scenarios' expected counts; tests seen failing first; gate passes. | to create | pending |
| S2 | A paid run of task set 2 on a profile and cap the user picks finishes with the runner's assertions passing, and its output is kept verbatim. | to create | pending |
| S3 | The run is recorded on the adaptive-orchestration page with each of the five questions answered from its output or marked UNVERIFIED with the reason; deferred decisions settled or re-deferred; doc checks pass. | to create | pending |

## Last closed

I-034 (a task failing without progress, or running out of budget, is
re-evaluated by the system) closed 2026-11-18 on its exit criteria. The
user approved it ("Approve"); S1 (T-163, #319) designed it and the user
accepted the recommendation unchanged ("P + B1 + B2", P ending as
`RetryExhausted` with text). The design found that a profile's `escalate`
chain already moves each rejected retry to a stronger model. S2 (T-164,
#320) stops retries when two attempts fail the same checks the same way
on one model; S3 (T-165, #321) tells a worker once at 80 % of its token
budget; S4 (T-166) refuses a retry the time or tokens left cannot cover.
No wire or persisted change. Each was seen on a scratch daemon, except
S4's time half (needs an attempt over 300 s; covered by a runtime test).
Feedback: after S1 the user accepted unchanged. Deferred: whether a real
model acts on S3's warning and how often real tasks repeat a failure
(both need a paid run); mode escalation, asking a human mid-task, and
more than one re-plan (not recommended, reasons in the design); a hard
check's failure is fatal and never retried, so P sees only soft
failures; I-033's and earlier deferrals as recorded at I-034's proposal.

## Overrides in force

None
