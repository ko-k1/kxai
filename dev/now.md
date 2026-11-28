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

- **ID**: I-063
- **Status**: approved (by the user 2026-11-28, "Approve")
- **Outcome**: **task injection**: when a chat message asks to change files a task is already running on ("also handle the empty case in `add`" while a task changes `src/lib.rs`), the router classes it as an injection into that task instead of a new, conflicting task, and the message reaches the running task — as a steering ask to its worker (kept across a restart, I-059 S4b) or as a dependent task that runs after it, as the design decides — and the conversation says which task it joined; a question about those files still answers without interrupting the task. Each part narrow, seen live ([interaction routing](../docs/semantic/interaction-routing.md)).
- **Why now**: the most common thing a user does while a task runs is correct or extend it, and today that message becomes a second task on the same files that waits on or conflicts with the first; the router (I-056 S5) already knows which files a message names and the steering mailbox (I-059 S4b) already reaches a running worker durably, so the gap is the routing decision. It grows the Interaction routing row (task injection, interruption) with direct user value.
- **Source gaps**: Semantic World (Interaction routing); owning page: [interaction routing](../docs/semantic/interaction-routing.md).
- **Scope**:
  - S1 (design, no code): when a turn is an injection (files overlap a running task's targets; a change verb; which task when several), what it becomes (a steering ask, a dependent task, or the user's choice), what the chat agent and the user see, and what happens when the task ended meanwhile; config keys if any.
  - S2: a change request naming a running task's files reaches that task as decided, and the conversation names the task, seen live.
  - S3: the cases around it: a question about those files does not interrupt the task; the task having ended routes as a new task; several running tasks pick the one the design names, seen live.
- **Non-goals**: rewriting a running task's plan, merging two tasks, cross-conversation injection.
- **Decisions to make**: S1's choices; config keys (ask first).
- **First Vertical Slice**: S1's design, then S2.
- **Dependencies**: I-056 S5 (the router), I-059 S4b (durable steering), the coding task pipeline.
- **Verification**: live checks with a scratch daemon and the stub model, the gate on every slice.
- **Feedback checkpoint**: after S1, and after S2.
- **Exit criteria**: S2 and S3 seen live; the Interaction routing row's built part grows with the user's agreement.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design decides when a turn is an injection, what it becomes, what is shown, and the ended-task case; the user decides. | to create | pending |
| S2 | A change request naming a running task's files reaches that task, and the conversation names it, seen live. | to create | pending |
| S3 | A question does not interrupt; an ended task routes as new; several running tasks pick as designed, seen live. | to create | pending |

## Last closed

I-062 (the chat agent gets the project's history) closed 2026-11-28 on its
exit criteria: the design (S1, T-283); a chat turn naming files or
definitions given their project memory and Semantic World facts as
compiled, unstored guidance (S2, T-284); and their recent events (S3,
T-285). A delegated task compiles its own (decided in S1). Noted: the
guidance wiring is covered live, the guidance mechanism by its own test.

I-061 (the Semantic World sees every change) closed 2026-11-28 on its exit
criteria: the design (S1, T-279); edits made outside koteli observed at
start and before each attempt, so older evidence reads `STALE` (S2, T-280,
the first `STALE` seen live); a chat turn's conflicting `.rs` write refused
and each block attributed to its task, chat session, or an outside edit
(S3, T-281); task records keeping their commit id for exact `caused_by`
edges (S4, T-282). Noted: the refusal's wording says "this task"; one
gate run hit a journal-lock flake in `a_conversation_survives_a_daemon_restart`.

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
