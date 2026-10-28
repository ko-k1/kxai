# AO7a: independent review of high-risk changes against their acceptance criteria

Status: complete — 2026-10-28

## Goal

A high-risk change gets a second, separately compiled look before it
merges: a read-only reviewer that sees only the task's words, its
acceptance criteria and constraints, and the changed files — never the
implementer's reasoning — and reports each criterion as met, unmet, or
unclear. The system keeps only findings it can check: an `unmet` that does
not quote a line of the changed files is downgraded to `unclear`. A
grounded `unmet` sends the change back to its implementer with the
finding; a review never raises the verification state, because agreement
between models is not evidence ("an opinion vote", verification model).

## Today (checked in code)

- Full Orchestrated is chosen for high-risk work, but runs as today's
  worker or coordinator (`adaptive-orchestration.md`: "until AO7 builds the
  mode"); nothing reviews a change except the validation checks.
- A high-risk delegation must name acceptance criteria (AO1); no one checks
  them (AO6a's report says so).
- `ValidationPipeline::validate(&WorkspaceView, &Task)` is one trait method;
  bootstrap builds the command pipeline before the behavior factory, and
  the factory resolves a task profile's model (`resolve_chat_backend`), as
  the policy gateway does for its one structured question
  (`agent/policy_gateway.rs`: untrusted task text, timeout, JSON answer).
- A failed soft check rejects the commit without being fatal; the runtime
  turns each failed check into `<check>: <message>` retry feedback for the
  next attempt (`runtime/outcome.rs`).

## Scope

- In: `koteli_core::review` — findings, parsing, grounding, and the
  `Review` check they produce; `assess` ignores a passed or skipped
  `Review`; an application reviewer that asks the task's model and a
  `ReviewingPipeline` that runs it after the inner checks accept a
  high-risk change; bootstrap wiring; the report shows the review; tests;
  docs.
- Out: specialist implementers, a reviewer on a different model or
  profile (a config key), prover/falsifier pairs, conflict resolution,
  reviewing lower-risk work, reviewing when the inner checks already
  failed, persisting reviews, showing them in clients.

## Rules (deterministic)

| Reviewer answer | `Review` check |
|---|---|
| every criterion `met` | passed, `2 of 2 criteria met` — no effect on the state |
| a grounded `unmet` (quotes a line found in a changed file) | failed, soft, naming criterion, file, and quote — the implementer retries with it |
| `unmet` without a found quote, `unclear`, a missing criterion | counted as unclear: passed with `1 of 2 met, 1 unclear` |
| timeout, provider error, malformed answer, no criteria | skipped with the reason |

Only tasks with `brief.risk.level == High` are reviewed, after every
inner check passed, so a failing change costs no model call.

## Decision: what a grounded `unmet` does

- **A (recommended): send it back.** A soft failure: the commit is
  rejected and the implementer's next attempt gets the finding as retry
  feedback, within the task's `max_retries`; when they run out the task
  fails with the finding.
- **B: advisory only.** Record it (passed with the finding in its message),
  show it in the report and in the completion gate's question; never
  block. Cheaper, but a VERIFIED high-risk change with an unmet criterion
  merges unasked.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/review.rs` (new), `lib.rs` | `REVIEW_CHECK`; `Verdict { Met, Unmet, Unclear }`; `Finding { criterion, verdict, file, quote }`; `parse(answer, criteria)`; `ground(findings, changes)` (downgrade an uncited `unmet`); `check(findings) -> ValidationResult` per the rules |
| `crates/core/src/verification.rs` | `assess` ignores a passed or skipped `Review` (a decision about the change, not evidence for it) |
| `crates/application/src/agent/reviewer.rs` (new), `agent/mod.rs` | the reviewer prompt (task words, criteria, constraints, each changed file's new and old content, truncated, as untrusted data), one call to the task profile's model with a 30 s timeout; `ReviewingPipeline { inner, factory: OnceLock }` implementing `ValidationPipeline` |
| `crates/application/src/daemon/bootstrap.rs` | wrap the pipeline; install the factory once it is built |
| `crates/application/src/daemon/chat/coding_task/report.rs`, `tests.rs` | `` `Review` passed (independent model review, not verification: 2 of 2 criteria met) ``; acceptance-criteria line says they were reviewed by a model, not checked by the system |
| docs | `docs/core/adaptive-orchestration.md`, `docs/semantic/verification-model.md`, `docs/core/workflow.md`, `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

Every validated attempt of a high-risk change costs one more model call
and up to 30 s; (A) a grounded unmet criterion now rejects a change that
merged before. No wire, persisted, config, or CLI change; no migration
guide.

## Tests

- core: parse (valid, missing criterion, extra prose, malformed); grounding
  (quote found, quote absent, quote in an unchanged file); the rules table;
  `assess` ignores a passed and skipped `Review` and counts a failed one.
- application: the pipeline skips a low-risk task and a change whose inner
  checks failed without calling the model; a scripted model's grounded
  unmet fails the check softly (A); a timeout skips it; the prompt carries
  no proposal reasoning.

## Verification

Focused tests, full gate, strict Clippy on latest stable, and a live check
with live-check-delegation on a high-risk `src/auth/session.rs` with a stub
copy that answers the review: one run where it reports all met (merged,
`Review` passed), one where it reports a grounded unmet (retried with the
finding in the worker's next request).

## Risks and rollback

- A wrong but well-quoted `unmet` burns retries; bounded by `max_retries`,
  and the finding is in the report.
- The reviewer shares the implementer's model, so its independence is of
  context, not of model; a separate reviewer profile is a later config key.
- Revert the branch.

## Approvals needed

Two new files (no deletion or rename), no dependency, persisted schema, or
migration guide. Decision A rejects changes that merge today.

## Progress log

- 2026-10-28 — drafted after #80 (AO6c merged). Next: agreement and the
  unmet decision.
- 2026-10-28 — agreed ("go ahead A"). Built on `feat/independent-review`.
  The reviewer's models come through a `ReviewModels` trait, which the
  behavior factory implements and bootstrap installs after building it,
  so the tests script the model without a factory. The findings index the
  criteria by number rather than repeating their text. Verified: core
  `review` 3 and `verification` 1 new; application `reviewer` 4 and 1 new
  report test; workspace tests all pass; full gate (10 steps, strict Clippy on Rust 1.99.1, latest stable). Not run
  live: the previous slice's scratch setup was declined, so this one did
  not ask again; the pipeline is covered with a scripted model.
