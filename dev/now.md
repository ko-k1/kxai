---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-051
- **Status**: approved (by the user 2026-11-24, "approve")
- **Outcome**: delegated work survives what stops it today: a `kotelid` restart resumes each in-flight agent from its execution snapshot instead of deleting it; a plan's steps can wait for each other; the runtime itself suspends an agent (a budget or provider pause) and resumes it through the unused `suspended` and `resuming` states; repository operations can run in the OCI container, under Podman as well as Docker.
- **Why now**: the user took runtime robustness back into pre-release scope on 2026-11-24 and chose it first ("Runtime robustness"), ahead of more agent roles, smarter routing, and semantic memory, which all run longer work that has to survive restarts.
- **Source gaps**: [Ordered plan steps (S6)](gaps.md) (Design); Execution snapshots and store, Suspension mechanism, Container sandbox, Sandbox (container) (Partial). Owning pages: [execution runtime](../docs/core/execution-runtime.md), [security model](../docs/core/security-model.md).
- **Scope**:
  - S1 (design, no code): an ADR and plan for resume and suspension: what a snapshot must hold to resume (conversation, attempt, overlay, pinned versions, budget), which states resume and which end as `interrupted` with a reason, how a resumed worker meets a repository that moved on, when the runtime suspends an agent, and the wire and persisted changes (each asked of the user).
  - S2: resume from snapshots at `kotelid` start, seen live by killing the daemon mid-task and watching the task finish after restart.
  - S3: runtime-driven suspension through `suspended` and `resuming`, seen live.
  - S4: ordered plan steps (design then code): a step waits for the steps it depends on, seen live with two dependent targets.
  - S5: repository operations in the OCI container and Podman support, seen live under Podman if it is installed here (UNVERIFIED otherwise).
- **Non-goals**: Firecracker microVMs; MVCC with rebase; snapshots of chat turns (the daemon already keeps conversations).
- **Decisions to make**: the snapshot format change (persisted; ask first); which states resume; the suspension triggers; whether Podman is in scope if it is not installed on this host.
- **First Vertical Slice**: S1's design.
- **Dependencies**: Podman on this host for S5's live check.
- **Verification**: live checks with the scratch daemon and stub model ([live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md)), killing and restarting the daemon; the gate on every slice.
- **Feedback checkpoint**: after S1 (the design and its persisted changes), and after S2.
- **Exit criteria**: each slice's live check recorded in `dev/tasks.md`; the four Partial rows Done and the Design row Done or Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | An ADR and plan answer what a snapshot holds to resume, which states resume, a moved-on repository, suspension triggers, and the persisted and wire changes; the user agrees; docs checks pass. | T-230 | done |
| S2 | Killing `kotelid` mid-task and starting it again finishes the task from its snapshot (seen live); a snapshot that cannot resume ends `interrupted` with its reason. | T-231 | done |
| S3 | The runtime suspends and resumes an agent on the S1 triggers, with `AgentLifecycleChanged` showing `suspended` and `resuming` (seen live). | T-232 | done |
| S3b | A gate a task reaches after a restart, or while no turn waits on it, is asked in its conversation as a typed prompt, answered there or by its unattended policy (ADR-0017 Decision 3). | T-233 | done |
| S4 | The [ordered plan steps design](../docs/core/adaptive-orchestration.md#ordered-plan-steps-design) is written and its decisions accepted; docs checks pass. | T-235 | done |
| S4b | A coupled group splits into layers by call direction; a dependent step waits, starts from earlier steps' staged changes, and the split task lands in one commit; `task status` shows `after` (seen live with a two-file chain). | to create | pending |
| S5 | Repository operations run in the OCI container, under Podman and Docker (live where installed). | to create | pending |

## Last closed

I-050 (pre-release 0.2.0-rc.1) stopped by the user 2026-11-24 after S3: "these
still cant create tag, there are so many important feature left". S1 (T-227):
the [readiness audit](../.agents/plans/2026-11-24-pre-release-readiness.md).
S2 (T-228): the changelog regrouped into one section per kind with
highlights, the release runbook's rule against new headings, and the
migration-release test by `major.minor`. S3 (T-229, cancelled): the bump to
`0.2.0-rc.1` merged (#426) and was undone the same day; `dev` is `0.1.0`
again and no tag exists. The user took four deferred areas back into
pre-release scope ([release scope](gaps.md#release-scope)): semantic memory
and world, more agent roles, smarter routing and cost, and runtime
robustness.

## Overrides in force

None.
