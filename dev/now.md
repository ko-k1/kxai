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

- **ID**: I-023
- **Status**: approved
- **Outcome**: `[agent_shell] mode = "oci"` and `[validation] sandbox = "oci"` are seen working in a real Docker container for a delegated task, and whatever breaks there is fixed.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-017's recheck stands: only I-021 and I-022 merged since, and no design page behind those rows changed; ordered plan steps still waits on `task stats` numbers). Among Partial rows this is a security override: the [security model](../docs/core/security-model.md) advises projects that need isolation to select `oci`, yet no part of it has run in a real container ([validation in a container](../docs/core/security-model.md#validation-in-a-container-design): "no container runtime is installed on the development host"). Docker 29.9.3 is now installed.
- **Source gaps**: [Sandbox (container)](gaps.md#security-model) ("Not seen in a real container yet") and [Container sandbox](gaps.md#workflow-pipeline); owning page [security model](../docs/core/security-model.md#validation-in-a-container-design).
- **Scope**: S1, a live delegation on a scratch daemon with the stub model and both settings on, against a local Rust image; fixes for what fails, each with a regression test; the security model page, the two gaps rows, and a CHANGELOG entry if behavior changes.
- **Non-goals**: containers for repository operations; Podman; pulling images automatically; changing the user's Docker setup beyond what the user does.
- **First Vertical Slice**: S1, as in the queue.
- **Dependencies**: environment, provided by the user: the Docker service running, the user's access to it (the `docker` group, which is root-equivalent, or rootless Docker), and a Rust image pulled locally.
- **Verification**: `docker events` or `docker ps` output showing each container with `--network none` and `--read-only`; the task's `Merged` state from `koteli-cli ask`; regression tests seen failing first for any fix; the full gate and Clippy on the latest stable.
- **Feedback checkpoint**: after S1, which also meets the exit criteria.
- **Exit criteria**: a delegated task's shell, `check_change`, and validation ran in a real container, live, and merged; failures found are fixed or recorded; docs and gaps rows say what was seen; feedback recorded.
- **Deferred**: one shared `allow_destructive` resolution for the TUI and the CLI (I-022).
- **Skipped candidates**: Design and Not Yet Documented as I-017 recorded them. Partial: one shared `allow_destructive` resolution (drift risk only; no user-visible change today); the TUI and GUI complexity display and setting sources (small: the CLI shows both); I-021's and I-019's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Live, a delegated task's `bash`, `check_change`, and validation cargo checks run in Docker containers with no network and a read-only root filesystem, and the task merges; failures found get regression tests seen failing first; the security model says what was seen. | T-126 | blocked |

## Last closed

I-022 (`config show` names each setting's source) closed 2026-11-13 on
the user's word. S1 (T-125) added `load_layered_daemon_file`, which reads
the home, shared project, and personal `koteli.toml` files level by level.
`koteli-cli config show` now lists the files, each key's source, and
under "Set but not applied" what nothing applies: a shared
`allow_destructive = true`, a project file's daemon keys, and personal-file
keys other than `allow_destructive`. JSON keeps `found`, `path`, and
`config` (with the resolved `allow_destructive`, the user's choice) and
adds `files`, `sources`, and `ignored`. Verified by unit tests seen failing
first and live with the real `koteli-cli` in a scratch home and project;
gate and Clippy on Rust 1.100.0 passed (#258). Feedback: the user closed it
after S1. Deferred: one shared `allow_destructive` resolution for the TUI
and the CLI (today the rule is in both); `config` JSON fields for tables
such as `[validation]`; the TUI and GUI showing setting sources; the TUI
and GUI complexity display (I-021).

## Overrides in force

None
