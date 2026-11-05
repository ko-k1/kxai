---
title: Dev Index
description: AI-friendly manifest of all tracking files in dev/. Machine-parseable metadata.
last_updated: 2026-11-05
---

# Dev Index

## Files

| File | Purpose | Read first when... |
|------|---------|--------------------|
| now.md | The single active Initiative and its slice queue, or `None` | you need to know what to work on |
| tasks.md | Task execution: `Active` (the Initiative's tasks), `Backlog`, `Completed`, `Cancelled` | you need a task's detail or history |
| status.md | Live project snapshot: build state, known gaps, consumer app status | starting a new session after a gap |
| progress.md | Per-component completion tracking by work stream | checking delivery status of a specific component |
| gaps.md | Implementation reality per component in four classes: Design, Not Yet Documented, Partial, Done | you're reading aspirational docs and need reality check, or ranking candidates |

## How they relate

One owner per fact ([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)): `now.md` is the current focus and queue, `gaps.md` is implementation reality (not a work queue), `tasks.md` is task execution and history, and `progress.md` and `status.md` are broader snapshots. A Slice in `now.md` names its task in `tasks.md`; finishing it updates its row in `gaps.md`. `python scripts/check_agent_files.py` checks these links between them.

## Conventions

- Every file uses YAML frontmatter for fast metadata extraction
- Task IDs follow `T-NNN` pattern for unambiguous cross-referencing
- Status values: `pending` | `in_progress` | `done` | `blocked` | `cancelled`; `Active` never holds `done` or `cancelled`
- Gap classes in `gaps.md`: `⚪ Design` | `❌ Not Yet Documented` | `🟡 Partial` | `🟢 Done`
- Priority: `critical` | `high` | `medium` | `low`

## Rules

Agent rules live in [`.agents/`](../.agents/README.md); the changelog rule is in [`rules/git.md`](../.agents/rules/git.md).
