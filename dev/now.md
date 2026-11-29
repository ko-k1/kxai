---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-29
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-081
- **Status**: approved (by the user 2026-11-29, "Approve I-081")
- **Outcome**: **evidence from every change, not only tasks**: a chat turn's commit and an edit observed outside koteli leave evidence as a finished task does: what changed (a commit item about the definitions the version changed), the checks the chat turn ran on it when it ran any (its `bash` runs of a project's test or build command, or `[[command_tool]]` checks, as S1 decides), and, for an outside edit, that nothing koteli ran checked it. The Semantic World section a worker or reviewer reads, `world why`, and project memory then see those changes with what is known of them instead of `UNKNOWN`. Seen live with the stub: a chat turn edits a definition and runs a check, and a worker on a dependent file is told the definition changed in that chat turn, checked or not.
- **Why now**: every row is Partial and only the user's 2026-11-28 groups are in scope; Evidence graph and verification is in "Semantic World depth". It enables several capabilities: the Semantic World section stops reading `UNKNOWN` for definitions chat turns or outside edits changed (I-060 S3), `world why` shows how a chat or outside change was checked (I-079; a chat turn as a maker is still unverified live), and memory can remember chat-turn outcomes as it does tasks' (I-054). Ranked over: `STALE` for sources other than evidence (the runner-up: one row, its sources mostly already filtered or dated), `spawn_subtask` without waiting and counting a running attempt's spend (each enables one), memory retrieval beyond one hop (a refinement of a working row).
- **Source gaps**: Semantic World (Evidence graph and verification); owning page: [evidence graph](../docs/semantic/evidence-graph.md); related: [verification model](../docs/semantic/verification-model.md), [conversational agent](../docs/agents/conversational-agent.md), [semantic world](../docs/semantic/semantic-world.md).
- **Scope**:
  - S1 (design, no code): which sources leave evidence (chat-turn commits, chat-turn checks, observed outside edits, human approvals), what each item says and is about, its provenance and how far it can be trusted (a chat turn's own `bash` output is the model's choice of command), which commands count as checks, how the Semantic World section, `world why`, and memory read them, and what an older daemon reads; fix the evidence page's outdated Status line (I-070 built claims and adversarial verification).
  - S2: chat-turn commits and observed outside edits recorded as evidence, read by the Semantic World section and `world why`; seen live.
  - S3: the checks a chat turn ran recorded against what it committed, and memory from chat-turn outcomes as S1 decides; seen live.
- **Non-goals**: new validation of chat turns (a chat commit stays as it is); evidence from peers; evidence a model asserts without a check.
- **Decisions to make**: none; S1's were accepted 2026-11-29 (C1, F1, no memory from chat turns).
- **First Vertical Slice**: S1.
- **Dependencies**: I-055 (evidence store, world versions), I-060 S3 (the Semantic World section), I-061 (chat and outside changes advance the world), I-079 (`world why`), I-054 (memory).
- **Verification**: unit tests seen failing first; a live check with the stub per build slice; the gate.
- **Feedback checkpoint**: after S1.
- **Exit criteria**: S3 seen live; the Evidence graph row's "Missing" names only what the user agrees remains.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A design decides which sources leave evidence, what it says, and how far it is trusted; the user decides. | T-333 | done |
| S2 | After a chat turn changes `helper`, `world entity` lists a commit item from that chat turn and a worker's Semantic World section shows it instead of `UNKNOWN`, seen live. | to create | pending |
| S3 | A chat turn's run of the project's validation command after it changed `helper` is kept as a check about it, read by `world why` and the Semantic World section, and a run its later edits made out of date is not, seen live. | to create | pending |

## Last closed

I-080 (renamed and moved definitions keep their history) closed 2026-11-29
on its exit criteria: the design (S1, T-330); renames and moves detected as
a block equal but for its name, recorded as `renamed_to`, and followed by
`world entity` and `world why` (S2, T-331); open assumptions and project
memory following a rename (S3, T-332), each seen live. The user agreed the
Semantic blocks row's Missing list. Measured: 2 of 47 `.rs` file renames in
this repository's history were byte-identical. Still UNVERIFIED by a unit
test: the factory's memory expansion (seen live). Noted: a change whose
worker ended before a rename is refused once and follows it on the retry.

I-079 (causal queries, with interruption as a cause) closed 2026-11-29 on
its exit criteria: the design (S1, T-327); `koteli-cli world why`, a typed
and bounded walk back through versions, makers, evidence, retries, and
invalidated assumptions (S2, T-328; 13 ms at the 10,000 edges kept); a
human's steers kept with the attempt as `interrupted_by` causes, and the
chat agent's read-only `world_why` (S3, T-329), each seen live. The user
agreed the Causal graph row's Missing list. Still UNVERIFIED: a chat turn as
a version's maker, live; a real model choosing `world_why`. Not kept: which
chat session sent a steer.

I-078 (a root of the agent hierarchy that hands work down semantically)
closed 2026-11-29 on its exit criteria: the design, the root as the
delegation's top-level task (S1, T-324); a child handed the parent's words,
the gateway's unknowns, and a parent worker's open assumptions (S2, T-325);
a staged step's assumptions rolled up to the ancestor that commits, refused
when a sibling's staged change rewrote one (S3, T-326), each seen live. The
user agreed the Root Coordinator row's Missing list. Still UNVERIFIED: a
real model's use of the handed unknowns; the cost of a refused ancestor
when its retry splits again (the live retry ran on one worker). Noted:
`koteli-cli world entity` does not list an `invalidated_by` edge that ends
at a task.

I-077 (a task's assumptions, kept and revalidated) closed 2026-11-29 on its
exit criteria: the design (S1, T-321); `assume` / `withdraw`, kept with each
attempt and listed by `task status` (S2, T-322); invalidation by a commit or
an outside edit, the notice, the `invalidated_by` edge, and the soft
`assumptions` commit check, seen live (S3, T-323). The user agreed the
Cognitive state row's Missing list. Still UNVERIFIED: a chat turn's commit
invalidating an assumption live, and a real model's answer to the notice.

I-076 (the public-API and coverage-gap factors for non-Rust targets) closed
2026-11-29 on its exit criteria: the design (S1, T-319) and the build seen
live (S2, T-320); the Complexity scoring row is Done.

I-075 (re-routing a stalled attempt) closed 2026-11-29 on its exit criteria:
the design (S1, T-317) and the build seen live (S2, T-318). Refined with the
user during S2: with no stronger tier, a stall is only logged and the
attempt runs on (the benchmark's 13-read scenario still merges).

I-074 (interaction scopes and interruption) closed 2026-11-29 on its exit
criteria: the design (S1, T-313); pause, resume, and redirect from chat (S2,
T-314); scopes, with ephemeral turns kept out of later requests and
compaction (S3, T-315). Found in S3's live check and fixed
(T-316): the router matched definition names however short or common.

I-073 (domain spend limits and named domains) closed 2026-11-29 on its exit
criteria: the design (S1, T-310); `[scheduler.spend]` refuses delegations to
a spent domain (S2, T-311); `[scheduler.named_domains]` by path prefix, the
longest winning (S3, T-312). Still missing in its row: counting a running
attempt before it ends.

I-072 (tools without waiting, steering across a restart) closed 2026-11-28
on its exit criteria: the design (S1, T-306); `ask_human {"wait": false}`
(S2, T-307); interrupt and take-control kept across a restart, and the note
for a question the restart lost (S3, T-308). Still missing in its row:
`spawn_subtask` without waiting (decision 3), a distributed runtime. Found in
S3's live check and fixed (T-309): a graceful daemon stop removed the
snapshots resuming at start reads, so its tasks were not resumed.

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

None
