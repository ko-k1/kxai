---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-19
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

I-038 (in-scope Partial rows say what the pre-release still needs) closed
2026-11-19 on its exit criteria. The user approved it ("approve I-038")
after deferring deadlock detection, domain resource limits, and complex
priority scoring past the official release. S1 (T-172, #340) put the
journal's failed appends on `GET /metrics`
(`koteli_journal_failed_appends_total`), seen moving 0 to 2 on a scratch
daemon with a blocked segment; a failed periodic sync stays uncounted, a
stated limit. S2 (T-173, #341) checked the three rows the release scope
left unchecked: Parallel execution and Prometheus/metrics endpoint are
Done, Structural memory was removed as a restatement of the Semantic
Analysis rows. S3 (T-174, #342) recorded the user's choices: Rate limiting
Done, commit events declared-only (Done), resuming from an execution
snapshot deferred. Feedback: none ("close I-038, no feedback"). Deferred:
task lookups without a segment scan (no design), Podman (no host here),
the rows waiting on real-model evidence (S6, a parent's staged work across
its retry) or on a request (audit retention, the denial cap), and the
observability page's Future "Metrics Collection" list, which no row tracks.

## Overrides in force

None
