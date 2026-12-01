---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-12-01
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-082
- **Status**: approved (by the user 2026-11-29, "approve")
- **Outcome**: **alpha hardening: what a user runs works, proven by linked tests**: koteli is exercised as a user runs it (CLI, TUI, the local LM Studio model), each defect found is fixed at its root, and each fix is held by a unit test of the function and a linked test that runs the real `kotelid` and `koteli-cli` together. Full plan and the first run's findings: [I-082 plan](../.agents/plans/2026-11-29-i082-alpha-hardening.md).
- **Why now**: the user's request (2026-11-29), an [override](../docs/quality/agent-development-flow.md#overrides): the pre-release nears, every row is Partial or Done, and exploratory runs on the stub and on the local LM Studio model found 18 defects, among them a fresh install that cannot answer its first chat turn (F1) and a real model that edits code itself instead of delegating, skipping validation (F13).
- **Source gaps**: none new; Partial rows move toward Done only where a found defect lives. Owning pages: [testing strategy](../docs/quality/testing-strategy.md), [configuration](../docs/architecture/configuration.md), [release](../docs/operations/release.md).
- **Scope**: S1 the linked test layer; S2 first run works offline; S3 TUI readability; S4 what a status says; S5 the real-model path, checked live on LM Studio, whose findings queue the next slices; S6–S10 connect a provider and pick any model, the user's request of 2026-11-30 folded in here; S11 linked scenarios grouped per Adaptive Orchestration part, Semantic World first (the user's approval of 2026-12-01).
- **Non-goals**: new systems; cleanup a found defect does not touch; assertions on model output quality.
- **Decisions to make**: where the linked layer lives if not `apps/cli/tests/`. Decided 2026-12-01: F13, `decide` the default for every turn, a named agent included; F14, only the exact validation command is evidence.
- **First Vertical Slice**: S1.
- **Dependencies**: S5's live run needs LM Studio at `192.168.0.200:1234` (reachable since 2026-11-29).
- **Verification**: unit and linked tests, each seen failing first; the pty TUI check; the gate.
- **Feedback checkpoint**: after S2 (first run fixed and held by a linked test).
- **Exit criteria**: the linked layer in the gate; S2–S4 fixed and held; S5 run with every finding fixed or deferred by the user.
- **Deferred**: none yet.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | `cargo test -p koteli-cli --test end_to_end` runs a question, a merged delegation, and a rejected breaking change on the real binaries, each seen failing under sabotage. | T-336 | done |
| S2 | With a fresh `HOME` and no flags, the first question is answered by `mock`; a home `koteli.toml` typo fails `config validate`, held by a linked test. | T-337 | done |
| S3 | TUI help, task list, and task detail render untruncated at 80 and 140 columns, task detail shows the task's events, and a delegation's approval is not called destructive, seen in the pty check. | T-347 | done |
| S4 | The CLI, TUI, and GUI state an unchecked claim, a merge, and a task's cost in the words the user chose. | T-348 | done |
| S5a | A routed change from any named agent runs through the worker pipeline (`[router] mode` defaults to `decide`, the user's choice for F13), and a chat turn's narrower validation run is told it is not kept (F14, exact command only), held by linked tests. | T-349 | done |
| S5 | On the local LM Studio model, a plain coding request runs through the worker pipeline as S5a made it, and the attempt names the world version it read (F17, F18); each new finding is fixed or deferred with the user. | to create | pending |
| S6 | `koteli-cli login <provider>` stores a key or base URL in `~/.koteli/credentials.json` (0600), `login --list` and `logout` manage it, and the daemon resolves flag → env → store, held by a linked test ([plan](../.agents/plans/2026-11-30-connect-and-models.md)). | T-339 | done |
| S7 | `koteli-cli models` lists `provider/model` from each usable provider's `/models` endpoint (known models when it cannot be asked) through the new `model.list` request. | T-340 | done |
| S9 | A turn runs on any `provider/model` a usable provider serves, the conversation keeps it daemon-side, the last pick is the default in auto mode; `ask --model provider/model`. Done before S8, which needs it. | T-341 | done |
| S8a | TUI `/models` filters every model by typing, grouped by provider, recent first; `/model <provider/model>`; seen in the pty check. | T-342 | done |
| S8b | TUI `/login` and `/logout` panes, sharing `koteli-cli login`'s rules; seen in the pty check. | T-343 | done |
| S8c | The GUI's `/model` completes from `model.list` and sets the session's model. | T-344 | done |
| S10 | `llm_*` keys leave `koteli.toml` (refused with the way to move them), the daemon starts on the model chosen last; migration guide and CHANGELOG entry. | T-345 | done |
| S11 | `cargo test -p koteli-cli --test end_to_end semantic_world` runs a merged task, a chat turn's write, an outside edit, and a rejected change on the real binaries; each world view names the right maker, each seen failing under sabotage ([plan](../.agents/plans/2026-12-01-i082-s11-world-linked-tests.md)). | T-346 | done |

## Last closed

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
