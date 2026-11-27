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

- **ID**: I-057
- **Status**: approved (by the user 2026-11-27)
- **Outcome**: koteli's scheduler knows **domains** and uses more than a fixed priority: each task belongs to a domain (by default the area its targets lie in, the same areas the Domain Lead groups by, I-052 S4) and a domain may cap how many of its tasks run at once (a **domain resource limit**); queued tasks are ordered by a **priority score** from inputs the system has (how long a task has waited, how deep it is in its family, whether others wait on it, its risk, its deadline when one is set) instead of the constant 100 every agent-made task carries; and the scheduler **detects deadlock**: a cycle of tasks waiting on each other's definition locks (I-056) is found and broken by failing the youngest with the cycle named. Each part narrow and single-process, seen live ([scheduler](../docs/core/scheduler.md)).
- **Why now**: the user took every Design and Not Yet Documented row into alpha scope on 2026-11-26; this area follows I-056, whose definition locks make waits that can cycle.
- **Source gaps**: Scheduler (domain resource limits, Not Yet Documented; complex priority scoring, Not Yet Documented; deadlock detection, Design); owning page: [scheduler](../docs/core/scheduler.md).
- **Scope**:
  - S1 (design, no code): what a domain is and how a task gets one; where limits are declared and what a full domain does to a queued task; the score's inputs, weights, and bounds, and how it stays explainable; what a wait-for edge is (locks, write overlap, dependencies) and how a cycle is broken; persisted, config, and wire changes listed for the user (ask first). Documents the two Not Yet Documented rows.
  - S2: domains and their limits, seen live (two tasks of one capped domain run one after the other while another domain's task runs beside them).
  - S3: the priority score, shown in `task status` with its parts, seen live ordering a queue differently from arrival.
  - S4: deadlock detection, seen live (a constructed cycle is found, named, and broken; the survivor completes).
- **Non-goals**: distributed scheduling, preemption of running tasks, user-set priorities beyond what agents and config give.
- **Decisions to make**: S1's choices; config keys (ask first); client surfaces.
- **First Vertical Slice**: S1's design.
- **Dependencies**: I-056 (definition locks), I-052 S4 (areas).
- **Verification**: live checks with the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 to S4 seen live; the three rows at least Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design answers domains, limits, the score, and deadlock (wait-for edges, breaking a cycle), with config and wire changes listed; the user decides; docs checks pass. | T-262 | done |
| S2 | A capped domain's tasks run one after the other while another domain's run beside them, seen live. | to create | pending |
| S3 | Queued tasks run in score order, the score's parts shown, seen live. | to create | pending |
| S4 | A wait cycle is detected, named, and broken, seen live. | to create | pending |

Next area (alpha scope, 2026-11-26) after I-057: Security + distributed.

## Last closed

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
