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

- **ID**: I-054
- **Status**: approved (by the user 2026-11-26, "approve")
- **Outcome**: koteli remembers what it learned about a project across tasks: a durable **project memory** of what the system itself observed (decisions a merged task made, failures and why, unknowns a task could not settle, with the evidence and files each rests on), retrieved by what a new task touches (the same files and their code-graph neighbours, never a model's guess), and given to workers and chat turns as provenance-tagged data; verified knowledge is consolidated, and stale or unverified items keep that status rather than becoming fact ([semantic memory](../docs/semantic/semantic-memory.md), ADR-0010).
- **Why now**: the user brought semantic memory and world back into pre-release scope on 2026-11-24, and it is the last of the four areas left after I-051, I-052, and I-053; a narrow, deterministic first build makes later Semantic World work concrete.
- **Source gaps**: Memory (`MemoryStore` trait, Partial; Semantic memory, Design) and the Context Compiler (Partial); owning pages: [semantic memory](../docs/semantic/semantic-memory.md), [context compiler](../docs/semantic/context-compiler.md), [ADR-0010](../docs/adr/0010-semantic-world-direction.md).
- **Scope**:
  - S1 (design, no code): what a memory item is (kind, statement, evidence references, files, source task, status: verified, unverified, stale, superseded), what writes it (the system from task outcomes, review findings, and failed checks; never free model text as fact), where it lives (a persisted store per project, its format and retention, asked first), how retrieval picks items (the task's targets and their dependents and dependencies, item status, recency), how it enters context (a bounded, provenance-tagged block, like the worker code map), and how it goes stale (a file an item rests on changed). Replaces the superseded `MemoryStore` trait.
  - S2: the store and recording from task outcomes, seen live (a failed attempt's reason recorded, then shown by `koteli-cli` and `GET /api`).
  - S3: retrieval into a worker's context, seen live (a second task on the same file reads the first task's failure and avoids it).
  - S4: staleness and consolidation, seen live (an item goes stale when its file changes; a verified decision is consolidated).
- **Non-goals**: the full Semantic World (world versions, cognitive transactions, causal graph); embeddings or model-scored relevance; cross-project memory.
- **Decisions to make**: the item kinds and statuses; the persisted format and retention (persisted, ask first); whether chat turns read memory too; any client surface (`koteli-cli memory`, TUI/GUI).
- **First Vertical Slice**: S1's design.
- **Dependencies**: none.
- **Verification**: live checks with the stub model (and Kilo's free models where a real model matters), the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 to S4 seen live; the Memory rows Done or Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design (semantic memory page or ADR) answers items, writers, storage, retrieval, context projection, and staleness, with persisted changes listed; the user decides; docs checks pass. | T-248 | done |
| S2 | The store records items from task outcomes, readable through the CLI, seen live. | to create | pending |
| S3 | A worker's context carries the items relevant to its targets, seen live changing a second task's behavior. | to create | pending |
| S4 | Items go stale when their files change, and verified ones are consolidated, seen live. | to create | pending |

## Last closed

I-053 (finish the model router) closed 2026-11-25 on its exit criteria,
with the user agreeing to leave two rows Partial: the design (S1, T-242);
an attempt whose context window fills continues from its checkpoint on the
next larger declared window (S2, T-243); profiles declare `capabilities`
and tasks are routed by the needs read from their files (S3, T-244); spend
drives escalation and stops a retry the budget cannot pay for (S4, T-245);
non-Rust importers count as dependents in the complexity score (S5,
T-246). Rows Done: model tier definitions, cost tracking + escalation,
multi-provider routing. Partial by agreement: task-to-model mapping
(re-routing mid-attempt only on a full window) and complexity scoring
(no non-Rust public-API or coverage-gap factors). Still UNVERIFIED: real
providers' error bodies and prices, `vision` live, and the non-Rust scan's
time on a large repository.

## Overrides in force

None.
