---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-12-02
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-083
- **Status**: approved (by the user 2026-12-01, "approve", with `Task.model_profile` and both security-boundary changes)
- **Outcome**: **a real model builds a new tool from one sentence**: the user's prompt "create some useful cli for linux terminal qol", in an empty non-git directory, ends with a tool that builds and runs, on LM Studio and on Kilo `nvidia/nemotron-3.5-super-vl:free`, on the model the user picked. Judged by the result, not by whether the system's records agree. Full plan, live evidence, and root causes: [I-083 plan](../.agents/plans/2026-12-01-i083-real-model-greenfield.md).
- **Why now**: the user's request (2026-12-01), an [override](../docs/quality/agent-development-flow.md#overrides): I-082 closed on consistency checks while the user's own prompt failed; live runs found workers on `mock` after a profile pick, new crates split into per-file children that cannot build, targets that drop new files and directories, retries with no budget, and a keyless provider refused.
- **Source gaps**: Adaptive Orchestration (Spawn conditions, Done; reopened where R2 lives), Interaction routing (Partial). Owning pages: [adaptive orchestration](../docs/core/adaptive-orchestration.md), [interaction routing](../docs/semantic/interaction-routing.md), [configuration](../docs/architecture/configuration.md).
- **Scope**: S1 the picked profile runs the delegated work, and a manifest keeps its package together; S2 new paths and directory targets; S3 a whole token budget per attempt; S4 keyless login and the `/v1` URL; S5 cheaper attempts; S6 a fair first try for a new project (the user's choices of 2026-12-02); S7 live run J's findings (the user's "yes", 2026-12-02); S8 checks for a crate below the root (run L, the user's go, 2026-12-02); S9 longer limits for local providers and processes allowed (the user's choices of 2026-12-02 on F31, F32); S10 run Q's findings (the user's choices of 2026-12-03 on F33, F34); S11 run R's findings (the user's "go with the recommendations", 2026-12-03); S12 run S's F39 (the user's "yes", 2026-12-03).
- **Non-goals**: the deferred findings in the plan (memory of failures, world answers, Merged children of a failed parent, `--yes` answering questions, non-Cargo checks, clippy on new projects); assertions on model quality beyond the live outcome runs.
- **First Vertical Slice**: S1.
- **Dependencies**: LM Studio at `192.168.0.200:1234`; the Kilo gateway.
- **Verification**: unit and linked tests, each seen failing first; the gate; live outcome runs of the user's prompt on both models, the produced tool built and run by hand.
- **Exit criteria**: S1–S4 done; the user's prompt yields a tool that builds and runs on both models, or each remaining blocker is named and deferred by the user.
- **Deferred**: see the plan's Out list.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A delegation from a turn on a profile runs its workers on that profile's model (linked, today `mock-backend`); `[td/Cargo.toml, td/src/main.rs]` plans Single and a new crate merges and builds on the stub. | T-352 | done |
| S2 | "create src/stats.rs …" routes with `src/stats.rs` as a target; target `jump` lets a worker write `jump/Cargo.toml`; a refusal names the writable paths. | T-353 | done |
| S3 | Each attempt gets the whole token budget (the user's choice A); a failed compile names its error before its warnings. | T-354 | done |
| S4 | `login kilo --base-url …` with no key reaches the provider with no `Authorization`; `login lm-studio --base-url http://h:1234` stores `/v1`. | T-355 | done |
| S5 | A worker re-sends a written file's content and a read a later change made stale as one-line stubs, from the call after the next. | T-356 | done |
| S6 | A compile error of a task that is no split step is retried; a new project's Lint drops `-D warnings`; an all-new delegation keeps `test:` criteria as prose. | T-357 | done |
| S7 | Run J's findings: a write or target with a `.git` component at any depth is refused (F27); a turn stops after repeated refused calls (F28). | T-358 | done |
| S8 | A crate below the root (`clipq/Cargo.toml`, no root manifest) gets TypeCheck, Lint, and Tests on its own manifest, so a compile error fails the task and it retries (F30); rerun on LM Studio 35B and 20B. | T-359 | done |
| S9 | A task delegated on a local provider (`lm-studio`, `ollama`) gets 1800 s and 600 000 tokens, a cloud one keeps 600 s and 200 000 (F31); a file using `std::process::Command` passes SourcePolicy (F32); rerun on LM Studio 35B. | T-360 | done |
| S10 | A worker that stalls with no stronger tier is warned once with what it repeats and ends at the next stall (F33); a task creating a `Cargo.toml` with no entry file gets `src/main.rs` (or `src/lib.rs`) as a target (F34); a Budget failure reports the tokens spent (F35); rerun on LM Studio 35B, the result built by hand. | T-361 | done |
| S11 | A `write_file` whose content is only the `[written: …]` stub is refused and the file stays (F36); a change to a project whose code already fails `-D warnings` is linted without it, a clean project keeps it (F37); rerun on LM Studio 35B, the result built by hand. | T-362 | done |
| S12 | A worker whose token budget runs out after it wrote a file hands that change to validation; one that wrote nothing still fails on Budget (F39); rerun on Kilo free nemotron, the result built by hand. | T-363 | in_progress |

## Last closed

I-082 (alpha hardening: what a user runs works, proven by linked tests)
closed 2026-12-01 by the user ("close") on its exit criteria: the linked
layer in the gate (S1, T-336); a fresh install answers offline (S2, T-337);
the TUI reads whole (S3, T-347); a status in the user's words (S4, T-348);
routed changes reach the pipeline by default (S5a, T-349); the LM Studio
run's findings F17–F26 fixed and rechecked live (S5, T-350); connect a
provider and pick any model (S6–S10, T-339 to T-345); the Semantic World's
linked scenarios (S11, T-346); and ignored live linked scenarios on a real
model (`live_model.rs`, T-351). Left as found: F3 (an ancestor `.koteli`
outside `$HOME` taken as the project's) and F6 (`ctx 0/?` while no profile
declares a context window).
Still UNVERIFIED: the GUI on Linux.

I-081 (evidence from every change, not only tasks) closed 2026-11-29 on its
exit criteria: the design (S1, T-333); a chat turn's commit and an observed
outside edit kept as commit items with a `source`, read by the Semantic
World section, `world entity`, and `world why` (S2, T-334); a chat turn's
run of the project's exact validation command kept as a check of the
committed files holding the bytes it ran on, a run its later edits made out
of date dropped (S3, T-335), each seen live. The user agreed the Evidence
graph row's Missing list (evidence from peers, checks for non-Cargo
validation, no memory from chat turns). Still UNVERIFIED: whether a real
model runs the exact validation command.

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

- 2026-11-29, user instruction ([override](../docs/quality/agent-development-flow.md#overrides) 4):
  no agent is chosen by default; a conversation runs in auto mode (T-338), done ahead of I-082 S3,
  which resumes next.
