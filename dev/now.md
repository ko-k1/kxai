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
