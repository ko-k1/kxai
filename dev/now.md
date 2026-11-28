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

- **ID**: I-072
- **Status**: approved (by the user 2026-11-28, "Approve")
- **Outcome**: **tools without waiting, and steering that survives a restart**: a worker's `ask_human` can be sent without waiting (the worker keeps working, and the answer joins a later turn, as `check_change {"wait": false}` does since I-059 S4c), and the steering state a human set on a worker (paused or under the human's control, a pending approve or deny) is kept with the task and holds after a daemon restart, as asks do since I-059 S4b. Each part seen live with a scratch daemon and the stub ([execution runtime](../docs/core/execution-runtime.md), [worker agent](../docs/agents/worker-agent.md)).
- **Why now**: chosen by the user 2026-11-28 (group C of the 14 uncovered Partial rows, recommended first); the "Input messages, deduplication, async tool dispatch, mailboxes, distributed runtime" row lists "other tools without waiting, other steering actions across a restart" as missing.
- **Source gaps**: Durable Execution Runtime (that row); owning page: [execution runtime](../docs/core/execution-runtime.md).
- **Scope**:
  - S1 (design, no code): which tools may run without waiting (`ask_human`; `spawn_subtask`, if its wait can be split from the coordinator's), how a pending answer reaches the worker and what happens if the attempt ends first; which steering states are kept (control mode, pending approvals), where (the task checkpoint, a persisted change), and how a restarted worker resumes under them.
  - S2: `ask_human` without waiting, seen live.
  - S3: steering state across a restart, seen live.
- **Non-goals**: a distributed runtime (the row's third missing part, left for a later Initiative with the distributed rows), new tools.
- **Decisions to make**: S1's choices; persisted changes (checkpoint fields; ask first).
- **First Vertical Slice**: S1.
- **Dependencies**: I-059 S4b (mailboxes kept with the checkpoint), S4c (background `check_change`), I-041 (asking the delegating human).
- **Verification**: unit tests seen failing first; live checks restarting a scratch daemon; the gate.
- **Feedback checkpoint**: after S1.
- **Exit criteria**: S2 and S3 seen live; the row's "Missing" loses its first two parts.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design decides the tools, the steering states kept, and how a restarted worker resumes; the user decides. | to create | pending |
| S2 | A worker sends `ask_human` without waiting, keeps editing, and reads the answer on a later turn, seen live. | to create | pending |
| S3 | A paused worker stays paused across a daemon restart, seen live. | to create | pending |

## Last closed

I-071 (release readiness) closed 2026-11-28 on its exit criteria: a
readiness checklist in the release runbook and an audit (S1, T-303); the
docs drift fixed and the whole-row deferrals rewritten as missing-parts
deferrals (S2, T-304); changelog highlights for I-054 to I-070 (S3, T-305).
Deferred by the user: Linux binaries in the release workflow (S4), to the
polish phase, decided with the Windows and GUI binaries. Open for a later
decision: the 14 Partial rows whose missing parts no deferral covers (T-303).

I-070 (claims and adversarial verification) closed 2026-11-28 on its exit
criteria: the design (S1, T-300); a claim per criterion in each report and
kept as evidence (S2, T-301); the falsifier, seen live refuting a criterion
and the attempt retrying (S3, T-302). Deferred: a `falsifier` profile on
its own model (needs a persisted change to record two model calls per check).

I-069 (semantic compaction) closed 2026-11-28 on its exit criteria: the
design (S1, T-297); every chat turn starts with the conversation's ledger,
derived from task records and the world, so compaction cannot lose it (S2,
T-298); the compactor is told outcomes are in the ledger (S3, T-299).

I-068 (recent events for reviewers) closed 2026-11-28 on its exit criteria:
the reviewer's compiled history carries the changed files' recent events
after their memory and world facts (S1, T-296).

I-067 (rough edges) closed 2026-11-28 on its exit criteria: the journal
lock a fork briefly holds is retried in-process, which explained the
gate's restart-test flake (S1, T-293); `chat --resume` sends what is typed
while a turn runs, so it injects into the turn's task (S2, T-294); the
conflict wording is neutral, and the running-task lookup has a unit test
(S3, T-295).

I-066 (routing without a model call) closed 2026-11-28 on its exit
criteria: under `decide` a `new_task` turn delegates through a routed
backend with no chat model call, and a refused delegation is said to the
user (S1, T-292).

I-065 (the policy gateway's compiled context) closed 2026-11-28 on its
exit criteria: the gateway's question carries its targets' compiled
memory, world facts, and recent events (S1, T-291), so every model koteli
asks gets a compiled projection. (The coordinator itself calls no model.)

I-064 (peers across machines) closed 2026-11-28 on its exit criteria: peers
on other machines over the TLS listener with a pinned fingerprint, a
non-loopback peer without one refused (S1, T-289); `peer events --follow`
(S2, T-290). Noted: a plain `peer events` page stops after 200 matching
records, so following from its cursor first catches up on older history.

I-063 (task injection) closed 2026-11-28 on its exit criteria: the design
(S1, T-286); a message sent while a turn waits on a task it delegated
joining that task as a steering ask, with `joined_task` and a notice (S2,
T-287); its edge cases seen live with no change needed — a question
refused, an ended task routed as a new turn, a coordinated task's child
step chosen over the coordinator, several running and none named refused
(S3, T-288). Still UNVERIFIED by a unit test: the runtime's lookup of a
conversation's running tasks; `chat --resume` cannot itself inject.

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
