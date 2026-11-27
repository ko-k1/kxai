---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-059
- **Status**: approved (by the user 2026-11-27, "approve")
- **Outcome**: koteli daemons can work as **peers** and its runtime keeps what it is sent: two daemons (on one machine or across the I-047 remote link) **pair as peers** and one can ask another to run a coding task on the other's project and read its outcome, each request carrying the asking node's identity (I-058) and verified by public-key signature; the event journal becomes a **log store** a peer can read from a cursor, so a peer's work is visible to the node that asked for it; a worker's context gains a **log-driven** block of the recent events about its files (commits, refusals, failures) beside the project memory; and **inputs are durable**: a client's request carries an idempotency key the daemon deduplicates across reconnects and restarts, agents' mailboxes survive a restart, and a long tool call can be dispatched asynchronously and its result picked up on the next turn. Each part narrow, seen live ([MCP architecture](../docs/mcp/architecture.md), [execution runtime](../docs/core/execution-runtime.md), ADR-0014).
- **Why now**: the user took every Design row into alpha scope on 2026-11-26; this is the last area (the distributed half of Security + distributed), after I-058's node identity.
- **Source gaps**: MCP / Distributed Protocol (A2A peer connections; Log Store (distributed); Log-driven context assembly), Durable Execution Runtime (input messages, deduplication, async tool dispatch, mailboxes, distributed runtime); owning pages: [MCP architecture](../docs/mcp/architecture.md), [execution runtime](../docs/core/execution-runtime.md), [ADR-0014](../docs/adr/0014-durable-execution-runtime.md).
- **Scope**:
  - S1 (design, no code): what pairing two daemons is (reusing I-047's TLS listener and client tokens, or a peer listener), what a peer may ask (run a task on its project, read its status and events) and what it may not; public-key signatures for cross-node grants (a dependency such as `ed25519-dalek`, asked first); the journal as a log store a peer reads from a cursor; which events feed a worker's log-driven context and its bound; the idempotency key (where it is carried, how long kept), persisted mailboxes, and the async tool dispatch shape; persisted, config, wire, and dependency changes listed for the user (ask first).
  - S2: peers: pairing two local daemons and delegating a task from one to the other, seen live (the asking daemon shows the peer's task and its outcome; an unpaired or forged request is refused).
  - S3: the log store and log-driven context, seen live (a peer reads the other's events from a cursor; a worker's context carries recent events about its files).
  - S4 (split 2026-11-27 into S4a idempotency keys, S4b persisted steering, S4c `check_change` without waiting): durable inputs: idempotency keys, persisted mailboxes, and async tool dispatch, seen live (a request resent after a dropped connection or a restart runs once; a steering message sent before a restart reaches the worker after it).
- **Non-goals**: clusters of more than two nodes, consensus, leader election, sharding a project across nodes, cross-node scheduling.
- **Decisions to make**: S1's choices; the signature dependency (ask first); persisted and wire changes.
- **First Vertical Slice**: S1's design.
- **Dependencies**: I-058 (node identity, signed grants), I-047 (remote daemon link), the durable journal.
- **Verification**: live checks with two scratch daemons and the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 to S4 seen live; the four rows at least Partial with the user's agreement; then the alpha scope's Design rows are all built in part.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design answers pairing, what a peer may ask, cross-node signatures, the log store, log-driven context, and durable inputs, with dependency, persisted, config, and wire changes listed; the user decides; docs checks pass. | T-269 | done |
| S2 | One daemon delegates a task to a paired peer and shows its outcome; an unpaired or forged request is refused, seen live. | T-270 | done |
| S3 | A peer reads the other's events from a cursor; a worker's context carries recent events about its files, seen live. | T-271 | done |
| S4a | A resent request runs once across a reconnect and a restart, seen live. | T-272 | done |
| S4b | A steering message sent before a restart reaches the resumed worker, seen live. | to create | pending |
| S4c | A worker runs `check_change` without waiting and gets its result on a later turn, seen live. | to create | pending |

## Last closed

I-058 (node identity, signed capability grants, and a Firecracker sandbox)
closed 2026-11-27 on its exit criteria, its four rows Partial as the alpha
scope asks: the design (S1, T-266); a node identity and node-signed grants
checked before every write, carried to host-run checks as `KOTELI_GRANT`,
with `koteli-cli grant check` (S2, T-267); the Firecracker runner and its
start-up refusal (S3, T-268). Still UNVERIFIED: a real microVM run (the host
has no KVM), grants inside the OCI sandbox.

I-057 (scheduler domains, priority scoring, and deadlock detection) closed
2026-11-27 on its exit criteria, its three rows Partial as the alpha scope
asks: the design, documenting the two Not Yet Documented rows (S1, T-262);
domain limits (S2, T-263); the priority score with its parts in `task status`
(S3, T-264); the wait-for graph, `koteli-cli task waits`, and the deadlock
guard (S4, T-265). Still UNVERIFIED: the guard live (no cycle can form).

I-056 (definition-level consistency and interaction routing) closed
2026-11-27 on its exit criteria, its five rows Partial as the alpha scope
asks: the designs (S1, T-257); definition locks and the scheduler's conflict
rule (S2, T-258); attempts' world versions and the versions a rebase crossed
(S3, T-259); `[consistency] level` with a profile override (S4, T-260); a
deterministic router advising or constraining chat turns (S5, T-261; `decide`
withholds writing tools instead of delegating without a model call). Still
UNVERIFIED: real models under the router's note and `decide`.

I-055 (Semantic World core) closed 2026-11-27 on its exit criteria, its six
rows Partial as the alpha scope asks: the design (S1, T-252); a world version
per commit with file and Rust-symbol entities and their blocks, `koteli-cli
world` (S2, T-253); evidence from checks, reviews, and commits and four
causal edge kinds (S3, T-254); a commit refused when a touched definition
changed under it (S4, T-255, by comparing three versions of the moved file);
memory items linked to definitions and retrieved by the definitions a task
uses (S5, T-256). Still UNVERIFIED: real models with the commit check and
entity memory; the cost of entity hashing on a large crate.

I-054 (project memory) closed 2026-11-26 on its exit criteria: the design
(S1, T-248); failures, merged decisions, and unknowns recorded from each
finished task into `memory.jsonl`, listed with staleness by `koteli-cli
memory list` (S2, T-249); workers given the live items on their files and
their dependents, and a failed `cargo test` naming its test (S3, T-250); a
merged decision superseding earlier items whose files it covers, sub-tasks
recording no decision of their own, and trimming that drops stale items
before the oldest (S4, T-251). Partial: the project memory row (no
dependencies of targets searched, chat turns do not read it). Still
UNVERIFIED: whether a real model avoids a remembered failure.

## Overrides in force

None.
