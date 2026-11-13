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
