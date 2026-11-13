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

- **ID**: I-019
- **Status**: approved (the user, 2026-11-13: "approve")
- **Outcome**: when the operator chooses container isolation, a delegated task's validation checks (`cargo check`, `clippy`, `test`) and a worker's `check_change` run inside the OCI sandbox instead of as host processes, so build scripts and tests a model wrote no longer run with the user's permissions; without that choice nothing changes, and the security model stops implying that `oci` isolates more than it does.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-017's skipped candidates, rechecked 2026-11-13: no design page behind those rows changed since; ordered plan steps still waits on real-use numbers, and the only local task store still holds the same 3 tasks from 2026-11-10). Among Partial rows this is a security override: [security model](../docs/core/security-model.md) advises "Projects requiring isolation should select `oci`", yet with `oci` chosen validation still starts `cargo` on the host in the materialized directory (`crates/infrastructure/src/validation.rs:216`, `run_command`, called for `TypeCheck`, `Clippy`, and `Tests` at `:408-443` and the change check at `:531`), and `cargo` runs the build scripts and tests the worker wrote. The OCI runner already exists for `bash` (`crates/infrastructure/src/process/oci.rs`).
- **Source gaps**: [Container sandbox](gaps.md#workflow-pipeline) ("repositories and validation do not") and [Sandbox (container)](gaps.md#security-model); owning pages [security model](../docs/core/security-model.md#workspace-validation-and-commit-binding) and [workflow](../docs/core/workflow.md#validation-workspace).
- **Scope**: S1, design (validation in a container is not designed): evidence, options, and a recommendation in the security model for how the choice is configured, how dependencies resolve with no network in the container, how the warm build directory and toolchain reach it, and how an unusable runtime or image fails closed; the misleading `oci` advice corrected. S2, validation checks run in the container when chosen. S3, `check_change` goes through the same path. Docs and the gaps rows per slice.
- **Non-goals**: repository commits or rollback in a container; pulling images; network access for builds; changing any default; non-cargo validation.
- **Decisions to make**: at S1, the configuration shape (reuse `[agent_shell].mode` or a new key: a config change, so I ask) and how dependencies are fetched (for example `cargo fetch` on the host, then `--offline` with the registry mounted read-only); both are security-boundary choices for you to approve with the design.
- **First Vertical Slice**: S1 is design. The first code slice, S2: with container validation chosen, a delegated task's checks start through the container runtime with the workspace mounted, no network, and the sandbox's restrictions, and fail closed when the runtime or image is unusable; without it, checks run on the host as today.
- **Dependencies**: S2 and S3 live evidence needs Docker or Podman and a local image with a Rust toolchain on this machine; neither runtime is installed (checked 2026-11-13). Without them, unit tests against a fake runtime executable that records its arguments prove the command, and a real container run stays UNVERIFIED.
- **Verification**: S1 by the docs checks and your review of the design; S2 and S3 by unit tests seen failing first, a live delegation with [live-check-delegation](../.agents/skills/live-check-delegation/SKILL.md) once a runtime exists, and the full gate.
- **Feedback checkpoint**: after S1 (the design and its decisions).
- **Feedback**: after S1, the user accepted the design's four decisions ("confirm recommendation", 2026-11-13; [decisions](../docs/core/security-model.md#decisions-accepted-2026-11-13)).
- **Exit criteria**: with container validation chosen, a delegated task's checks and `check_change` run in the container, and fail closed without a usable runtime or image; without it, behavior is unchanged; design page and gaps rows updated; feedback recorded.
- **Deferred**: repository operations in a container; Windows container specifics; caching images or toolchains for the user.
- **Skipped candidates**: Design and Not Yet Documented as I-017 recorded them, rechecked above. Partial: execution snapshots (R1: retrying an interrupted task already resumes from the worker's checkpoint, S7b); I-018's deferrals (`AGENTS.md` in subdirectories, the coordinator's planning call: user value, no security risk); publishing `ChangeProposed` and `CommitRejected` (observability only); transitive impact analysis (stale reads are already detected at commit); `koteli-cli chat` undo across a restart (narrow); the rest of I-018's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The security model holds a validation-in-container design with evidence, options, and a recommendation you approve, and no longer implies `oci` isolates validation: docs checks pass. | T-120 | done |
| S2 | With container validation chosen, a delegated task's `TypeCheck`, `Clippy`, and `Tests` start through the container runtime with no network and fail closed without a usable runtime or image; without it they run on the host: unit tests seen failing first; live where a runtime exists. | to create | pending |
| S3 | `check_change` runs through the same container path: a unit test seen failing first; live where a runtime exists. | to create | pending |

## Last closed

I-018 (task workers follow the project's `AGENTS.md`) closed 2026-11-13
on the user's word. S1 (T-118) moved the chat turn's loader to
`crates/application/src/project_instructions.rs` and gave every code
worker of a delegated task the task repository's `AGENTS.md`, after the
task on every model call and outside the conversation a checkpoint saves,
so a resumed attempt reads the file again; on a fresh attempt it counts
toward the context total after the files. S2 (T-119) gave the independent
reviewer the same file after the change it reviews, read for each review.
Both are on for an on-disk task repository only. Verified by unit tests
seen failing first against no-op builders and live on a scratch daemon and
home against a stub model that logged each request: the worker's and the
reviewer's requests carried the guidance with the file and none without
it; gate and Clippy on Rust 1.100.0 passed for each slice. Feedback:
"next" after S1 (#244); the user closed it after S2 (#245). Deferred:
`AGENTS.md` files in subdirectories; a separate budget for guidance
against small context windows; the coordinator's planning call; a
resumed attempt and a coordinator's children are not seen live.

## Overrides in force

None
