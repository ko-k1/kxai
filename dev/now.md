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

- **ID**: I-061
- **Status**: approved (by the user 2026-11-27, "Approve")
- **Outcome**: the Semantic World sees **every** change to the project, not only task commits: an edit made outside koteli (the user's editor, a `git pull`) is **observed** and advances the world with the definitions it changed, so evidence about the old code reads `STALE` to workers and reviewers; a **chat turn's commit** gets the same entity check a task's does, and the world names who last changed each block; and each task record keeps its **commit id**, so the causal edge from a world version to the task that made it is exact rather than matched by files. Each part narrow, seen live ([Semantic World](../docs/semantic/semantic-world.md), [evidence and causal graph](../docs/semantic/semantic-world.md#what-exists-today)).
- **Why now**: I-060 made the world's facts reach workers and reviewers, so a world that misses changes now misleads them: an outside edit leaves evidence about code that no longer exists unmarked, and `STALE` cannot fire. Among the remaining Partial rows this one fixes four at once (Semantic World versions: observations of outside edits; Cognitive transactions: chat-turn commits; Evidence graph: evidence from sources other than tasks; Causal graph: no commit id on task records), and every later world feature builds on it.
- **Source gaps**: Semantic World (Semantic World, world state, world versions; Cognitive state and cognitive transactions; Evidence graph and verification; Causal graph); owning page: [Semantic World](../docs/semantic/semantic-world.md).
- **Scope**:
  - S1 (design, no code): when outside edits are observed (daemon start, before each attempt's context is compiled, or both), what an observed version records, the evidence an observation and a chat-turn commit leave, the chat-turn entity check's outcome (refuse, or warn), and the task record's commit id; persisted changes listed.
  - S2: outside edits observed: a file changed outside koteli advances the world with its changed definitions, and a worker's Semantic World section marks older evidence `STALE`, seen live.
  - S3: chat-turn commits checked and evidenced: a chat turn writing a definition a task changed meanwhile gets the entity check's verdict, and its commit leaves evidence, seen live.
  - S4: exact causal edges: task records keep the commit id, and `caused_by` uses it, seen live in `world entity`.
- **Non-goals**: watching the filesystem continuously, non-Rust definitions, rename tracking.
- **Decisions to make**: S1's choices; persisted changes (a world version kind, evidence kinds, a task record field); ask first.
- **First Vertical Slice**: S1's design, then S2.
- **Dependencies**: I-055 (world, entities, evidence, causal), I-060 (the world facts workers and reviewers read).
- **Verification**: live checks with a scratch daemon and the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after S2.
- **Exit criteria**: S2 to S4 seen live; the four rows' built parts grow with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design decides when outside edits are observed, what observations and chat-turn commits record, the chat-turn check's outcome, and the commit id; the user decides. | T-279 | done |
| S2 | A file edited outside koteli advances the world, and a worker's Semantic World section marks older evidence `STALE`, seen live. | to create | pending |
| S3 | A chat turn's write of a definition another task changed is refused, and the Semantic World names who last changed each block (task, chat session, or outside koteli), seen live. | to create | pending |
| S4 | `world entity` shows a `caused_by` edge from the task's own commit id, seen live. | to create | pending |

## Last closed

I-060 (a Context Compiler for worker context) closed 2026-11-27 on its
exit criteria: the design (S1, T-275); workers' hints compiled under one
budget from the model's window with a header naming the world version and
what was `Omitted` or `UNKNOWN` (S2, T-276); the Semantic World section
with `STALE`/`UNKNOWN` (S3, T-277); the reviewer's request compiled the
same way (S4, T-278). Still UNVERIFIED live: a `STALE` line, and a list cut
at whole lines.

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
