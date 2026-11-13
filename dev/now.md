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

- **ID**: I-020
- **Status**: approved (the user, 2026-11-13: "approve")
- **Outcome**: a file tool that a daemon client drives through `workspace.open` and `workspace.call` records its policy refusals (out of the writable scope, not a project path, through a link) on the audit trail with the task and agent, as an in-process task worker's already do; allowed calls record nothing.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-019's recheck stands: only I-019 merged since, and no design page behind those rows changed). Among Partial rows this is a security override: the workspace service builds its enforcer and tools with no recorder (`crates/application/src/workspace.rs:92`, `:118`), so an authenticated TCP client's refused calls never reach `koteli-cli audit`; the security model and the Audit trail row misnamed the gap as task workers', which do record (`crates/application/src/agent/repository_scope.rs:41-66`).
- **Source gaps**: [Audit trail (security events)](gaps.md#security-model); owning page [security model](../docs/core/security-model.md#audit-trail).
- **Scope**: S1, `WorkspaceService` takes the daemon's event bus and gives each opened workspace's enforcer and file tools a recorder for its task and agent; the security model's recorded and not-recorded lists and the gaps row corrected.
- **Non-goals**: who may call `workspace.open`; a per-task cap on repeated denials; tamper evidence; new decision points, events, or config keys.
- **Decisions to make**: none (no wire, persisted, or config change).
- **First Vertical Slice**: S1: on a scratch daemon, a refused `workspace.call` appears in `koteli-cli audit` with its task and agent, and an allowed one adds nothing.
- **Dependencies**: none.
- **Verification**: unit tests seen failing first; the live check above; the full gate.
- **Feedback checkpoint**: after S1, which also meets the exit criteria.
- **Exit criteria**: live, refused workspace calls are on the audit trail and allowed ones are not; docs and gaps row updated; feedback recorded.
- **Deferred**: the security model's I-014 design evidence still says only chat turns record (history, left as written).
- **Skipped candidates**: Design and Not Yet Documented as I-019 recorded them. Partial: I-019's skips, unchanged; the audit trail's other missing pieces (repeated-denial cap, tamper evidence, approver identity: each needs a design).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A refused `workspace.call` (out of scope, not a project path) is a `SecurityDecision` with its task and agent, and an allowed call records nothing: unit tests seen failing first; live, `koteli-cli audit` on a scratch daemon lists the refusals. | T-123 | done |

## Last closed

I-019 (validation runs in the container when chosen) closed 2026-11-13
on the user's word. S1 (T-120) designed it in the security model and
corrected its `oci` advice to say it isolates `bash` only; the user
accepted all four decisions. S2 (T-121) added `[validation] sandbox =
"oci"` (default `"host"`): dependencies are fetched on the host into the
slot's own `CARGO_HOME`, then `TypeCheck`, `Lint`, and `Tests` run through
the OCI runner with no network, `--pull never`, the slot's user, and only
the build variables; the daemon refuses to start without `[agent_sandbox]`
or a usable runtime and image, and a runtime failure fails the check with
no host fallback. S3 (T-122) sent `check_change` through the same path; a
runtime failure gives no verdict. Verified by unit tests seen failing
first against a fake runtime that records its arguments and live on
scratch daemons with a logging fake `podman`; gate and Clippy on Rust
1.100.0 passed for each code slice. Feedback: "confirm recommendation"
after S1; the user closed it after S3. Deferred: any check inside a real
container (no Docker or Podman on this host), so the user mapping, PID
limit, toolchain pins, and start-up cost stay the design's unknowns;
repository operations in a container; Windows container specifics;
caching images or toolchains.

## Overrides in force

None
