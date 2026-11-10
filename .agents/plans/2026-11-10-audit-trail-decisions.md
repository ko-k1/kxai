# Audit trail S2: security decisions are recorded and readable

Status: complete — 2026-11-10

Initiative I-004 Slice S2 ([now](../../dev/now.md)), task T-086. Design:
[audit trail](../../docs/core/security-model.md#audit-trail-design),
accepted 2026-11-10 with all four decisions.

## Goal

Denials and human-mediated allows publish a typed `SecurityDecision` event
into the durable journal, and `koteli-cli audit` lists them, after a daemon
restart too.

## Scope

- In: the event and its vocabulary; a `DecisionRecorder` in `koteli_core`;
  records from repository capability checks, handed-off writes, child
  authority refusals, chat confirmations (answered or unanswered), turns
  that pre-allow destructive tools, worker approvals (approve, deny,
  release), and the merge gate (human or policy); `koteli-cli audit` with
  `--task`, `--denied`, and `--output json`.
- Out (left for a later slice, recorded in `now.md` Deferred): the
  tool-level points `command_value`, `shell_policy`, and `project_path`,
  which need the bus threaded into tool runtimes; a per-task cap on
  repeated denials; a server-side kind filter; changing the misleading
  `RepoError::WriteDenied` on a refused read.

## Acceptance change

S2's acceptance said "a denied out-of-grant read". Every read grant is
`read:**`, so a worker that may read cannot be refused a read; the
reachable denial is an out-of-grant write. The live check uses that.

## Changes

| File | Change and why |
|---|---|
| `crates/shared/src/event.rs` | `Event::SecurityDecision(SecurityDecision)` with `DecisionOutcome`, `DecisionPoint`, `DecidedBy`; `task_id()`/`agent_id()` and readable text cover it. |
| `crates/core/src/audit.rs` (new), `crates/core/src/lib.rs` | `DecisionRecorder`: the bus plus the task and agent a decision point knows; bounds `reason` to 512 characters; a failed publish is logged. |
| `crates/infrastructure/src/repository/capability.rs` | Optional recorder; each denial (read, write, delete, unauthorized commit) is recorded. |
| `crates/core/src/handoff.rs` | Optional recorder; a refused handed-off write is recorded. |
| `crates/application/src/agent/repository_scope.rs`, `crates/application/src/agent/factory.rs` | The factory takes the bus (`with_events`) and gives the worker repository a recorder for its task and agent. |
| `crates/core/src/runtime/submit.rs` | A child refused by authority publishes a decision beside its `TaskFailed`. |
| `crates/agents/src/worker/steering.rs` | Approve, deny (with reason), and release publish decisions beside `AgentNodeApproval`. |
| `crates/application/src/daemon/chat/agent.rs`, `session.rs`, `chat.rs` | The parked reply is wrapped so the answer, or its absence, is recorded with the session; a turn started with `allow_destructive` is recorded once. Merge-gate questions are left to the gate. |
| `crates/application/src/daemon/chat/coding_task/approval.rs` | The gate records approve, decline, no answer, and no approver. |
| `crates/application/src/daemon/bootstrap.rs` | Wiring. |
| `crates/client/src/subscription.rs` | `EventStream::start_cursor()`, so a reader knows where replay ends. |
| `apps/cli/src/commands/audit.rs` (new), `commands/mod.rs`, `lib.rs`, `gateway/*`, `output/events.rs` | `koteli-cli audit`: learn the head cursor, replay from the oldest event to it, keep decisions, filter, print. |
| Exhaustive `Event` matches elsewhere (TUI, GUI, graph) | Arms for the new variant, found by the compiler. |
| `docs/core/security-model.md`, CLI docs, `CHANGELOG.md` | Current behavior. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice, task, and gap state. |

## Behavior and compatibility

- Persisted and wire (accepted with the design): a new additive event
  variant; older clients skip it, an older daemon replays it as `Tick`.
- Public CLI: a new `audit` subcommand (accepted with the design).
- Public library API: `EventStream::start_cursor`, additive.
- No decision changes: every check returns what it returned before.

## Tests

| Behavior | Boundary | Check |
|---|---|---|
| Denied write, delete, and unauthorized commit are recorded with task, agent, path, action | infrastructure unit | events on a bus |
| An allowed operation records nothing | infrastructure unit | no event |
| A handed-off write refusal is recorded | core unit | event |
| A child outside authority records `child_authority` | core runtime unit | event |
| Worker approve, deny with reason, release | agents unit | events |
| A chat confirmation answered deny, allow, and left unanswered | application unit | events with session and `by` |
| The merge gate records human and policy outcomes | application unit | events |
| `audit` stops at the head, filters `--task`/`--denied`, prints JSON | CLI unit with a fake gateway | output |

## Verification

Focused tests and the full gate. Live, with a stub model under the job's
tmp (a copy of the live-check stub whose worker also writes a file outside
its target): `ask --yes "TARGETS: src/a.rs"` records an out-of-grant write
denial and a pre-allowed turn; `ask "TARGETS: src/a.rs"` without `--yes`
records a declined `run_coding_task` confirmation. `koteli-cli audit` shows
them; after SIGTERM and restart it shows the same lines.

## Risks

- Event-enum matches across crates: the compiler finds them.
- A denial loop could flood the journal; measured in the live check only
  with the stub.

## Progress log

- 2026-11-10 — drafted under I-004's approval and the accepted design.
- 2026-11-10 — implemented. Deviation: the live check found that a worker's
  out-of-scope write is refused by the `write_file`/`edit_file` scope check
  before the `CapabilityEnforcer` sees it, so those tools record too
  (`code_repository_tools_recorded`), as the same `capability` point; the
  design's evidence table gained that row. `Action::Execute` maps to a new
  `run` action. Decisions are not a state delta for the root (`classify`
  returns none), so orchestration is unchanged. Live: a stub whose worker
  also writes `src/outside.rs`; `ask --yes` merged and `audit` showed
  `pre_allow` and `denied capability by policy: write src/outside.rs`; `ask`
  without `--yes` showed `denied confirmation by human: deny
  run_coding_task`; after SIGTERM and restart `audit --denied`, `audit
  --task`, and `trace` showed the same; 4 `SecurityDecision` lines on disk.
  Full gate passed (10 steps).
