---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-27
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-060
- **Status**: approved (by the user 2026-11-27, "Approve")
- **Outcome**: a worker's context is **compiled**, not assembled: one Context Compiler builds each attempt's context from the runtime's structured state (task, targets, code map, project memory, recent events, the Semantic World's entities and evidence for the target definitions) under one byte budget with a priority per section, states the world version it was compiled at, and says what it left out: an `Omitted` line per dropped section, `UNKNOWN` where state it should have had is missing, and `STALE` when a source predates the world version. Each part narrow, seen live in a worker's first request ([Context Compiler](../docs/semantic/context-compiler.md), [ADR-0008](../docs/adr/0008-graph-projected-worker-context.md)).
- **Why now**: no Design row is left (I-059); among Partial rows whose rest is not deferred, this enables the most: the code map, the project memory (I-054), the Semantic World's entities and evidence (I-055), and the recent events (I-059 S3) each reach workers as a separate block with its own cap, so their sum is unbudgeted and a dropped block is silent; one compiler bounds and explains all of them, and later projections (the chat agent, reviewers) reuse it.
- **Source gaps**: Semantic World (Context Compiler); owning pages: [Context Compiler](../docs/semantic/context-compiler.md), [Semantic architecture overview](../docs/semantic/overview.md).
- **Scope**:
  - S1 (design, no code): the sections, their order and priority, the byte budget and how it is shared, the header (world version, sources), the `Omitted`/`UNKNOWN`/`STALE` lines, which agents use it first, and what moves out of `assemble_context`; config keys if any.
  - S2: workers' context compiled: the existing blocks (target files, code map, project memory, recent events) go through the compiler under one budget, with the header and an `Omitted` line for what did not fit, seen live in a worker's first request.
  - S3: the Semantic World section: entities of the target definitions with their latest evidence, and `UNKNOWN`/`STALE` lines, seen live.
  - S4: a second consumer: the review or the chat agent's delegation gets a compiled projection, seen live.
- **Non-goals**: semantic compaction of long conversations, ranking by a model, retrieval from embeddings.
- **Decisions to make**: S1's choices; any config key (ask first).
- **First Vertical Slice**: S1's design, then S2.
- **Dependencies**: I-054 (project memory), I-055 (world, entities, evidence), I-059 S3 (recent events), ADR-0008 (the code map).
- **Verification**: unit tests of the budget and the markers; the stub model logging a worker's first request; the gate on every slice.
- **Feedback checkpoint**: after S1, and after S2.
- **Exit criteria**: S2 to S4 seen live; the Context Compiler row's built part grows with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design in the Context Compiler page decides sections, priorities, the budget, the header, the markers, and the first consumers; the user decides. | to create | pending |
| S2 | A worker's first request carries one compiled context with a world-version header and an `Omitted` line when a section did not fit, seen live. | to create | pending |
| S3 | A worker's compiled context lists its target definitions' entities and latest evidence, with `UNKNOWN`/`STALE` where it applies, seen live. | to create | pending |
| S4 | A second consumer (review or chat delegation) gets a compiled projection, seen live. | to create | pending |

## Last closed

I-059 (peer daemons, a log store, and durable inputs) closed 2026-11-27 on
its exit criteria, its four rows Partial as the alpha scope asks, which
leaves no Design row in [`gaps.md`](gaps.md): the design (S1, T-269); two
paired daemons delegating a coding task with Ed25519-signed,
replay-protected requests (S2, T-270); a peer reading its tasks and events,
and the `Recent events` worker block (S3, T-271); idempotency keys (S4a,
T-272), steering asks kept across a restart (S4b, T-273), and
`check_change` without waiting (S4c, T-274). Still UNVERIFIED: peers over
the TLS listener (loopback only), `peer.delegate`'s resend after a dropped
connection.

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
