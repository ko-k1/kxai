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

- **ID**: I-056
- **Status**: approved (by the user 2026-11-27, "approve")
- **Outcome**: koteli keeps parallel work consistent at the level of definitions and routes chat turns deterministically: running tasks hold **semantic locks** on the definitions they change, and the scheduler holds back a task whose definitions a running task holds (two tasks on different functions of one file run together; two on one function wait); each attempt names the world version it read and is **rebased** onto the version it lands on, with the versions shown; a declared **consistency level** (`strong`, `causal`, `eventual`) chooses how a moved file is treated at commit; and a deterministic **interaction router** decides, from what a chat message names, whether the turn answers or delegates, with the reason shown. Each part narrow and single-process, seen live ([consistency model](../docs/core/consistency-model.md), [semantic consistency](../docs/semantic/semantic-consistency.md), [interaction routing](../docs/semantic/interaction-routing.md)).
- **Why now**: the user took every Design row into alpha scope on 2026-11-26 and listed this area after the Semantic World core, whose entities and world versions it builds on (I-055).
- **Source gaps**: Consistency Model (semantic locking; MVCC semantics with rebase; consistency levels), Scheduler (semantic conflict detection), Semantic World (interaction routing); owning pages: [consistency model](../docs/core/consistency-model.md), [scheduler](../docs/core/scheduler.md), [semantic consistency](../docs/semantic/semantic-consistency.md), [interaction routing](../docs/semantic/interaction-routing.md).
- **Scope**:
  - S1 (design, no code): what a semantic lock covers (a task's target definitions, or their dependents too), when it is taken and released, and what the scheduler does with a held one; what an attempt's base world version is and what a rebase records; the three consistency levels and where one is declared (agent profile, task, project); the router's inputs, rules, and outcomes, and whether it advises or decides; persisted, config, and wire changes listed for the user (ask first).
  - S2: semantic locks and the scheduler's conflict detection over them, seen live (two tasks on different functions of one file run together; two on one function run one after the other).
  - S3: MVCC with rebase: each attempt's base world version, the versions a rebase crossed, shown in `task status` and recorded as evidence, seen live.
  - S4: consistency levels at commit, seen live (`strong` refuses any moved file, `causal` the entity check of I-055 S4, `eventual` the text merge alone).
  - S5: the deterministic interaction router, seen live deciding a delegation and an answer with its reason.
- **Non-goals**: distributed consistency; deadlock detection (in the Scheduler + domains Initiative, which follows, over these locks); model-scored routing.
- **Decisions to make**: S1's choices; config keys and persisted fields (ask first); client surfaces.
- **First Vertical Slice**: S1's design.
- **Dependencies**: I-055 (entities, world versions, the entity check).
- **Verification**: live checks with the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after each slice.
- **Exit criteria**: S2 to S5 seen live; the five rows at least Partial with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design answers locks, scheduler conflicts, rebase versions, consistency levels, and the router, with persisted, config, and wire changes listed; the user decides; docs checks pass. | T-257 | done |
| S2 | Tasks on different definitions of one file run together; on one definition, one after the other, seen live. | to create | pending |
| S3 | An attempt's base and landing world versions, and the rebase between them, shown and recorded, seen live. | to create | pending |
| S4 | The three consistency levels decide a moved file's commit, seen live. | to create | pending |
| S5 | A deterministic router decides a chat turn's delegation with its reason, seen live. | to create | pending |

Next areas (alpha scope, 2026-11-26), one Initiative each after I-056: Scheduler + domains (with deadlock detection over I-056's locks); Security + distributed.

## Last closed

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
