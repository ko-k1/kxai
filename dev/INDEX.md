---
title: Dev Index
description: AI-friendly manifest of all tracking files in dev/. Machine-parseable metadata.
last_updated: 2026-11-11
---

# Dev Index

## Files

| File | Purpose | Read first when... |
|------|---------|--------------------|
| now.md | The single active Initiative and its slice queue, or `None` | you need to know what to work on |
| tasks.md | Task execution: `Active` (the Initiative's tasks), `Backlog`, `Completed`, `Cancelled` | you need a task's detail or history |
| gaps.md | Implementation reality per component in four classes: Design, Not Yet Documented, Partial, Done | you need to know what exists, or are ranking candidates |

## How they relate

One owner per fact ([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)): `now.md` is the current focus and queue, `gaps.md` is implementation reality (not a work queue), and `tasks.md` is task execution and history. A Slice in `now.md` names its task in `tasks.md`; finishing it updates its row in `gaps.md`. `python scripts/check_agent_files.py` checks these links between them.

Nothing here restates a fact another file owns ([one owner per fact](../docs/document-manifest.md#one-owner-per-fact)). How much of a page is built is that page's `Status` line, listed for every page in the [documentation index](../docs/INDEX.md); product phases are in the [roadmap](../docs/vision/roadmap.md); packages and commands are in the [workspace](../.agents/reference/workspace.md) and [commands](../.agents/reference/commands.md) references; build and test results are the gate's output. `python scripts/check_docs.py` holds each `gaps.md` section against the `Status` label of the pages it names.

## Conventions

- Every file uses YAML frontmatter for fast metadata extraction
- Task IDs follow `T-NNN` pattern for unambiguous cross-referencing
- Status values: `pending` | `in_progress` | `done` | `blocked` | `cancelled`; `Active` never holds `done` or `cancelled`
- Gap classes in `gaps.md`: `⚪ Design` | `❌ Not Yet Documented` | `🟡 Partial` | `🟢 Done`
- Priority: `critical` | `high` | `medium` | `low`

## Rules

Agent rules live in [`.agents/`](../.agents/README.md); the changelog rule is in [`rules/git.md`](../.agents/rules/git.md).
