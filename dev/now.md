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

- **ID**: I-058
- **Status**: approved (by the user 2026-11-27, "approve")
- **Outcome**: koteli's authority is **signed and checkable across processes**, and its strongest sandbox is real: each daemon has a **node identity** (an id and a rank, with a key it keeps under `~/.koteli/`); the capability grants it compiles for an agent (I-019's typed grants) are **signed** by that node and checked before a tool or a sub-process acts on them, so a grant edited, copied to another task, or expired is refused with a reason; and a **Firecracker** sandbox runs a delegated change's checks in a microVM when the host has Firecracker and KVM, refused with the reason otherwise (OCI stays the default). Each part narrow and seen live ([security model](../docs/core/security-model.md), [MCP architecture](../docs/mcp/architecture.md)).
- **Why now**: the user took every Design row into alpha scope on 2026-11-26; Security + distributed is the last area, split here into security and identity (I-058) and the distributed runtime (I-059, next).
- **Source gaps**: Security Model (Sandbox (Firecracker microVM); Signed capability grants), MCP / Distributed Protocol (MCP Node hierarchy (NodeId/Rank); Signed Capability/CapabilityGrant); owning pages: [security model](../docs/core/security-model.md), [MCP architecture](../docs/mcp/architecture.md).
- **Scope**:
  - S1 (design, no code): the node identity (id, rank, key, where kept, how rotated); what a signed grant carries (agent, task, capabilities, expiry, node) and its signature scheme (a new dependency is asked first); where grants are checked; how Firecracker is detected, what image and kernel it boots, and what it runs; persisted, config, wire, and dependency changes listed for the user (ask first).
  - S2: node identity and signed grants, checked at the tool boundary, seen live (a tampered or foreign grant is refused; a valid one works).
  - S3: the Firecracker sandbox for checks, seen live where the host allows it (and the refusal where it does not).
- **Non-goals**: peer daemons, remote nodes, and distributed logs (I-059); a certificate authority; signing models' output.
- **Decisions to make**: S1's choices; the signing dependency and key storage (ask first); config keys; whether Firecracker can be seen live on this host.
- **First Vertical Slice**: S1's design.
- **Dependencies**: I-019 (typed grants), the OCI sandbox (validation in a container).
- **Verification**: live checks with the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 and S3 seen live (S3's microVM run, or its refusal with the reason on a host without KVM, with the user's agreement); the four rows at least Partial.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design answers node identity, signed grants and where they are checked, and the Firecracker sandbox, with dependency, persisted, config, and wire changes listed; the user decides; docs checks pass. | T-266 | done |
| S2 | A node signs each agent's grants; a valid grant acts, a tampered, foreign, or expired one is refused with the reason, seen live. | to create | pending |
| S3 | A delegated change's checks run in a Firecracker microVM where the host allows it, or are refused with the reason, seen live. | to create | pending |

Next (alpha scope, 2026-11-26) after I-058: I-059, the distributed runtime: A2A peer connections, a log store, log-driven context assembly, and durable input messages, deduplication, async tool dispatch, and mailboxes.

## Last closed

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
