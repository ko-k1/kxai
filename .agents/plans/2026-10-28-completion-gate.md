# AO4b/AO6b: `approve:` grants and the completion gate

Status: complete — 2026-10-28

## Goal

A high-risk change the system cannot verify (`PARTIAL`, `UNVERIFIED`) does
not merge on an agent's say-so: before its commit, the workflow asks a
holder of `approve:unverified-merge`, and only a human holds that grant —
the person whose chat delegated the task, answering a confirmation that
names what was not checked. No agent can approve its own or a sibling's
work.

## Today (checked in code)

- `TransactionalWorkflowDriver::complete_task`
  (`crates/infrastructure/src/workflow.rs`) commits as soon as validation
  is accepted; nothing between validation and commit reads `task.brief.risk`.
  AO6a only reports a high-risk merge below `VERIFIED`.
- `koteli_core::authority::Grant` has `read:`, `write:`, `execute`,
  `network`, `spawn:`; no `approve:`.
- The chat's confirmation path already exists end to end:
  `ChatEvent::ConfirmRequest { id, name, details, response }` goes on the
  turn's event channel; the daemon parks the reply, publishes
  `ChatAgentEvent::ConfirmRequest`, and denies it after 300 s unanswered
  (`daemon/chat/agent.rs`); clients answer through `agent.confirm`
  (CLI `ask`, `chat`, TUI, GUI all handle it). `ask --yes` answers allow,
  plain `ask` answers deny.
- `run_coding_task`'s `ProgressSink` holds that same channel's sender, so
  the delegation can raise a confirmation mid-tool with no wire change.
- High-risk tasks also come from `task.submit` (`daemon/tasks.rs`), which
  has no chat and so no human to ask.

## Scope

- In: `Grant::Approve(Approval::UnverifiedMerge)` (`approve:unverified-merge`),
  never compiled into an agent's authority; a `CompletionGate` trait in core
  consulted by the workflow between validation and commit when a task is
  high-risk and its checks assess below `VERIFIED`; the daemon's gate routes
  the question to the delegating chat's human as a confirmation; a refusal
  is a fatal validation failure named `CompletionGate`; the report says who
  accepted or refused; tests; docs.
- Out: approval for anything but this merge (design proposals, A2A
  grants), approvers other than the delegating human, checking acceptance
  criteria, re-evaluating the mode after a refusal (AO6c), a client-side
  distinction between this confirmation and a tool's, persisting decisions.

## Decisions

1. **No human to ask** (a `task.submit` task, or the chat that delegated
   has ended):
   - **A (recommended): refuse.** The gate's point; the refusal says to
     delegate from a chat to get approval. High-risk `task.submit` work
     below `VERIFIED` stops merging — a behavior change.
   - **B: merge with AO6a's warning**, as today. The gate then guards only
     chat delegations.
2. **`ask --yes`**: the CLI already allows every confirmation under it.
   - **A (recommended): counts as approval**, documented as the human's
     blanket consent; no client change.
   - **B: the CLI denies gate confirmations even under `--yes`** (matched
     by the confirmation's name), so only an interactive yes merges; a
     client change in `apps/cli`.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/authority.rs` | `Grant::Approve(Approval)`, `Approval::UnverifiedMerge` shown as `approve:unverified-merge`; `compile` never issues it (test) |
| `crates/core/src/completion_gate.rs` (new), `lib.rs` | `needs_approval(&Task, &Verification) -> bool` (high risk and below `VERIFIED`); `trait CompletionGate { async fn decide(&Task, &Verification) -> GateDecision }`; `GateDecision { Approved { by }, Refused { reason } }`; `RefuseAll`, the default with no approver |
| `crates/infrastructure/src/workflow.rs` | `with_gate(Arc<dyn CompletionGate>)`; after accepted validation, ask when `needs_approval`; a refusal returns `ValidationFailed { is_fatal: true }` with a failed hard `CompletionGate` result added, so no retry asks again and the recorded checks say why |
| `crates/application/src/daemon/chat/coding_task/approval.rs` (new) | `ChatApprovals`: root task → the delegating turn's sender, holding `approve:unverified-merge`; implements `CompletionGate` by raising `ConfirmRequest { name: "merge_unverified", details: task, risk reasons, state, skipped checks }` and awaiting the answer; a child resolves through `task.parent`; records each decision for the report |
| `crates/application/src/daemon/chat/coding_task.rs`, `coding_task/report.rs`, `coding_task/tests.rs` | register the root's approver for the delegation's life (dropped on settle); the report adds `Approved below VERIFIED by the human (approve:unverified-merge)` or `Refused: … not approved` |
| `crates/application/src/daemon/bootstrap.rs` | one `ChatApprovals` shared by the workflow and the pipeline |
| decision 2B only: `apps/cli/src/commands/ask.rs` | deny `merge_unverified` under `--yes` |
| docs | `docs/core/adaptive-orchestration.md`, `docs/semantic/verification-model.md`, `docs/core/workflow.md`, `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md` (a confirmation can arrive while `run_coding_task` runs), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

A high-risk change below `VERIFIED` now waits for a human yes before it
merges; a no, a 300 s silence, or (1A) no human refuses it. Everything
else merges as today. No wire change: the confirmation reuses
`ChatAgentEvent::ConfirmRequest` and `agent.confirm`, which every client
handles; no persisted, config, or CLI-option change; no migration guide.
`WorkflowDriver` gains no method; the gate is a constructor option.

## Tests

- core: `compile` never grants `approve:`; `needs_approval` table (risk ×
  state); `RefuseAll` refuses.
- infrastructure: a high-risk `PARTIAL` change commits when the gate
  approves, is refused as fatal with a `CompletionGate` result when it
  refuses, and never asks for a low-risk or `VERIFIED` change.
- application: the gate raises one confirmation naming the skipped checks
  on the delegating turn's channel; allow merges, deny and a dropped reply
  refuse; a child task reaches its root's approver; no registered approver
  refuses (1A); the report names the decision.

## Verification

Focused tests, full gate, strict Clippy on latest stable, and a live check
with live-check-delegation on a high-risk target (`src/auth/session.rs`,
no `Cargo.toml`, so `PARTIAL`): `ask --yes` merges with the approval line;
plain `ask` is refused with `CompletionGate`.

## Risks and rollback

- A wait of up to 300 s counts against the task's deadline; a short
  `--timeout` can expire first. The refusal then reads as a timeout.
- While waiting, another commit may change the files; the repository's
  snapshot check rejects the stale commit as today.
- A split high-risk task asks once per child.
- Revert the branch.

## Approvals needed

Two new files (no deletion or rename), no dependency, persisted schema, or
migration guide. Decision 1A refuses work that merges today.

## Progress log

- 2026-10-28 — drafted after #78 (AO6a merged). Next: agreement and the
  two decisions.
- 2026-10-28 — agreed ("go ahead"; no options named, so the recommended
  1A and 2A). Built on `feat/approve-grants`. Corrections found while
  building: `task.submit` no longer exists (ADR-0012 removed human task
  creation), so 1A's no-approver refusal reaches a `task retry` of a
  delegated task and a delegation whose chat ended; and plain `ask` refuses
  `run_coding_task` itself, so it never reaches the gate. The gate's
  decision is recorded as a `CompletionGate` check (passed with the
  approver, or failed with the reason), and `assess` ignores a passed one,
  so an approval never raises the state; the report reads it from the
  checks, so `ChatApprovals` keeps no decision log. `interaction-model.md`
  needed no change: its approval cards already cover any confirmation.
  Verified: core `completion_gate` 3, `authority` 6 (1 new),
  `verification` 4 (1 new); infrastructure workflow 10 (4 new);
  application `approval` 4 and 2 end-to-end tests through the real runtime
  (allow merges, deny discards; asked once each); workspace tests all
  pass; full gate (10 steps, strict Clippy on Rust 1.99.1, latest stable).
  Live, with live-check-delegation on `src/auth/session.rs` without
  `Cargo.toml` and `ask --yes`: the daemon logged `asking the delegating
  chat to approve a merge … state=PARTIAL` and `unverified merge approved`,
  the result read `` `CompletionGate` passed (approved by the human in chat
  session … at PARTIAL) `` and `High-risk change merged at PARTIAL because
  a human approved it`, and the file changed. The skill's stub sends no
  acceptance criteria, so a high-risk target is refused before submission;
  a copy that sends one ran from the job's tmp dir. The deny path was not
  run live (no CLI client allows the delegation but denies the gate); the
  end-to-end test covers it.
