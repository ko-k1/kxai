---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-10
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-008
- **Status**: approved (2026-11-10; the user approved the additive `DecisionPoint` values and chose agent-supplied paths only for `project_path`)
- **Outcome**: the three tool-level refusals the accepted [audit trail design](../docs/core/security-model.md#audit-trail-design) names but S2 left out are recorded as `SecurityDecision` events: a command the shell policy refuses (`shell_policy`), a value an operator command tool refuses (`command_value`), and an agent-supplied path the project path resolver refuses (`project_path`). An operator then sees every policy refusal of a task or chat session in `koteli-cli audit --denied`, not only the repository, handoff, authority, confirmation, approval, and merge-gate ones.
- **Why now**: no Design or Not Yet Documented gap is actionable (skipped candidates below), so the next class is Partial. The audit trail's tool-level points have been the Partial runner-up twice. Their design is accepted, so the first slice needs no design round, and they close a security gap: today a refused shell command or command value leaves only the tool result, which `audit` cannot find. The I-007 consistency leftovers (chat-undo pins, outside edits) are narrower, and rebase has no design. The HTTP connection bound and merge conflict resolution unblock nothing more.
- **Source gaps**: [Audit trail (security events)](gaps.md#security-model-aspirational-docscoresecurity-modelmd); owning page [security model](../docs/core/security-model.md#audit-trail-design), whose design says S2 built every point "except the tool-level points (`command_value`, `shell_policy`, `project_path`)".
- **Scope**: three new lower-case `DecisionPoint` values (an additive wire and persisted change in `koteli-shared`, under the [compatibility](../.agents/rules/compatibility.md) rule); publishing from `CommandPolicy` (`crates/infrastructure/src/process.rs`), the operator command tool (`crates/infrastructure/src/tools/command_tool.rs`), and the agent-facing uses of `ProjectPathResolver`, through `koteli_core::audit::publish_decision` with whichever task, agent, or session the caller knows; the audit section of the security model and the gaps row.
- **Non-goals**: the design's other open items (retention longer than the journal's, a per-task cap on repeated denials, tamper evidence, approver identity); recording allowed calls; changing what any policy allows.
- **Decisions**: `project_path` records only refusals of paths an agent supplied to a tool, not the repository's internal resolutions (user, 2026-11-10). The design already decides that a record never holds a refused command value, shell command text, or tool arguments: the subject is the tool and argument name or program name, and the reason is the policy's text, masked like every record.
- **First Vertical Slice**: S1, `shell_policy`.
- **Plan**: S1 in [audit shell policy](../.agents/plans/2026-11-10-audit-shell-policy.md); S2 in [audit command value](../.agents/plans/2026-11-10-audit-command-value.md); S3 in [audit project path](../.agents/plans/2026-11-10-audit-project-path.md).
- **Dependencies**: none; no new production dependency. The `DecisionPoint` addition needs your ask-first approval for a persisted schema, given with this Initiative.
- **Verification**: per slice, a scratch `kotelid` (mock provider) where a worker or chat tool hits the refusal, then `koteli-cli audit --denied` output showing the record with its point, task or session, subject, and reason, and no refused value in it; focused `cargo test` for each publishing point; the full gate.
- **Feedback checkpoint**: after S1, you check the `audit` output and whether the subject and reason say enough without the command text.
- **Exit criteria**: all three points recorded and verified live, the audit section and gaps row updated, and feedback recorded.
- **Skipped candidates**: spawn conditions (needs your call on using complexity, per the adaptive-orchestration policy; the gaps row's "no complexity scoring" is out of date since I-002); ordered plan steps (waits on evidence of long coupled chains); semantic conflict detection and semantic locking ([ADR-0003](../docs/adr/0003-semantic-locking.md) is deferred and authorizes nothing); deadlock detection (no locks); world versions, entities, cognitive transactions, evidence and causal graphs, semantic memory, interaction routing, MVCC rebase, and consistency levels (proposed designs with no bounded first slice); Domain Lead and Reviewer/Planner/Tester agents (no slice-level design); OpenTelemetry (a new production dependency); microVM sandbox, signed grants, MCP nodes, A2A, distributed log store, log-driven context, input messages and mailboxes, and ADR-0014's later phases (distributed or unplanned); domain resource limits (no domain model) and complex priority scoring (no consumer: every delegated task is still submitted at priority 100). Partial runners-up: the I-007 consistency leftovers, the HTTP connection bound, and merge conflict resolution.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | In a scratch daemon, a command the shell policy refuses appears in `koteli-cli audit --denied` as `shell_policy` with its task or session, the program or tool name, and the policy's reason, and the command text appears nowhere in the record. | T-092 | done |
| S2 | A value an operator command tool refuses appears in `audit --denied` as `command_value` with the tool and argument name, never the value. | T-093 | done |
| S3 | An agent-supplied path the resolver refuses (escapes the root, invalid) appears in `audit --denied` as `project_path` with the path and reason, and routine repository resolutions add no records. | T-094 | done |

## Deferred

- The audit design's other open items: retention longer than the journal's (option B), a per-task cap on repeated denials, tamper evidence, and authenticated approver identity.

## Last closed

I-007 (chat-turn commits) closed 2026-11-10 on its exit criteria. S1 (T-091,
a chat turn's commit under `kotelid` pins what it replaces into running task
workers and sends the stale-read notice, `TaskStaleByChat`) verified live;
the user chose pins plus an additive notice, and feedback 2026-11-10: the
user accepted S1. Deferred: chat undo pins, TUI/GUI task-detail rows for
chat stale reads, and the items I-006 left (pins across a whole attempt,
rebase, rule SI) in the
[Consistency Model](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd)
snapshot-isolation row.

## Overrides in force

None
