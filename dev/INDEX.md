---
title: Dev Index
description: AI-friendly manifest of all tracking files in dev/. Machine-parseable metadata.
last_updated: 2026-10-16
---

# Dev Index

## Files

| File | Purpose | Read first when... |
|------|---------|--------------------|
| tasks.md | Structured task tracker (active + backlog) | you need to know what to work on |
| status.md | Live project snapshot: build state, known gaps, consumer app status | starting a new session after a gap |
| progress.md | Per-component completion tracking by work stream | checking delivery status of a specific component |
| gaps.md | Comprehensive gap analysis: what docs claim vs. what actually exists | you're reading aspirational docs and need reality check |

## Conventions

- Every file uses YAML frontmatter for fast metadata extraction
- Task IDs follow `T-NNN` pattern for unambiguous cross-referencing
- Status values: `pending` | `in_progress` | `done` | `blocked` | `cancelled`
- Priority: `critical` | `high` | `medium` | `low`

## Rules

Agent rules live in [`.agents/`](../.agents/README.md); the changelog rule is in [`rules/git.md`](../.agents/rules/git.md).
