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

None

## Last closed

I-023 (OCI isolation runs in a real container) closed 2026-11-13 on the
user's word. S1 (T-126) ran a delegated task on a scratch daemon under
rootful Docker 29.9.3 with `[agent_shell] mode = "oci"` and `[validation]
sandbox = "oci"`, and fixed the two defects that showed only there: Docker
refused every container over a bare `rw` mount field, and the shell's
container ran as a root without capabilities that could not write its
workspace (every container now runs as its workspace's owner). Live, the
chat's `bash` ran as uid 1000 with a read-only root and no network, the
worker's `check_change` and every validation check ran in containers, and
the task merged `VERIFIED`, also with a registry dependency. Unit tests
seen failing first; gate and Clippy on Rust 1.100.0 passed (#259).
Feedback: the user closed it after S1. Deferred: Podman, unseen live; the
official `rust` image lacks clippy, so the user builds one with it; one
shared `allow_destructive` resolution for the TUI and the CLI (I-022).

## Overrides in force

None
