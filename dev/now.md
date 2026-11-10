---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-10
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-010
- **Status**: approved (2026-11-11), with both recommended decisions: a `listener="tcp|http"` label on the existing connection metrics, and a connection leaves the waiting set on its first request that passes the token or cookie check
- **Outcome**: a flood of idle local HTTP connections to `kotelid`'s loopback listener (`:42138`) can no longer exhaust the daemon's descriptors or memory: the HTTP listener bounds the connections that have not yet made an authenticated request, as the TCP listener already does, and the dashboard, `koteli dashboard` links, and SSE streams keep working through the flood.
- **Why now**: no Design or Not Yet Documented gap is actionable (I-008's skipped candidates still hold; rechecked 2026-11-11), so the next class is Partial. Of the Partial runners-up, the HTTP connection bound is the only one with an accepted design (the [daemon throttling design](../docs/core/security-model.md#daemon-throttling-design), decision 1: "HTTP in a later slice", gated on measuring TCP, which I-005 S2 did). It closes a resource-exhaustion gap on a listener that today has no bound at all (`axum::serve` in `apps/kotelid/src/http.rs`). The other runners-up are weaker: outside edits need a file watcher, which is a new production dependency, and merge conflict resolution has no design.
- **Source gaps**: [Rate limiting](gaps.md#daemon-kotelid) ("Missing: the same bound on HTTP connections"); owning page [security model, daemon throttling](../docs/core/security-model.md#daemon-throttling), whose limits list HTTP as unbounded.
- **Scope**: S1 measures the design's open unknown (whether hyper closes an idle HTTP connection that never sends a request, and after how long) with the same flood script as I-005, under `ulimit -n 256`, and records it in the design. S2 accepts connections in `serve_http_with` through a bounded set of at most 64 connections that have not made an authenticated request yet, closing the oldest at the cap, with the existing metrics counting them by listener; the security model, the gaps row, and CHANGELOG.
- **Non-goals**: a config key; capping authenticated connections or SSE streams; a per-connection request rate; a new error code; the TCP bound; audit records for evictions (decision 3).
- **Decisions to make**: (1) how the metrics separate the listeners: a `listener="tcp|http"` label on the two existing metrics (recommended, additive), or two new metric names; (2) what counts as "authenticated" on HTTP, where every request carries its own token: a connection leaves the waiting set on its first request that passes the bearer-token or session-cookie check (recommended).
- **First Vertical Slice**: S2, the bound itself, after S1's measurement.
- **Dependencies**: none; no new production dependency (tokio and hyper are already in the tree).
- **Verification**: the flood held against the HTTP port, before and after, under `ulimit -n 256`: `curl` to `/api/status` with the token and `koteli-cli status` answer throughout, the daemon's descriptor count stays bounded, and nothing logs `Too many open files`; a focused test that an authenticated connection is never evicted; the full gate.
- **Feedback checkpoint**: after S2, you open the dashboard during a flood and say whether it works, and whether 64 suits your setup.
- **Exit criteria**: S2 verified live under the flood, the security model and gaps row updated, feedback recorded.
- **Skipped candidates**: as recorded for I-008 (spawn conditions need your call on using complexity, and the gaps row's "no complexity scoring" is out of date since I-002; ordered plan steps wait on evidence; semantic conflict detection, semantic locking, deadlock detection, the semantic-world family, Domain Lead and Reviewer/Planner/Tester agents, OpenTelemetry, microVM, signed grants, MCP nodes, A2A, the distributed log store, log-driven context, mailboxes and ADR-0014's later phases, domain resource limits, complex priority scoring). Partial runners-up: outside edits (a file watcher, a new dependency) and merge conflict resolution (no design).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The design's Unknowns record whether and when the HTTP listener closes a connection that never sends a request, measured with the I-005 flood under `ulimit -n 256`, with the daemon's descriptor count and `status` latency. | T-096 | in_progress |
| S2 | Under the same flood against `:42138`, an authenticated `GET /api/status` and the dashboard keep answering, the daemon holds a bounded number of descriptors, and `GET /metrics` counts the HTTP evictions. | to create | pending |

## Deferred

- A config key for the bounds, a cap on authenticated connections, and a per-connection request rate, in the [Rate limiting](gaps.md#daemon-kotelid) row.

## Last closed

I-009 (chat undo pins) closed 2026-11-10 on its exit criteria. S1 (T-095,
a daemon chat undo, `chat_agent.undo`, commits through the same snapshot
pins as a chat turn, so running task workers keep reading what it reverted
until their next model turn and get `TaskStaleByChat` naming the
conversation; no schema change, user decision) verified live: the journal
showed the undo's `TaskStaleByChat` and `get_task` its `chat_stale`; the
mid-turn pinned read is unit-tested, and the TUI's `/undo` and the
`koteli-cli task status` text were not run live. Feedback 2026-11-10: the
user said the notice says enough without marking an undo. Deferred: edits
outside the daemon (a file watcher), pins across a whole attempt, rebase,
and TUI/GUI task-detail rows for chat stale reads, in the
[Consistency Model](gaps.md#consistency-model-aspirational-docscoreconsistency-modelmd)
snapshot-isolation row.

## Overrides in force

None
