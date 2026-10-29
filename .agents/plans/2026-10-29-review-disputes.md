# An implementer disputes a review finding with evidence (Roadmap 4.2, N1)

Status: complete — 2026-10-29

## Goal

Start Roadmap 4.2 where agents already disagree: the independent review
(AO7a) against the implementer. Let the implementer present a proposal with
evidence, let the system decide what the evidence is worth, and escalate a
disagreement both sides ground to the delegating human.

## Today (checked in code on master 20e94df)

- A grounded `unmet` finding fails the `Review` check softly; the
  implementer's retry gets only the message, so a wrong finding repeats
  until the retries run out and the task fails.
- The completion gate's `decide(task, verification)` saw check names only.

## Scope

- In: a `dispute_review` worker tool offered after a review found criteria
  unmet; a ledger of open findings and disputes; grounding a dispute on a
  line of the change; showing weighed disputes to the reviewer; a
  `ReviewDispute` check for a finding both sides still ground; the gate's
  question quoting it; the report quoting it whole; tests; docs.
- Out: voting among more than two agents, an LLM judge, disputes between
  sibling sub-tasks, journaling disputes over a restart.

## Changes

| File | Change |
|---|---|
| `crates/core/src/dispute.rs` (new) | `Dispute`, `DisputeLedger` (bounded; `record_unmet`, `has_open`, `submit`, `take`), `ground`, `contest`, `check`, `DISPUTE_CHECK` |
| `crates/core/src/review.rs` | `quotes_change` shared with disputes |
| `crates/core/src/completion_gate.rs`, `crates/infrastructure/src/workflow.rs` | `CompletionGate::decide` also takes the checks |
| `crates/agents/src/worker/dispute.rs` (new) | the `dispute_review` tool (`DisputeReview`) |
| `crates/application/src/agent/{factory,reviewer}.rs` | the factory owns the ledger and offers the tool while a finding is open; the review takes, grounds, shows, and contests disputes and records what stays unmet |
| `crates/application/src/daemon/chat/coding_task/{approval,report}.rs` | the gate question quotes the dispute; the report quotes a dispute up to 600 characters |
| docs | adaptive orchestration (AO7d), roadmap 4.2 and AO7, gaps, tasks (T-076), changelog |

## Behavior and compatibility

A new worker tool, shown only on a retry after an unmet finding, and a new
check name in `task.get` / `task list` (additive; checks are not persisted).
A finding both sides ground no longer rejects the change; the gate decides
it. No config, persisted, or wire schema change.

## Decisions

1. A contest is a skipped check, so the existing gate asks the human; no
   new verification state. Agreed with the plan ("go ahead").
2. One dispute per criterion per task; the second round is the human's.
3. The reviewer sees a weighed dispute although it never sees the
   implementer's reasoning: the dispute is a claim the system checked
   against the change.
4. Built in a new `koteli_core::dispute` module rather than inside
   `review.rs`, which only parses and grounds findings.

## Progress log

- 2026-10-29 — drafted after #97; agreed ("go ahead"). Built on
  `feat/review-disputes`. Verified: core tests for who may dispute what and
  how often, the ledger bound, grounding, and contest versus concession
  (with `assess` giving `PARTIAL`); the tool's refusals; reviewer tests where
  a finding both sides ground is left to a human (the question shows the
  dispute, `Review` passes, `ReviewDispute` is skipped, no second round;
  fails with the contest disabled) and where an ungrounded dispute is not
  weighed and the retry says why; the gate question quoting the dispute;
  the report quoting it whole (fails at the old 160-character limit); full
  gate (10 steps). Live, with live-check-delegation and a stub whose
  reviewer always finds the TTL criterion unmet and whose worker disputes
  once offered `dispute_review`: the daemon logged the failed review, the
  dispute, the second review, "a review finding stays disputed; a human
  decides", the gate asking the delegating chat, and the approval at
  `PARTIAL`; the task merged, and the report listed the `ReviewDispute`
  check and `CompletionGate` approved. That run's report cut the dispute at
  160 characters, so the report now allows 600 for it.
