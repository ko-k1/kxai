# AO7c: the review adds specialist checks for why a change is high-risk

Status: complete — 2026-10-28

## Goal

A high-risk change is reviewed not only against the criteria its
delegator wrote but against what made it high-risk: a security-sensitive
target gets security checks, a persisted-format target gets data
compatibility checks. The system writes those checks from the task's risk
factors, so a specialist concern is reviewed even when the chat forgot to
ask for it, and an unmet one is grounded and sent back like any criterion.

## Today (checked in code)

- `ReviewingPipeline` reviews a high-risk change against
  `task.brief.acceptance_criteria` only (`agent/reviewer.rs:112`).
- `task_risk::assess` records why: `RiskFactor::SecuritySensitive(target)`
  (auth, secrets, keys, permissions) and `PersistedFormat(target)`
  (migrations, schemas, SQL) are the factors that make a task high-risk.
- `koteli_core::review` grounds an `unmet` by a quoted line of a changed
  file; a grounded one fails `Review` softly and becomes retry feedback.

## Scope

- In: `koteli_core::review::specialist_checks(&RiskAssessment)` — fixed
  checks per high-risk factor kind, each once, tagged `[security]` or
  `[persisted format]`; the reviewer numbers them after the task's
  criteria and reviews both; a task with no criteria is still reviewed
  when it has specialist checks; the report and the retry feedback name
  the tag; tests; docs.
- Out: checks for elevated factors (build, broad scope: they are not
  reviewed), user-defined checklists, a different prompt or model per
  specialist, changing the risk rules.

## Checks (system-written, quotable)

- `[security]` No secret, password, token, or private key is written
  into source, logs, or error messages.
- `[security]` Authentication and authorization checks are not removed
  or weakened.
- `[persisted format]` Data written before the change can still be read
  after it; a migration adds or transforms, never silently drops.

## Decision: what a grounded unmet specialist check does

- **A (recommended): the same as a criterion** — rejects the commit and
  goes back to the implementer as retry feedback. It must still quote a
  changed line, so a generic check cannot block on nothing.
- **B: advisory.** Shown in the report and the completion gate's
  question, never blocking; the chat decides.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/review.rs` | `specialist_checks`; tests |
| `crates/application/src/agent/reviewer.rs` | criteria = the task's + specialist checks; skip only when both are empty; tests |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | the scripted reviewer answers every numbered check; scenario 3 asserts the review counted the specialist checks (`3 of 3`) |
| docs | `docs/core/adaptive-orchestration.md` (AO7 bullet), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

High-risk reviews ask about two or three more items; (A) a grounded unmet
one rejects a change that merges today. No wire, persisted, config, or
CLI change; no migration guide.

## Tests

- core: a security factor gives the two security checks, a persisted
  factor the compatibility check, both give all three, several targets of
  one kind give each check once, elevated factors give none.
- application: the reviewer's question numbers specialist checks after
  the criteria; a high-risk task without criteria is reviewed on its
  specialist checks; a grounded unmet specialist check fails softly
  naming its tag.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- A generic check can be wrongly marked unmet; grounding requires a
  quoted changed line, retries are bounded, and the finding is in the
  report. Revert the branch.

## Approvals needed

None: no new file, dependency, deletion, rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #87 (AO3b merged). Next: agreement and the
  unmet decision.
- 2026-10-28 — agreed ("go ahead A"). Built on `feat/specialist-checks`.
  One helper, `checks_for(task)`, gives the reviewer's skip rule, its
  question, and its parsing the same numbered list (criteria, then
  specialist checks). The existing reviewer test now expects `3 of 3`
  for its security target. Verified: `review` 1 new; `reviewer` 8 (1 new:
  a high-risk task without criteria is reviewed, and a grounded unmet
  `[security]` check fails softly naming it); the benchmark's nine rows
  pass with reviewed merges at `3 of 3 criteria met`; workspace tests all
  pass; full gate (10 steps, strict Clippy on Rust 1.99.1, latest stable).
