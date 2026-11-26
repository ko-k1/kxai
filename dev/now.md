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

- **ID**: I-055
- **Status**: approved (by the user 2026-11-26, "approve")
- **Outcome**: koteli keeps one versioned **Semantic World** of a project for the runtime to act on: a world version that advances with each commit and task outcome; the code graph's symbols as typed entities and semantic blocks with stable ids; a persisted evidence store (checks, review findings, commits) linked to the entities and files it is about; typed causal edges between events (caused-by, verified-by, superseded-by); and a commit that refuses a change planned against an older world version when the entities it touches moved on (a cognitive transaction as a version check). Workers, reports, and `koteli-cli` read it; each part narrow and single-process, seen live ([Semantic World](../docs/semantic/semantic-world.md), ADR-0010).
- **Why now**: the user took every Design and Not Yet Documented row into alpha scope on 2026-11-26 and chose this area first: semantic locking, conflict detection, causal context, and memory beyond the project memory all build on its entities, versions, and evidence.
- **Source gaps**: Semantic World (world state and versions; semantic blocks and entities; cognitive state and transactions; evidence graph and verification; causal graph) and Memory (semantic memory beyond the project memory); owning pages: [semantic world](../docs/semantic/semantic-world.md), [world state](../docs/semantic/world-state.md), [entity model](../docs/semantic/entity-model.md), [semantic block](../docs/semantic/semantic-block.md), [evidence graph](../docs/semantic/evidence-graph.md), [causal graph](../docs/semantic/causal-graph.md), [cognitive transaction](../docs/semantic/cognitive-transaction.md), [semantic memory](../docs/semantic/semantic-memory.md).
- **Scope**:
  - S1 (design, no code): the narrow first build of each row: what a world version counts and where it lives; which code-graph symbols become entities and blocks, their ids and lifetimes; the evidence record and its links; the causal edge kinds and who writes them; the commit-time version check; what reads each; persisted formats and any wire or CLI surface listed for the user (ask first).
  - S2: world versions and entities (symbols with stable ids, a version that advances on commit), readable through `koteli-cli`, seen live.
  - S3: the evidence store and typed causal edges, written by the runtime from checks, reviews, commits, and supersession, seen live.
  - S4: the commit-time version check over touched entities (a cognitive transaction), seen live refusing a stale plan and passing a fresh one.
  - S5: memory beyond the project memory: items linked to entities and evidence, retrieved by entity, seen live.
- **Non-goals**: distributed world state; embeddings or model-scored relevance; non-Rust entities beyond files; the semantic agent.
- **Decisions to make**: S1's choices; persisted formats (ask first); client surfaces.
- **First Vertical Slice**: S1's design.
- **Dependencies**: none (builds on the code graph and the project memory).
- **Verification**: live checks with the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 to S5 seen live; the six rows at least Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design answers versions, entities and blocks, evidence, causal edges, the commit check, and memory links, with persisted and wire changes listed; the user decides; docs checks pass. | T-252 | done |
| S2 | World versions and entities readable through the CLI, seen live advancing on a commit. | to create | pending |
| S3 | Evidence and causal edges recorded by the runtime and readable, seen live. | to create | pending |
| S4 | A commit planned against a stale world version over touched entities is refused, a fresh one passes, seen live. | to create | pending |
| S5 | Memory items linked to entities and evidence reach workers by entity, seen live. | to create | pending |

Next areas (alpha scope, 2026-11-26), one Initiative each after I-055: Consistency + interaction routing; Scheduler + domains; Security + distributed.

## Last closed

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
