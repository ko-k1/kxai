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

- **ID**: I-024
- **Status**: approved (2026-11-13, "approve")
- **Outcome**: the orchestration benchmark runs against a real model: the offline orchestration benchmark's scenarios can be run against a configured real model, so mode, retries, re-plans, verification, and cost are measured with real model behavior, and the waiting decisions that read those numbers get them.
- **Why now**: no Design or Not Yet Documented gap is actionable. I-017's recheck still stands: only I-021 to I-023 have merged since, and no design page behind those rows has changed. [Ordered plan steps (S6)](gaps.md#durable-execution-runtime) waits on real-use `task stats` numbers that show long chains of coupled steps ([delivery slices](../docs/core/execution-runtime.md#delivery-slices)). Since I-021 those numbers survive a restart, but the only local task store still holds the same 3 tasks from 2026-11-10 (checked 2026-11-13). Waiting for real use has not produced them. The same numbers decide [keeping a parent's staged work across its retry](../docs/core/adaptive-orchestration.md#statistics-over-recorded-tasks-design). Among the Partial rows, this is a needed-dependency override: [Evaluation (AO8)](gaps.md#adaptive-orchestration) lists "real-model benchmarks" as missing, and [adaptive orchestration](../docs/core/adaptive-orchestration.md#open-questions) leaves "how it is run against real models" open.
- **Source gaps**: [Evaluation (AO8)](gaps.md#adaptive-orchestration), which is missing real-model benchmarks, trends across runs, and threshold tuning; the owning page is [adaptive orchestration](../docs/core/adaptive-orchestration.md#evaluation).
- **Scope**:
  - S1, design (no code): evidence, options, and a recommendation in adaptive orchestration covering these questions:
    - Which scenarios run against a real model, and which stay scripted. The human and `TypeCheck` stay scripted or real?
    - How it is started: an ignored test, a `koteli-cli` command, or a script against a scratch daemon.
    - How a profile and its key are chosen without the run reading a secret into its output.
    - What it records: a scorecard per run, kept where `task stats` or a later run can read it.
    - How it is bounded in money and time, and how a model's nondeterminism is reported (repeats, ranges).
  - S2: build the accepted runner.
  - S3: run it on the configured model and record the numbers against S6's question.
- **Non-goals**:
  - Building ordered plan steps (decided from S3's numbers).
  - Tuning thresholds.
  - Trends across runs beyond what S1 decides to keep.
  - New providers.
  - Changing the offline benchmark's expectations.
- **Decisions to make**:
  - At S1, how it is started and what it records. A new CLI command or persisted file is ask-first.
  - At S3, spending money on real calls. The configured profile is a small hosted model; you choose the budget.
- **First Vertical Slice**: S1 is design. The first code slice, S2: one scenario (two independent files) runs end to end against a real model under a budget cap. It prints a scorecard row with mode, outcome, verification, retries, model calls, and real cost, and with no model configured it refuses with a clear message, not a scripted fallback.
- **Dependencies**: P24, a Rust-rules exception for opt-in live tests (the hermetic-test rule otherwise forbids real LLM keys and `~/.koteli` in tests), approved by the user on 2026-11-13 and now in [rules/rust](../.agents/rules/rust.md). Also a reachable real model. `~/.koteli` configures a hosted Mistral profile; whether its key works is checked at S2, not before.
- **Verification**: S1 by the docs checks and your review. S2 by unit tests seen failing first (the refusal without a model, the budget cap, and scorecard fields), a live run against the configured model, and the full gate. S3 by the recorded run.
- **Feedback checkpoint**: after S1 (the design and its decisions).
- **Feedback**: I-024 approved 2026-11-13 ("approve"). After S1, the user accepted the design's four decisions ("accept these", 2026-11-13; [decisions](../docs/core/adaptive-orchestration.md#decisions-accepted-2026-11-13)).
- **Exit criteria**: a documented, bounded way to run benchmark scenarios against a real model; one recorded run whose numbers are stated against S6's question; docs and gaps rows updated; feedback recorded.
- **Deferred**: the TUI and GUI complexity display (I-021); one shared `allow_destructive` resolution for the TUI and the CLI (I-022: the two copies agree today, so it is cleanup, not a defect); Podman (not installed here).
- **Skipped candidates**:
  - Design and Not Yet Documented: as I-017 recorded them, rechecked above.
  - Partial:
    - Repository operations in a container (the daemon's own code, not untrusted code).
    - AO3 per-step roles and permissions, and AO7 specialists (more orchestration before real numbers show it pays off).
    - AO6 checking low-risk acceptance criteria (needs a design; user value, not enabling).
    - The rate-limit config key and a per-connection request rate (the token holder is the local user).
    - The journal's failed-append counter (observability only).
    - I-021's to I-023's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Adaptive orchestration holds a real-model benchmark design covering evidence, options, and a recommendation you approve: scenarios, how it is started, key handling, what it records, and its money and time bounds. Docs checks pass; no code. | T-127 | done |
| S2 | One scenario runs against the configured real model under a budget cap and prints its scorecard row; with no model it refuses clearly. Unit tests seen failing first; live run shown; gate passes. | to create | pending |
| S3 | A recorded run on the configured model, with its numbers stated against S6's "long chains of coupled steps" question. | to create | pending |

## Last closed

I-023 (OCI isolation runs in a real container) closed 2026-11-13 on the
user's word. S1 (T-126) ran a delegated task on a scratch daemon under
rootful Docker 29.9.3 with `[agent_shell] mode = "oci"` and `[validation]
sandbox = "oci"`, and fixed the two defects that showed only there: Docker
refused every container over a bare `rw` mount field, and the shell's
container ran as a root without capabilities that could not write its
workspace (every container now runs as its workspace's owner). Live, the
chat's `bash` ran as uid 1000 with a read-only root and no network, the
worker's `check_change` and every validation check ran in containers, and
the task merged `VERIFIED`, also with a registry dependency. Unit tests
seen failing first; gate and Clippy on Rust 1.100.0 passed (#259).
Feedback: the user closed it after S1. Deferred: Podman, unseen live; the
official `rust` image lacks clippy, so the user builds one with it; one
shared `allow_destructive` resolution for the TUI and the CLI (I-022).

## Overrides in force

None
