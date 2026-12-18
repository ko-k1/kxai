---
title: Adaptive Orchestration
tags: [orchestration, execution-mode, policy, permissions, a2a, verification, evidence]
related: [../adr/0013-adaptive-orchestration.md, ../adr/0012-sessions-own-orchestration.md, ../adr/0010-semantic-world-direction.md, task-system.md, workflow.md, security-model.md, event-system.md, ../agents/agent-model.md, ../semantic/world-state.md, ../semantic/cognitive-state.md, ../semantic/verification-model.md]
glossary: [Adaptive Orchestration Engine, Execution Mode, Execution Plan, State Delta, Authority Protocol, Shared State & Evidence Store]
priority: required
reading_order: 13
---

# Adaptive Orchestration

Status: **Partial — the orchestration direction accepted by
[ADR-0013](../adr/0013-adaptive-orchestration.md); AO1 (task brief and
rule-based risk), AO2's rule-based policy and its LLM gateway, AO3's
execution plans on today's worker and coordinator, AO4's typed grants
for files, tools, and spawning and its `approve:unverified-merge` grant,
AO5's first state deltas to a delegating chat and check evidence, and AO6's
verification states, completion gate, plan re-evaluation, re-assessment of risk from changed files, and a worker asking its delegating human mid-task, AO7's independent review of high-risk changes and the implementer's disputes of its findings, a claim per acceptance criterion and a falsifier of what only a model found met (I-070), and ordered plan steps are built, for delegated tasks, which run only with `[subagents] run_coding_task = true` (I-098 S5)** as of 2026-11-28; since 2026-12-06 a chat turn's delegation of one file or one coupled group is refused, as Single mode is the root (I-087 S3). [What exists today](#what-exists-today)
lists the substrate it builds on, and [`dev/gaps.md`](../../dev/gaps.md#adaptive-orchestration)
tracks each slice.

## Goal

An **Adaptive Orchestration Engine** (AOE) chooses how a task is executed from
its nature, complexity, quality requirements, and the impact of its failure.
It adapts the *structure* of execution — not only how many models or workers
run — and combines independent agent reasoning with system-level control and
verification.

Principles: system-first design, agent autonomy, controlled coordination,
and evidence-based integrity. The smallest effective configuration is the
default; a team is built only when the task needs one.

Non-goals: majority voting as a proxy for correctness; streaming whole
reasoning traces between agents; letting an agent widen its own authority.

## Execution modes

| Mode | Use when | Shape |
|---|---|---|
| **Single** | Goal and change scope are clear, dependencies are limited, and context and verification are available | The root reasons, executes, and verifies alone; no inter-agent traffic, duplicated context, or integration cost |
| **Small Multi-Agent** | The task is too large or too complex for one agent to do efficiently or reliably | A few workers for research, implementation, and review; parallel where it helps, with independent verification; the minimum count needed, never fixed in advance |
| **Full Orchestrated** | Highest difficulty or impact: major architecture decisions, security-sensitive changes, work across several specialist domains | Specialists get separately compiled contexts, reason and act independently, and return evidence; the root manages, coordinates, decides, and integrates instead of redoing their work |

Modes differ in work structure, separation of expertise, independent
verification, integration cost, and assurance — not only in difficulty or
worker count. Single mode runs on the same substrate in its minimal
configuration.

## Decision sequence

The system evaluates structured information under deterministic policy
first. An LLM is consulted only where rules cannot resolve uncertainty,
ambiguity, or complex dependencies.

1. **Task normalization** — goal, constraints, deliverables, acceptance
   criteria, and permitted change scope as a **task descriptor**; missing or
   ambiguous requirements are detected, not guessed.
2. **Risk assessment** — impact of failure, security implications,
   reversibility, external effects, and the criticality of the target.
3. **Structural analysis** — repository structure, dependency and call
   relationships (the [code graph](../adr/0007-syntactic-code-graph.md)),
   context requirements, change scope, parallelism, and verifiability.
4. **Policy evaluation** — rules produce the candidate modes, the required
   verification, and constraints.
5. **Conditional LLM gateway** — for what the rules cannot settle, a
   structured answer: rationale, uncertainty, recommended mode, missing
   information. Its answer is input to policy, never a decision by itself.
6. **Execution plan compilation** — mode, roles, contexts, dependencies,
   permissions, budget, verification criteria, and stop conditions become an
   **execution plan** the runtime runs.

File and line counts are input signals only. A one-line change can cross an
authentication boundary; a large change can be mechanical and easy to verify.

## Agent network

The system assembles a permissioned network of agents for the plan instead
of a root that hand-delegates everything.

- Agents reason, investigate, and execute independently inside their scope
  and report rationale, artifacts, unresolved issues, and verification status.
- The root owns the objective, priorities, dependencies, budget, conflict
  resolution, design decisions, and integration of artifacts. In koteli the
  root of a session is its chat agent ([ADR-0012](../adr/0012-sessions-own-orchestration.md)).
- **A2A** (agent-to-agent) messages may go directly between authorized agents;
  the system enforces recipient authorization, task scope, data access, and
  operation permissions on each one. Management stays hierarchical: anything
  that affects the whole task, and every critical event, also reaches the
  root and the system's oversight path.
- Shared facts live in the **Shared State & Evidence Store** — state history,
  artifact references, verification results, audit — and messages carry
  references to it rather than copies.

## Authority protocol

Permission is the product of **agent identity × role × task scope ×
capability**, not of position in the hierarchy. Capabilities are typed
grants such as `read:src/auth/**`, `write:src/auth/session.py`,
`spawn:security-reviewer`, and `approve:design-proposal`.

| Role | May |
|---|---|
| Root / manager | Plan, delegate, and decide integration inside its explicit grants |
| Specialist | Investigate, propose, and act inside its scope; never spawn or widen scope without an explicit grant |
| Verifier | Read and check artifacts and report; read-only by default |
| System policy | Enforce every grant in the execution layer; no agent changes its own grants or the policy |

Grants are least-privilege, scope-limited, time-bounded, revocable, and
audited. An instruction an LLM generated carries no authority of its own
([semantic agent](../semantic/semantic-agent.md#capability)).

## State delta protocol

Agents keep the root current with small, frequent **state deltas** instead of
one large report at the end. Whole reasoning traces are not streamed by
default; a delta carries the state a decision needs and references to its
evidence.

| Delta | Carries | Delivery |
|---|---|---|
| Progress event | start, progress, changed responsibility or dependencies | batched |
| Decision delta | new decisions, changed assumptions, design choices, conflicts with the plan | prompt |
| Critical event | security findings, permission violations, potentially destructive changes, blockers, failed verification | immediate, high-priority path to root and system |
| Evidence reference | diffs, test results, logs, files, decision rationale | with the delta it supports |

Each delta has a sequence number, a state version, and the base version it
was made against; receivers acknowledge, deduplicate, and resynchronize, so
reordering, duplicates, and updates against stale state are detected. A
delta is a notification, not proof that its content is correct.

## Integrity and verification

Several agents can share one wrong assumption, so agent count and agreement
are never evidence of correctness.

- **Context integrity** — the source, version, and freshness of every context
  a decision used are tracked.
- **Result integrity** — reported outcomes are checked against actual diffs
  and execution results.
- **Reasoning independence** — independent review, differing perspectives,
  and attempts to falsify assumptions guard against shallow consensus.
- **Completion integrity** — a task is complete only when its acceptance
  criteria and required verification are satisfied.

Verification state is set by the system from evidence, using the
[verification model](../semantic/verification-model.md#result-states)'s
result states (`VERIFIED`, `FAILED`, `UNVERIFIED`, …). An agent's
self-report never moves an artifact to `VERIFIED`, and passing tests prove
nothing beyond their coverage. *Blocked* is an execution condition, kept on
the execution axis beside `TaskState`, not a verification result
([ADR-0010](../adr/0010-semantic-world-direction.md) decision 4).

## Runtime adaptation

The mode is re-evaluated as progress, newly found dependencies, failures, or
risks change it.

- Single → Small Multi-Agent or Full Orchestrated when complex dependencies
  or missing context appear.
- Small Multi-Agent → Full Orchestrated on a major design conflict or a
  security issue.
- Full Orchestrated drops workers that have not started once independent
  specialist work is no longer needed.
- Downgrades are more cautious than escalations: mandatory verification of a
  high-impact task is never skipped for budget pressure or an LLM's advice.

## Responsibilities

| Component | Owns | Built on today |
|---|---|---|
| AOE / policy engine | mode selection, policies, plan generation, re-evaluation conditions | `koteli_core::task_policy` (mode selection) and `execution_plan` (steps) |
| Context & evidence system | project structure, dependencies, outcomes, logs, snapshots, provenance | code graph, worker code map ([Context Compiler](../semantic/context-compiler.md) first slice), event journal |
| Agent runtime | root and specialist agents, model choice, tools, A2A transport | runtime, scheduler, event bus, chat turns, `CodeWorkerAgent`, `CoordinatorAgent` |
| Verification & state supervisor | state transitions, verification, budgets, retries, stop conditions, completion | `WorkflowDriver`, validation pipeline, `TaskBudget`, retries |

LLM reasoning and execution stay separate from the mechanisms that enforce
permissions and keep state and evidence, so policy and quality requirements
hold when a model or runtime changes.

## Dependencies and delivery order

Three designs this one needs, and what each slice takes from them:

- **Semantic World state** ([world state](../semantic/world-state.md),
  [state model](../semantic/state-model.md), [evidence graph](../semantic/evidence-graph.md)):
  the authoritative, versioned store behind the Shared State & Evidence
  Store; the base versions of state deltas; context freshness.
- **A2A permission model** — this page's authority protocol, extending the
  [security model](security-model.md#implemented-authorization-layers) and the
  agent model's [capability security](../agents/agent-model.md#capability-security)
  from boolean tool grants to typed, scoped, time-bounded capabilities.
- **Cognition model** ([cognitive state](../semantic/cognitive-state.md),
  [semantic agent](../semantic/semantic-agent.md)): what an agent reports is
  cognitive state — claims, hypotheses, plans — never world state; decision
  deltas are changes to plans and commitments; cognitive integrity going
  stale is a re-evaluation trigger.

| Slice | Delivers | Needs first |
|---|---|---|
| AO1 | Task descriptor, risk model, acceptance criteria | — |
| AO2 | Decision sequence and policy engine; replaces the file-count routing rule | AO1 |
| AO3 | Execution plans for the three modes on today's workers and coordinator | AO2 |
| AO4 | Authority protocol: identity, role, scope, typed capabilities | AO3; the A2A permission model |
| AO5 | State delta protocol and Shared State & Evidence Store | AO4; Semantic World state (versioned store) |
| AO6 | Evidence-based verification, completion gates, runtime re-evaluation | AO5; verification model, cognition model |
| AO7 | Full Orchestrated: specialist contexts, independent review, conflict resolution | AO6; Context Compiler, [negotiation](../vision/roadmap.md#42-agent-negotiation) |
| AO8 | Evaluation and tuning against real tasks | AO3 onwards, with a benchmark task set |

AO1–AO3 build on what exists and ship before any dependency. Agents that
spawn sub-agents (Roadmap 4.1) come after AO4, as a `spawn:` grant inside a
compiled plan; the first such grant goes to the implementer of a directory
step ([Sub-agents](#what-exists-today)).

## Evaluation

Track more than success rate: tasks meeting their quality requirements,
missed critical errors, wrong mode selections, verification reliability,
cost, completion time, communication volume, and how often work is retried
or replanned.

The [parity baseline](../quality/parity-baseline.md) measures koteli
against other coding harnesses rather than against itself: the same twelve
scenarios on each, on one model, each run judged by what it produced.

The first benchmark task set (AO8a) is offline: fifteen scripted scenarios
run end to end through the real chat delegation, policy, coordinator,
runtime, workflow, independent review, completion gate, and re-plan —
one low-risk file; two independent files; a high-risk change met,
fixed on retry after a review finding, defective on every attempt, and
denied by the human; a Rust caller that stays with the module its
`crate::` path names; a split rename that breaks a sibling the scan could
not see (a path through another crate) and is re-planned; two linked
docs, and a Python module and its importer, that stay together without
asking the gateway; a directory change that
writes an auth file, reviewed and gated as high-risk; and an elevated-risk CI
change whose defect the review sends back and the retry fixes, merged with
no human question; and a 165 KB target the worker sees only in outline, whose
definition it looks up with `grep_code`, reads by range, and edits (I-027 S3:
21,519 worker input tokens, where the whole file preloaded overflowed the
32,000-token window and billed 99,122 in a larger one); the same target
read 13 times, 400 lines each, as the 2026-11-17 Kilo run's worker read its
target (I-029 S2: merged at 134,565 worker input tokens, where without
[stubs for superseded reads](../agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)
it overflowed the 32,000-token window after 8 reads); and a worker that only
describes its change, is pushed back once, fails `files_written`, and writes
it on the retry (I-028 S1). Its scorecard reports outcome,
mode, verification state,
retries, re-plans, model calls by role, cost, human questions, quality
met, missed critical errors (a planted defect that merged), the
[signals](#benchmark-signals), and time, and
the test fails on any row that differs from its expectation, on a missed
critical error, or on a wrong mode. The scripted models report the tokens
a provider would bill for what the system sent them (four characters a
token), so a scenario's cost, its task tree's recorded usage at fixed
test prices, moves with the prompts and context the system builds; the
test also fails when that cost differs from what the models billed, which
catches a model call left out of the task records. Models and the human are scripted
and `TypeCheck` is simulated, so it measures the deterministic system,
not model quality. Run it with
`cargo test -p koteli-application orchestration_benchmark -- --nocapture`.

The same harness also runs task set 1 against a real model
(`orchestration_benchmark_live`, I-024 S2): the six scenarios with no
planted defect and a human who allows, two independent files first, on the
model of a `~/.koteli` profile. It is an ignored test, so the gate never
runs it:
`KOTELI_BENCH_BUDGET_USD=0.50 cargo test -p koteli-application orchestration_benchmark_live -- --ignored --nocapture`.
It reads `~/.koteli/.env`, the profiles, and `[prices]` as the daemon does,
and refuses with the reason when the profile is missing or uses `mock`, when
no key resolves, when `[prices]` leaves out the profile's model, or when the
budget is missing or not positive. It never falls back to a scripted model.
The options:

- `KOTELI_BENCH_PROFILE`: the profile, by default `build`.
- `KOTELI_BENCH_REPEATS`: repeats per scenario, by default 3.
- `KOTELI_BENCH_DEADLINE_SECS`: each delegation's wait, by default 600.
- `KOTELI_BENCH_OUT`: a path that also gets the scorecard as JSON.

Each task runs under `budget-usd` set to an equal share of the cap, and no
scenario starts once the cap is spent. The run prints:

- a row per run: outcome, mode, verification, retries, re-plans, model
  calls by role (from the task records), cost, quality, the
  [signals](#benchmark-signals), and time;
- each scenario's spread: merged *n of N*, the modes seen, ranges, and the
  signals summed;
- the signals summed over the run, and `task stats` over every task it made;
- every failed task's message, grouped with how often it came (I-028 S2b):
  one line each, at most 300 characters, the profile's key and ids masked.
  The JSON scorecard keeps each run's messages and the grouped counts.

### Benchmark signals

Eleven counts per delegation, shown as `p/e/o/r/l/a/s/w/f/n/u` in the
tables and by name in the JSON scorecard, answer what a paid run is for
(I-028 S1; `l` and `a` I-029 S2; `w`, `f`, `n`, and `u` I-035 S1). The offline test asserts each exactly for the scenario that
produces it. Each row of the scorecard also lists its outlined reads as
`outline_ranges` (`path:first-last`, in order), to hold against where an
outline was cut.

| Signal | Counted from | Answers |
|---|---|---|
| `push_backs` | the worker's push-back log line, while the run's thread counts it | how often a model answers with no file written ([push-back](workflow.md#an-attempt-that-wrote-no-file-design)) |
| `empty_changes` | attempts whose `files_written` check failed, from the task records | how often it ignores the push-back |
| `outlined_targets` | targets larger than 32 KiB when the delegation starts | which targets the worker saw only in [outline](../agents/worker-agent.md#large-targets-and-the-token-budget-design) |
| `outline_reads` | `read_file` calls on those targets, from the journal | whether it reads past the outline |
| `outline_lines` | the lines those calls asked for (`offset`, `limit`, and `read_file`'s defaults) | how much of the target it read |
| `outline_lines_again` | of them, lines an earlier call asked for in the same file | whether it reads the same lines again, which a stub spares re-sending, or pages on ([read chains](../agents/worker-agent.md#read-chains-and-re-sent-tool-results-design)) |
| `staged_reruns` | sub-tasks, in creation order, that write a target an earlier `Merged` (staged) sub-task wrote | work a parent's retry, an outage resume, or a re-plan ran again |
| `budget_warnings` | the worker's `budget warning sent` log line | how often a worker reaches 80 % of its token budget ([re-evaluation](#re-evaluation-from-progress-and-budget-design), B1) |
| `warned_finished` | of the tasks warned, those whose last attempt did not fail `budget`, from the runtime's attempts | whether a warned worker then finishes within its budget |
| `no_progress_stops` | the runtime's `retries stopped: no progress` log line | how often real retries repeat a failure (P) |
| `budget_refusals` | the `retry refused: the budget cannot cover another attempt` line of the runtime or the factory | how often a retry would not have fit (B2) |

The scorecard names the profile, provider, and model, never the key. The
test asserts only what holds whatever the model answers: every task ended,
no tokens went unpriced, each run's cost equals what `task stats` reads from
its task records, the run recorded a model call, and the spend stayed within
the cap plus one dearest attempt per task. A provider outage makes the
delegation submit a fresh top-level task that resumes the failed one; the
row counts these as outage resumes and its cost includes every one of them.
Quality met is the scripted scenario's check of exact file contents, so a
real model rarely meets it; it is reported, not asserted.

With `KOTELI_BENCH_TASK_SET=2` the same test runs task set 2 instead
(I-024 S3): six past koteli changes of 2 to 7 Rust files, from one crate up
to four (`benchmark/history.rs`). The description is each change's commit
message, and its Rust files are the targets. Each run gets a fresh
`git archive` checkout of the change's parent commit, which writes nothing
to the repository's git metadata. It runs on a filesystem repository with
the real code graph, `check_change`, staging, and `CommandValidationPipeline`
with typecheck and lint but not tests. A workspace `cargo test` is longer
than the 120-second warm check limit. The scripted human allows. Before any
model call, the run checks out every change, refusing if a commit or target
is missing, and builds the dependencies into the warm slot
(`KOTELI_BENCH_SLOT`, by default `target/bench-slot`). Quality met is merged
and `VERIFIED`. `KOTELI_BENCHMARK_REPORTS=1` prints each delegation's report.

### Recorded run (2026-11-14, task set 2)

Profile `build` (mistral, `ministral-3b-2512` at $0.04 per million tokens):
6 changes × 3 repeats, cap $1.00, deadline 1800 s a delegation. The warm-up
took 127 s cold and 15 s warm.

| Change | Merged | Plan each repeat |
|---|---|---|
| split retry charged its children (2 files, 1 crate) | 0 of 3 | single, 1 step: both targets coupled |
| split retry on one worker (3 files, 3 crates) | 0 of 3 | single, 1 step: all coupled |
| route tasks by risk (3 files, 2 crates) | 0 of 3 | 2 steps: [factory, reviewer] coupled, [agent_profiles] |
| audit refused command values (3 files, 2 crates) | 0 of 3 | single, 1 step: all coupled |
| interrupted tasks keep timing (4 files, 1 crate) | 1 of 3 | single, 1 step: all coupled |
| shared config may only tighten (7 files, 4 crates) | 1 of 3 | single twice; once 2 steps: [session] and 6 coupled |

The run's `task stats`, verbatim:

```text
Tasks: 64 (56 top-level, 8 sub-tasks); 4 Cancelled, 58 Failed, 2 Merged
Modes: 52 single, 4 small-multi-agent
Attempts: 64 (0 tasks retried); failed by class: 4 agent, 3 budget, 51 provider; failed checks: none
Split tasks: 4 coordinators, 8 steps (most 2), 4 coupled steps (most 6 targets), 0 re-planned (counted from sub-tasks)
Failed after a sub-task passed: 0 of 4 parents; passed sub-tasks cost $0.0000
Time: queued 718.9s, agent 5580.0s (human wait 0.0s), workflow 44.0s; checks: Lint 22.4s, TypeCheck 20.0s
Cost: $0.1442
```

`runs 18 of 18 · spent $0.144222 of $1.000000`, and the test passed. The 56
top-level tasks are the 18 delegations plus their outage resumes.

**Against S6's question ("long chains of coupled steps"): the numbers do not
show them.** On real changes the code graph's references joined the
targets into one coupled group in 14 of 18 plans, so they ran as one step
on one worker, with 2 to 7 targets. The 4 split plans had 2 steps each, and
each had one coupled step of 2 or 6 targets. No plan had more than 2 steps,
and no step was re-planned into a joined one. Coupling in these changes
collapses into one step rather than a chain of ordered ones, so
[S6](execution-runtime.md#delivery-slices) stays Future. The plan is decided
before any worker call, from the code graph and, for the targets it cannot
place, the gateway (2 of 3 repeats of *route tasks by risk*). So this
reading does not depend on how well the model wrote code.

What this run cannot answer:

- **Re-plans and staged work across a retry.** 51 of 64 attempts failed on
  the provider: Mistral answered 429 "Rate limit exceeded". A split task
  was not then resumed after an outage (I-026 resumes one now), and no
  sub-task passed. So "failed after a sub-task passed" is 0 of 4, which is
  no evidence either way.
- **Model quality.** Three attempts went over the 200,000-token task budget
  while reading koteli's large files. Both merges were `PARTIAL` (tests
  disabled) after one model turn with no tool call: the worker wrote its
  change as prose and no file, and the empty change was committed and
  reported as merged.

### Recorded run (2026-11-17, task set 2)

I-028 S2 replayed task set 2 after I-026 (an outage resumes a split task),
I-027 (a target above 32 KiB is preloaded as an outline), and I-025 (an
attempt that wrote no file is pushed back, then fails `files_written`), to
read what the first run could not. Same profile `build` (mistral,
`ministral-3b-2512`), 6 changes × 3 repeats, cap $1.00, deadline 1800 s a
delegation; the warm-up took 45 s. The run printed this table, its signals
total, and `task stats`, verbatim:

```text
| scenario | merged | modes | retries | re-plans | model calls | cost | signals p/e/o/r/s |
|---|---|---|---|---|---|---|---|
| split retry charged its children (2 files, 1 crate) | 0 of 3 | single | 0–0 | 0–0 | 0–26 | $0.000000–$0.016931 | 3/0/3/0/0 |
| split retry on one worker (3 files, 3 crates) | 0 of 3 | single | 0–0 | 0–0 | 5–13 | $0.003221–$0.009738 | 0/0/6/3/0 |
| route tasks by risk (3 files, 2 crates) | 0 of 3 | small-multi-agent | 0–0 | 0–0 | 13–19 | $0.005898–$0.010551 | 0/0/6/24/0 |
| audit refused command values (3 files, 2 crates) | 0 of 3 | single | 0–0 | 0–0 | 0–27 | $0.000000–$0.019987 | 0/0/6/6/0 |
| interrupted tasks keep timing (4 files, 1 crate) | 0 of 3 | single | 0–0 | 0–0 | 11–11 | $0.009237–$0.009932 | 0/0/3/6/0 |
| shared config may only tighten (7 files, 4 crates) | 0 of 3 | single, small-multi-agent | 0–0 | 0–0 | 3–12 | $0.001396–$0.014507 | 0/0/3/0/0 |

signals p/e/o/r/s: push-backs / attempts with no file written / targets shown as an outline / reads of them / sub-tasks run again after one staged a target: 3/0/27/39/0

Tasks: 70 (46 top-level, 24 sub-tasks); 12 Cancelled, 58 Failed
Modes: 34 single, 12 small-multi-agent
Attempts: 71 (1 tasks retried); failed by class: 17 agent, 7 budget, 34 provider; failed checks: 1 Lint
Split tasks: 12 coordinators, 24 steps (most 2), 12 coupled steps (most 6 targets), 0 re-planned (counted from sub-tasks)
Failed after a sub-task passed: 0 of 12 parents; passed sub-tasks cost $0.0000
Time: queued 1416.8s, agent 7258.8s (human wait 0.0s), workflow 8.9s; checks: Lint 8.2s, TypeCheck 0.6s
Cost: $0.1471
```

`runs 18 of 18 · spent $0.147105 of $1.000000`, and the test passed. The 46
top-level tasks are the 18 delegations plus their outage resumes. Provider
failures fell from 51 of 64 attempts to 34 of 71 (48%), but only 1 task
retried, so retries still did not finish, and nothing merged. Two runs
(*audit refused command values* 1, *split retry charged its children* 3)
made no model call and ended in 9 s and 12 s. Their cause was not kept:
an attempt records only its failure class, and the run predates I-028 S2b,
which keeps each failed task's message (masked) in the scorecard. So
neither those two runs nor the 17 `agent` failures can be explained
(UNVERIFIED). The user chose to record this run rather than pay for
another (I-028 S3).

The four questions I-028 asked of it:

- **S6 stays Future.** The split plans agree with the first run: 12
  coordinators, every one at most 2 steps, each with one coupled step of
  up to 6 targets, and 0 re-planned. Two runs on these changes show no
  chain of ordered steps; [S6](execution-runtime.md#delivery-slices) waits
  for a task set whose changes do.
- **Keeping a parent's staged sub-task work across a retry stays
  deferred, with no numbers.** No sub-task passed (0 of 12 parents failed
  after one did, and 0 sub-tasks ran again after one staged its target),
  because every attempt failed first, on the provider or the agent. The
  run cannot say how often it would save work (UNVERIFIED).
- **I-025's push-back held on a real model, 3 times of 3.** 3 of 71
  attempts answered with no file written and got the push-back; none of
  them then failed `files_written`, and no empty change merged, where the
  first run merged two. 3 is too few for a rate, and with nothing merged
  it does not show that the files written were right.
- **A real worker does read outlined targets, but whether it reaches a
  definition past the cut is unknown.** 27 targets were preloaded as an
  outline; the worker called `read_file` on them 39 times, in 9 of 18
  runs. The signal counts calls, not which lines they read, and no change
  merged, so it shows reading, not finding (UNVERIFIED). 7 attempts still
  went over the 200,000-token task budget.

What would answer the rest: a model and provider whose rate limit lets
retries finish, with S2b's messages kept, so the `agent` failures can be
read before blaming the model.

The same day, on the Kilo gateway's free `cohere/north-mini-code` (6
changes × 3 repeats, after the stream fix of T-142), 0 of 18 runs merged
and none retried: 16 of 48 attempts hit Kilo's free usage limit (`429`),
12 went over the token budget, 2 got a provider `400`. Push-backs held 2
of 2. The budget failures followed long read chains: in *split retry
charged its children* the worker read its one outlined target 13 times
in 14 calls and stopped at 218,947 tokens, in each repeat; 10 of the 12
followed 7 to 13 reads of outlined targets. That is the condition the
[large-target design](../agents/worker-agent.md#large-targets-and-the-token-budget-design)
set for its Option 2.

## Statistics over recorded tasks (design)

**Accepted by the user 2026-11-11 (I-015, "approve all": the
recommendations below were accepted with the Initiative); built by I-015
S2.** Where Evidence describes the code, it describes it before S2. `koteli-cli task stats` summarizes the tasks the daemon keeps for a
project, so the [evaluation](#evaluation) numbers come from real
delegations, not only the offline benchmark. Two waiting decisions read
these numbers: ordered plan steps ([S6](execution-runtime.md#delivery-slices),
"only if S1's numbers show long chains of coupled steps"), and keeping a
parent's staged work across its retry
([one commit per split task](#one-commit-per-split-task-design), its
first unknown).

### Evidence

- **`list_tasks` already carries the inputs.** Each `TaskSummary`
  (`crates/protocol/src/task.rs:606-637`) has its kind, state (the
  `TaskState` variant name, such as `Merged` or `RetryExhausted`), its
  parent, its plan (mode, `worker` or `coordinator`, each step's targets:
  `TaskPlan`, `:642-660`), and its timing. Timing (`TaskTiming`, `:743-760`)
  has the queue wait, own cost, and cost with sub-tasks, plus one
  `TaskAttempt` per dispatch (`:792-832`). Each attempt records its outcome
  (`committed`, `retried`, `failed`, …), a failure class (`checks`,
  `deadline`, `budget`, `agent`, `commit`, `interrupted`, `provider`,
  `internal`), the agent, human-wait, and workflow times, and each check
  with its status and duration.
- **The daemon lists every task it holds.** `TaskService::list_tasks`
  (`crates/application/src/daemon/tasks.rs:203`) returns all of the
  runtime's readings, oldest first. After a restart, those are the
  unfinished tasks (as interrupted) and the newest 200 finished ones
  ([task records](execution-runtime.md#task-records-and-restart)).
- **Plans are not kept across a restart.** The plan comes from the
  in-memory plan registry (`tasks.rs:194`). A task record stores the
  `Task`, its checks, and its timing (`crates/core/src/execution/task_record.rs:24-31`),
  not the plan. So a task restored after a restart has no mode or steps.
  (Since I-021 the record keeps the plan too: [task records](execution-runtime.md#task-records-and-restart).)
- **Re-plans are logged, not recorded.** The coordinator logs "plan
  re-evaluated" and starts one joined step beyond the plan's steps
  (`crates/agents/src/coordinator.rs:340-380`). A re-planned coordinator
  therefore has more sub-tasks than its plan has steps.
- **A sub-task that staged its change ends `Merged`** (I-012), so a parent
  that ended `Failed` or `RetryExhausted` with a `Merged` sub-task failed
  after that sub-task passed. That sub-task's recorded cost is the work a
  retry runs again.

### What the waiting decisions need

- **S6:** for split tasks, how many steps each plan has, how many targets
  each coupled step joined (a step with two or more targets), and how
  often a step is re-planned into a joined one. Long chains would show as
  many large coupled steps, or as frequent re-plans.
- **Staged work across a retry:** how many parents failed after a sub-task
  passed, out of all split tasks, and what those sub-tasks cost.

### Options

| Option | For | Against |
|---|---|---|
| A. The CLI computes the statistics from `list_tasks`, with the computation a pure function in `koteli-protocol` | No new RPC or persisted field; the function is testable without a daemon, and the TUI and GUI can reuse it; text and JSON output like `task list` | Only what `list_tasks` holds: plans are missing for tasks restored after a restart, and re-plans are inferred from sub-task counts |
| B. A daemon `task.stats` RPC | The daemon could add what the list lacks later | A new RPC method and client plumbing for numbers the list already carries |
| C. The CLI reads the task record files offline | Works without a daemon | The CLI may not read the runtime store; records lack plans; a second reader of a persisted format |

### Recommended shape (option A)

1. **`koteli_protocol::TaskStats::from_tasks(&[TaskSummary])`** computes
   the following:
   - task counts: all, top-level, and sub-tasks, by state
   - top-level tasks by mode, with a `not kept` count for those without a plan
   - attempts: in all, tasks with more than one, and failed attempts by
     failure class, with the checks that failed by name
   - split tasks: coordinators, their step counts, coupled steps and the
     most targets one joined, and re-plans (sub-tasks beyond the plan's steps)
   - parents that failed after a sub-task passed, and those sub-tasks' cost
   - time, summed over attempts: queue, agent, human wait, and workflow,
     with each check's total duration
   - cost: the top-level tasks' cost with sub-tasks
2. **`koteli-cli task stats`** prints it as text, or JSON with
   `--output json`, and says `No tasks.` when there are none.
3. **Stated limits.** The text says how many top-level tasks had no plan
   kept, and that re-plans are counted from sub-tasks.

First build slice, observable acceptance: unit tests compute the stats for
a fixture holding a single-file task, a split task with a coupled step, a
re-planned split task, a parent that failed after a sub-task merged, and a
task rejected once and then committed, and assert each count. Live, a
scratch daemon runs a single-file delegation and a split delegation
against the stub model, and `koteli-cli task stats` counts them.

### Constraints

- `koteli-cli` must not assemble the runtime or read its store
  ([architecture](../../.agents/rules/architecture.md)); it uses the typed
  gateway.
- A new CLI subcommand is additive; stdout stays parseable, and the exit
  codes follow the CLI contract.
- No persisted or wire format changes.

### Unknowns

- Whether 200 finished tasks are enough to read S6's and the staged-work
  numbers off. The statistics say how many tasks they cover; keeping more,
  or keeping plans in the task record, is a later decision.

### Decisions (accepted 2026-11-11)

1. Build option A.
2. The command is `koteli-cli task stats`, with text and JSON output.
3. Plans stay out of the task record for now; the statistics state the
   gap.

## Real-model benchmark (design)

**Accepted by the user 2026-11-13 (I-024 S1, "accept these": the four
[decisions](#decisions-accepted-2026-11-13) below). Task set 1 is built
(I-024 S2, [Evaluation](#evaluation)), and task set 2 with a recorded run
(I-024 S3, [recorded run](#recorded-run-2026-11-14-task-set-2)).** Two details
changed while building it. The default profile is `build`, because
profiles come only from `[agent.<name>]` tables and `[default]` only
supplies inherited fields. Model calls by role come from the task records,
because a profile's backend is built inside the factory and cannot be
wrapped to count calls. The [offline benchmark](#evaluation) measures the
deterministic system around scripted models. This design runs benchmark
tasks against a configured real model, so the [statistics](#statistics-over-recorded-tasks-design)
the waiting decisions read come from real model behavior. Today they come
only from real use, and real use has not produced them: on 2026-11-13 the
only local task store held 3 tasks, from 2026-11-10.

### Evidence

- **The harness is test code with every outside part replaced.**
  `crates/application/src/daemon/chat/coding_task/benchmark.rs` (`run`,
  `:697`) builds the real factory, runtime, workflow, review, and gate.
  It then replaces the parts outside the system:
  - Models: `ScriptedModels` implements `SamplingBackend` (`:603`) and
    answers as worker, reviewer, and policy gateway.
  - The repository: an `InMemoryRepository`.
  - `TypeCheck`: `SimulatedTypeCheck` (`:638`).
  - The human: a task that answers each `ConfirmRequest` with the
    scenario's `human_allows`.

  It calls the delegation tool directly with fixed targets
  (`tool.call(args)`, `:793`), so no chat model chooses whether to delegate
  or what.
- **The models are wired in at one point.** The harness passes its backend
  to `ApplicationBehaviorFactory::with_profiles_and_context` with an empty
  profile map (`:718`). The daemon builds backends with
  `koteli_infrastructure::model::provider::create_backend`, which resolves
  the key in the [credential order](../architecture/configuration.md#credential-resolution),
  and a configured `api-key = "$env:NAME"` keeps the secret off disk.
- **The scenarios' expectations are written around scripted behavior.** Each
  `Scenario` (`:80`) has a `worker` function that decides what is written,
  an optional planted `defect`, and an `Expected` row (mode, retries,
  re-plans, questions, reviews) that the test asserts. A real model cannot
  be told to write a planted defect on every attempt, so the expected rows
  for retries, re-plans, and reviews cannot hold. The mode can: the policy
  picks it before any worker call, from the targets, the code graph, and
  the gateway's answer for unknown coupling.
- **Cost is priced only where `[prices]` names the model.** The scorecard's
  cost uses the fixed test prices (`prices`, `:65`). Under the daemon,
  `budget-usd` caps an attempt only for a priced model
  ([budget](../architecture/configuration.md)); a model `[prices]` leaves
  out "gets no token cap".
- **Tasks are created only by chats** ([ADR-0012](../adr/0012-sessions-own-orchestration.md)).
  No RPC submits a task. Through a daemon, a real run goes through a chat
  turn whose model decides whether to delegate and with which targets
  (the stub in [live-check-delegation](../../.agents/skills/live-check-delegation/SKILL.md)
  is told the targets by a `TARGETS:` line).
- **The statistics are a pure function.** `TaskStats::from_tasks`
  (`crates/protocol/src/task_stats.rs:97`) computes `task stats` from task
  summaries, so a run that holds its task summaries can print the same
  numbers without a daemon.
- **Live tests already exist.** `crates/infrastructure/tests/web_tools_live.rs`
  marks its tests `#[ignore = "requires network access"]`, and the gate runs
  `cargo test --workspace --all-targets`, which skips ignored tests.

### What the run must answer

- **S6** ([delivery slices](execution-runtime.md#delivery-slices)): how
  many steps split tasks get, how many targets a coupled step joins, and
  how often a step is re-planned into a joined one. That depends on real
  coupling between real targets. Toy scenarios with one-line files have
  only the coupling they were written with, so S6 needs tasks on a real
  repository.
- **Staged work across a retry**: how often a parent fails after a
  sub-task passed, and what that sub-task cost. That depends on real
  workers failing, so it needs a real model and real checks.
- **The scorecard's metrics with a real model**: outcome, verification,
  retries, review findings, model calls, and real cost per scenario.

### Options

How a run is started:

| Option | For | Against |
|---|---|---|
| A. An ignored test in the benchmark module, with a real backend in place of `ScriptedModels` | Reuses the harness and its fixed targets: the task shape is the same every run, and only worker, review, and gateway answers vary. No new CLI command, RPC, or persisted file. Runs in-process with no daemon or scratch home. | Test code, run with `cargo test … -- --ignored`; the in-memory repository and simulated `TypeCheck` check nothing a real model wrote, unless the run gets a real checkout (see B's repository) |
| B. A script driving a scratch `kotelid` with `koteli-cli ask`, as live-check-delegation does | The whole real stack, including cargo validation; the records land in the scratch store, so `task stats` reads them directly | The chat model decides whether to delegate and which targets: the same task can produce different task shapes or none, so runs are not comparable; slow; the scratch home needs the profile copied in |
| C. A `koteli-cli bench` command, or an RPC that submits fixed tasks | A product surface anyone can run | A new public command or RPC; an RPC that creates tasks outside a chat goes against ADR-0012 |

What a run works on:

| Option | For | Against |
|---|---|---|
| 1. The offline scenarios' files and targets | Already written; comparable with the offline scorecard | One-line files: they say nothing about S6, and the planted-defect scenarios cannot be planted |
| 2. Tasks from a real repository's history: a pinned commit of a repository, and for each task a past multi-file change's description and changed files as targets, run on a scratch checkout with the real validation pipeline | Real coupling for S6, real failures for staged work, real checks | Cargo builds on a real repository are slow cold; which repository and which changes is a choice |

### Recommended shape (option A with task sets 1 and 2)

1. **An ignored test, `orchestration_benchmark_live`**, next to the offline
   one, marked `#[ignore = "calls a real model and spends money"]`.
   Run it with `cargo test -p koteli-application orchestration_benchmark_live -- --ignored --nocapture`.
   The offline test and its expectations stay as they are.
2. **The model comes from the user's profile.** `KOTELI_BENCH_PROFILE`
   names a profile in `~/.koteli/agents.toml` (default `default`). The
   test reads it and `[prices]` from `~/.koteli/koteli.toml` through the
   daemon's own loaders and builds the backend with `create_backend`, so a
   `$env:` key stays a reference. The key is never printed: the scorecard
   names the profile, provider, and model only.
3. **It refuses rather than falls back.** With no profile, no resolvable
   key, or no `[prices]` entry for the profile's model, it fails at once
   with the reason. A missing price fails too, because without one no
   budget can be enforced. It never uses a scripted model in place of a
   real one.
4. **Bounded in money and time.**
   - `KOTELI_BENCH_BUDGET_USD` (required, no default) is the whole run's
     cap. Each scenario's task runs under the existing `budget-usd`
     mechanism with an equal share, so a task over its share fails
     `failed (budget)` like any task.
   - The run stops starting scenarios once the money spent reaches the cap.
   - Each scenario has a deadline (10 minutes by default,
     `KOTELI_BENCH_DEADLINE_SECS`).
5. **Repeats report spread, not a verdict.** Each scenario runs
   `KOTELI_BENCH_REPEATS` times (default 3). The scorecard gives, per
   scenario, merged *n of N*, the modes seen, and the range of retries,
   re-plans, model calls, and cost. It also prints the `TaskStats` over
   every task the run made. The test asserts only what must hold whatever
   the model answers:
   - every task ended in a final state;
   - every model call was recorded, with no unpriced tokens;
   - the cap held, allowing the one call per agent running at once that
     the budget can overrun by.
6. **Task set 1 first (S2)**: the offline scenarios without a planted
   defect, starting with *two independent files*. These keep their
   in-memory repository, simulated `TypeCheck`, and the scripted human,
   who allows.
7. **Task set 2 next (S3)**: a small set of past multi-file changes from a
   pinned commit, run on a scratch checkout with the real
   `CommandValidationPipeline` and the scripted human. The repository and
   changes are in a fixture file listing commit, description, and targets.
   The recorded run's `TaskStats` is then stated against S6's question in
   this page.
8. **Output stays outside the product.** The scorecard goes to the test's
   output. With `KOTELI_BENCH_OUT=<path>` it is also written as JSON there.
   That is a test artifact, not a persisted format the daemon reads.

### Constraints

- No production code paths change: the runner is test code in
  `koteli-application`, and the offline benchmark keeps passing unchanged.
- No new dependency, CLI command, RPC, config key, or persisted format.
  `KOTELI_BENCH_*` are test environment variables, not daemon settings.
- No secret is printed or written. The profile is read where the daemon
  reads it; nothing is copied into a scratch home.
- The gate never runs it: it is ignored, and it needs a network and a key.
- The [Rust rules](../../.agents/rules/rust.md) keep tests hermetic, with no real
  LLM keys, external services, or `~/.koteli`. The runner is built under
  their opt-in live-test exception (P24, approved 2026-11-13).

### Unknowns

- Whether the configured key works: `MISTRAL_API_KEY` was not set in the
  shell this was designed in. Checked at S2.
- Whether a small model delegates usable work at all. A run where most
  tasks fail is still evidence for the staged-work question, but not for
  S6's.
- Whether a few past changes give enough split tasks to read S6 off.
  The run states how many it covered.
- How long a cold cargo build of the pinned repository takes inside the
  deadline. S3 may need a smaller repository than koteli.

### Decisions (accepted 2026-11-13)

1. Build option A (an ignored test) rather than a scratch-daemon script
   (B) or a CLI command (C).
2. Take the profile and prices from `~/.koteli` as described, refusing
   without a price, rather than from test-only environment variables
   naming the provider, model, and price.
3. Require `KOTELI_BENCH_BUDGET_USD`, with no default, and three repeats
   by default.
4. Task set 1 in S2. Task set 2 in S3, with the repository and changes
   chosen at S3; the pinned commit of koteli itself is the first candidate.

## What exists today

- **Task descriptor (AO1)** — a task's `brief` holds acceptance criteria and
  constraints from `run_coding_task`, and a risk assessment that
  `koteli_core::task_risk` derives from its writable targets: high for
  security, secret, key, migration, schema, or SQL paths; elevated for build,
  dependency, or CI configuration and directory scopes; otherwise low
  ([task contract](task-system.md#task-contract)). A high-risk delegation
  without acceptance criteria is refused, so missing requirements are
  detected rather than guessed. Workers see the criteria, and the policy
  reads the risk. Not covered: reversibility and external effects, and
  ambiguity in a description.
- **Delegation guard (I-087 S3)** — before a chat turn's delegation becomes
  a task, `koteli_core::task_policy::delegation_refusal` refuses targets
  that are one file, or that the joins below (the factory's coupling,
  computed once for the guard and the plan, and the build structure) make
  one group, naming the files and the joins that connect them. Single mode
  is the root itself, so such a change stays with the turn
  ([delegating](../agents/conversational-agent.md#delegating-coding-tasks)).
  Refusing needs evidence: targets the analysis did not join are separate
  groups, and the plan may still join them through the gateway. A lone
  directory target and a paired peer's delegation are not refused; a
  task's own steps, retries, and the rules below are unchanged.
- **Policy (AO2)** — `koteli_core::task_policy::decide` picks the mode from
  the task's distinct writable targets, how they are coupled, and its risk.
  Targets joined by a chain of call edges form a **group**. The first
  matching rule wins:

  | Rule | Mode | Runs as |
  |---|---|---|
  | A step of its parent's plan (`task.parent` set) | Single | one `CodeWorkerAgent` |
  | A retry after its change failed validation (`retry_feedback` set) | Single | one `CodeWorkerAgent` with every target |
  | At most one writable target | Single | one `CodeWorkerAgent` |
  | All targets form one group that cannot be ordered (a cycle, or coupling not fully known) | Single | one `CodeWorkerAgent` |

  A `tests/koteli_*.rs` target is a Tester's file ([specialist roles](#specialist-agent-roles-design)): it joins no group, and beside any other target the task runs as a coordinator whose last step is the Tester, after every other step (reason `a tester step`).
  | High risk ([AO1](#what-exists-today)) | Full Orchestrated | a worker or `CoordinatorAgent`, plus the independent review (AO7a); specialists wait for AO7 |
  | Otherwise | Small Multi-Agent | `CoordinatorAgent`, one child per step: per group, or per [ordered step](#ordered-plan-steps-design) within a group |

  The runtime retries a task only when its validated change failed softly,
  so a split task's steps have all merged by then. Its retry runs on one
  worker with every target and the failure as feedback, and asks no gateway:
  re-running every step had cost one worker per step on finished work, each
  seeing only its own files, while the failure lies in how they fit
  together. `task retry` starts a clean task, which is planned afresh.

  Coupling comes from the code graph (`CodeGraphService::target_coupling`):
  every confidently matched call edge between definitions in two target
  `.rs` files; tests and method calls matched by name alone do not count.
  It is complete only when every target is an indexed `.rs` file and the
  graph refreshed within 1 s; an incomplete coupling is recorded as
  unresolved, and a target with no edge keeps a group of its own. The
  targets' own text adds edges too (`koteli_core::reference_coupling`,
  AO2d): a Markdown link that resolves to another target, or another
  target's whole repository path, couples the two. So do imports (AO2e):
  in a `.py` file `import a.b`, `from a.b import c`, and relative
  `from .x import y` — an absolute module matching any target that ends in
  `a/b.py` or `a/b/__init__.py`, since the import roots are unknown — and
  in a `.js`/`.jsx`/`.mjs`/`.cjs`/`.ts`/`.tsx` file a relative specifier
  (`./`, `../`) in `import`/`export … from`, `require(…)`, or `import(…)`,
  resolved with those extensions and `index` files; an alias specifier
  starting `@/`, `~/`, or `#/` (the usual `tsconfig` `paths` and bundler
  roots) matches any target ending in what follows, with the same
  extensions, without reading `tsconfig`; package names (`react`,
  `@scope/pkg`) are ignored. Type-only imports (`import type … from`)
  couple like any other. In a `.go` file, the other `.go` targets of its own
  directory couple (one package shares its names without importing), and
  each imported path (`import "p"`, aliased, or in `import ( … )` blocks)
  couples to the `.go` targets of a directory that ends that path
  (`example.com/m/internal/parser` holds `internal/parser/*.go`). In a C or
  C++ file (`.c`, `.h`, `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx`,
  `.ipp`, `.inl`), each `#include "a/b.h"` couples to the target at that
  path from the file's directory or any target ending in `a/b.h`, since the
  include directories are unknown; `<…>` includes are ignored. In a Java or
  Kotlin file (`.java`, `.kt`, `.kts`), each `import a.b.C` (also
  `import static` and Kotlin's `as X`) couples to any JVM target ending in
  `a/b/C.java`, `.kt`, or `.kts`, each prefix of the name counting (a
  nested class or static member reaches its file); `import a.b.*` couples to
  the JVM targets of a directory ending in `a/b`; and the file's own
  `package` does too, since a package's classes use each other without
  importing, so one package's targets are one group, tests included. A file
  with no `package` shares the default package with the undeclared files of
  its directory. In a `.rb` file, `require_relative "x"` couples to `x.rb`
  beside it, and `require`/`load "a/b"` to any target ending in `a/b.rb`,
  since the load path is unknown. In a `.rs` file, every `crate::`, `super::`, and `self::` path,
  in `use` items (nested `{…}` groups too) and in code, couples to the
  module files it may name: each prefix of the path as `a.rs` or
  `a/mod.rs`, plus the base module's own file (`lib.rs`/`main.rs` at the
  crate root, the nearest `src` directory). This catches what the call
  graph cannot: a file that only uses another target's types
  (`use crate::parser::{Expr, Op}`). A path through another workspace crate
  that holds a target (`koteli_core::usage::Cost`) resolves the same way from
  that crate's `src`: the factory reads the `Cargo.toml` beside each `.rs`
  target's `src` directory and names the crate by its `[lib] name`, else its
  package name with `-` spelled `_`. A crate that a target crate renames
  in its `Cargo.toml` (`geo = { package = "demo-model" }` in
  `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, or a
  `[target.<cfg>]` table, or `geo = { workspace = true }` renamed in the
  root manifest's `[workspace.dependencies]`) resolves as `geo::` in that
  crate's sources only. A name the crate root's `src/lib.rs` re-exports
  resolves to where it comes from, for `krate::X` and `crate::X` alike:
  `pub use status::Health as State` sends `State` to `status.rs`, and a
  glob (`pub use task::*`) sends `TaskUsage` to `task.rs` only when that
  target declares `pub … TaskUsage`, so one name does not join every glob
  module. Found in a live run, where a new
  operator across `lexer.rs`, `parser.rs`, and `eval.rs` was split into
  three workers that could not compile without each other. The factory reads each
  file target up to 256 KiB; the edges are logged as `references=` and
  named in the report's plan line. They only join targets — finding none
  proves nothing — so the coupling stays incomplete and the gateway is
  still asked, unless the references already put every target in one
  group. Not covered: re-exports below the crate root (`runtime/mod.rs`),
  chains of re-exports, a glob module that is no target, a workspace
  whose root manifest is not the repository's, imports in other languages
  (C#, whose namespaces do not name files; Scala; Swift; …), Rails/Zeitwerk
  autoloading by constant name, aliases other than `@/`, `~/`, and `#/`, and `sys.path`.
- **Build manifests join their package (I-083 R2)** — a target named
  `Cargo.toml`, `package.json`, `pyproject.toml`, `setup.py`, `go.mod`,
  `pom.xml`, `build.gradle(.kts)`, `CMakeLists.txt`, or `Makefile` joins every
  other target under its directory (`task_policy::manifest_joins`), in
  grouping and in ordering alike, so a manifest is never a step of its own.
  WHY: a manifest and the sources it builds validate only together, and
  neither has call edges; every live run of "create a CLI" in an empty
  directory split a new crate into a `Cargo.toml` step ("no targets
  specified in the manifest") and a source step, and failed. Like
  references, this only joins targets.
- **A new Rust module joins the files that may declare it (I-084 R2)** — a
  target `D/x.rs` or `D/x/mod.rs` that the code-graph index has not read
  (`Coupling::indexed`: a new file, or one outside the index) joins the
  targets `D/lib.rs`, `D/main.rs`, `D/mod.rs`, and `D.rs`
  (`task_policy::module_joins`), and a gateway answer keeps the join; crate
  roots (`lib.rs`, `main.rs`, and the files directly in `bin/`, `tests/`,
  `examples/`, `benches/`) join no declaring file, and sibling modules stay
  apart. WHY: a new module and its `mod` declaration validate only together
  — the declaration alone fails `E0583`, the file alone is never compiled —
  and a new file has no call edges; live, a new `src/csv.rs` ran beside the
  step owning `src/lib.rs`, and one model's worker removed the declaration
  it was asked for so its step would pass. A module the index read exists
  and is declared already, so it keeps its own step and its order (a crate
  root waits for the module it calls). It only joins targets.
- **LLM gateway (AO2b)** — when a decision is unresolved and the task has at
  most 12 targets, `ApplicationBehaviorFactory` asks the task's own model one
  question (`crates/application/src/agent/policy_gateway.rs`): which targets
  must change together. A `planner` profile in `agents.toml` asks it instead
  (I-052 S3), unless that profile runs on the offline `mock` model, as the
  seeded `[agent.planner]` does on a daemon started on `mock`: then the
  task's own model answers (I-084 R1; live, a turn on a picked model sent the
  question to `mock`, which answers in prose, and a new module was split
  from the file declaring it). The task's description, criteria, constraints, and
  target paths go as untrusted data, plus the first 2,048 characters of each
  target only when the task may read, and then, since I-065, the targets'
  compiled history (project memory, Semantic World facts, recent events,
  under 16 KiB with the compiled-context header; source `gateway_context`,
  [Context Compiler](../semantic/context-compiler.md#what-exists-today))
  when the task may read and there is any. The answer is JSON — groups,
  uncertainty, rationale, recommended mode, missing information — and
  `task_policy::decide_with_answer` uses only its groups, to join the task's
  own targets; it can never add targets, split what the code graph coupled,
  or change grants or risk. An answer with high uncertainty, a malformed
  answer, a provider error, or no answer within 20 s leaves the question
  unresolved. The recommended mode is logged, never applied. Children never
  ask: the parent's plan already grouped them, so a second, different answer
  cannot re-split a group. The daemon log line `execution plan compiled`
  carries the outcome (`gateway=answered (low uncertainty, recommends
  single): …`). The factory also keeps each task's latest plan in an
  in-process `PlanLog` (bounded to 1 024 tasks), and the delegation report
  states the root's as `Plan (by the system): <mode> (<shape>), <n> steps:
  [..]; because: <rules>; gateway (its rationale is model output): …`
  (AO2c). Clients show the same decision without the gateway's rationale
  (AO2h): `list_tasks` / `get_task` carry an optional `plan` (`TaskPlan`:
  mode, shape, steps, reasons, unresolved) read from the `PlanLog`, which
  the delegation now reads instead of emptying, so plans leave it only by
  its bound; `koteli-cli task status` prints a Plan row and the TUI and GUI
  task details a Plan line, all worded by `TaskPlan::line`. Like checks,
  plans live in the daemon's memory. The tokens the question spent — answered or malformed; a
  timeout or provider error reports none — come out of the task's budget
  before its worker or coordinator is built (AO2f), so the agent runs on
  `max_tokens` minus them; a gateway that spent the whole budget leaves
  the task unbuilt ("the policy gateway spent the task's token budget").
  The log line carries `gateway_tokens`, the plan line names them, and
  the report's `Usage:` adds them (`(N by the policy gateway)`); the
  stored task keeps its declared budget. The independent review's tokens
  are recorded per task (AO2g): the reviewer keeps each answered review's
  tokens (a malformed answer too; a timeout or provider error reports
  none) in an in-process `ReviewSpend` (bounded to 1 024 tasks). **Each
  attempt gets the whole token budget** (I-083 S3, the user's choice of
  2026-12-01): earlier attempts (`TaskSpend::attempts_used`) and reviews
  are no longer taken from a retry's budget, so a task may spend up to its
  budget times its attempts, and a child its share per attempt. WHY:
  charged across attempts, one greenfield attempt on a real model spent
  158 544 of 200 000 tokens and no retry ever fit, so a task never got the
  second try its failed checks asked for. A profile's dollar `budget-usd`
  still counts every attempt and its children. A coordinator attempt's
  children are linked as each child's attempt is built (the joined step
  of a re-plan too); a worker's own sub-tasks are in its meter and count
  once. A resumed attempt gets what its checkpoint says the interrupted
  run left. The delegation report takes the
  task's and its sub-tasks' review tokens into `Usage:`
  (`(N by the reviewer)`). Not covered: questions other than coupling.
- **Execution plans (AO3)** — `koteli_core::execution_plan::compile` turns
  the decision into steps: one step with every target for Single, one step
  per group otherwise, in path order. `ApplicationBehaviorFactory`
  (`crates/application/src/agent/factory.rs`) logs the plan (`execution plan
  compiled`, with mode, shape, steps, reasons, and unresolved questions) and
  runs a one-step plan on a worker; `CoordinatorAgent` runs one child per
  step, refusing a plan whose steps do not cover each writable target
  exactly once. For `[lib.rs, parser.rs, util.rs]` where `lib.rs` calls
  `parser.rs`, the children write `[lib.rs, parser.rs]` and `[util.rs]`. The
  steps share the task's token budget (AO3b,
  `execution_plan::split_tokens`): each gets `max_tokens × its targets /
  all targets`, at least 16 000 tokens, the shares summing to the task's
  (equal when the floor cannot hold for every step); a re-plan's joined
  step gets the shares of the steps it replaces. Duration and retries stay
  per child, inside the parent's deadline. Roles, per-step permissions,
  and stop conditions beyond "a failed child cancels its siblings" wait
  for AO4, AO6, and AO7.
- **Authority (AO4)** — `koteli_core::authority::Authority::compile` gives
  each agent a role and typed grants from its task and plan: `read:**` when
  the task may read, `write:<target>` per writable target, `execute` for
  `bash`, `network` for `web`, and `spawn:implementer` for a coordinator
  (role manager) and for a worker (an implementer) whose step writes a
  directory, which the system cannot split into files. The grants expire
  at the task's deadline. The factory attaches the authority to the behavior
  it builds, the worker's repository is checked against its file grants, and
  the runtime logs `authority granted` and registers it while the agent
  runs. A child task is admitted only inside its parent's authority —
  spawn grant held, not expired, every file and tool grant held by the
  parent — and the authority is dropped when the agent ends, which revokes
  it. `ToolPermissions { read, write, bash, web }` per profile and task
  stays the input. One `approve:` grant exists, `approve:unverified-merge`
  (AO4b): `compile` never issues it, so no agent holds it; the completion
  gate's human approver does (below). Not covered: other `approve:` grants,
  grants for messages between agents, an authority object for the
  session's chat (it keeps `ToolPermissions`), and reads narrower than the
  whole workspace.
- **Sub-agents (Roadmap 4.1)** — a worker holding `spawn:implementer` gets
  the `spawn_subtask { description, targets }` tool: it hands named files
  of its own write scope to a child task, waits, and gets back the child's
  state and checks. The child gets the parent's tool permissions and brief,
  and half of what the parent's budget still holds after its own spend and
  earlier children's shares. One `koteli_core::tool_loop::TokenMeter` per
  attempt counts both for the parent's tool loop and its tool, and the loop
  stops once the parent's spend and its children's shares pass the budget,
  so the parent and all its children together never get more than the
  task's budget. A share is held, not spent: once the child ends, the
  tool gives back what the child's attempts left of it (their own spend,
  what their children still hold, and their gateway and review tokens, as
  the factory's `TaskSpend` records them), says so in its result, and the
  parent's loop and later shares may use it; a child whose spend the system
  did not record (one run as a coordinator) or that used more than its
  share gives nothing back, and its parent is not charged the excess. A spawn whose
  share would fall below 16 000 tokens (or half the budget, if that is
  smaller) is refused. The runtime ends the child no later than the parent:
  its deadline is cut to the parent's own deadline or time budget,
  whichever comes first. Handed-off files leave the
  parent's writable set (`koteli_core::handoff`): the parent may read them
  and sees the child's committed result, but its writes to them are denied,
  and a file it already wrote, or handed off before, cannot be handed off.
  Directories cannot be handed off, so a child never holds the spawn grant
  its parent did. The runtime refuses a child that would make a chain of
  parents deeper than `max_depth` tasks (`AuthorityError::TooDeep`), or an
  implementer's child past `max_children_per_task` in one attempt
  (`TooManyChildren`); both come from `[orchestration]` in `koteli.toml`
  ([configuration](../architecture/configuration.md#kotelitoml), defaults 3
  and 4) as `koteli_core::authority::SpawnLimits`. A child belongs to its
  parent's attempt: cancelling the parent, and any attempt that ends
  without a commit (an agent error, a timeout, a failed validation, a
  retry, an exhausted retry budget), cancels its unfinished children and
  theirs. A sub-agent's change does not commit on its own (I-012 S2,
  [one commit per split task](#one-commit-per-split-task-design)): once it
  passes every check, the review, and the completion gate, the workflow
  stages it (`koteli_core::staging::StagingRegistry`) and `spawn_subtask`
  writes it into the parent's overlay and change list, based on the
  versions the sub-agent changed. The sub-task ends `Merged` with a passed
  soft `Staged` check, publishes no `CommitAccepted`, and sends no
  stale-read notice; the parent's one commit lands both changes, validated
  and reviewed together, and a parent that fails lands neither, so its
  report says the staged changes were discarded. A coordinator's steps
  stage the same way (I-012 S3): once every current step merged, the
  coordinator proposes their staged changes as its own change (a step a
  re-plan superseded is left out), so one validation, review, completion
  gate, and commit cover the whole split task, and a failed step or a
  combined change that fails validation lands nothing. Without a staging
  registry (outside `kotelid`), a step commits on its own and the report
  of a task that did not merge names its files (`Committed by sub-tasks:
  …; nothing else of this task landed.`). The report reads every
  descendant through `Task.parent`, so a sub-agent's own children count
  too. Not covered: subtracting the tokens the parent has already spent
  from what its children may take.
- **Messages** — agents exchange no messages; a chat delegates through
  `run_coding_task` and receives the outcome. Humans steer workers with
  `agent.steer`.
- **State deltas (AO5)** — the chat that delegated a task is its root.
  `koteli_core::state_delta::classify` sorts each journaled event of the
  task, its sub-tasks, and the agents that ran them into progress, critical
  (task or agent failures, rejected commits, rollbacks, conflicts, denied
  approvals, failed checks), or evidence (commits, proposals, passed
  checks); the system derives every delta, so an agent's own report is
  never one. `DeltaLog` numbers them per root from the journal cursors —
  the cursor is the state version, the delegation's start cursor the base —
  and drops duplicates and reordered events. In the chat
  (`daemon/chat/coding_task.rs`) routine progress is sampled at 1 Hz and
  says how many lines it folded (`(+4 folded)`); a step (an agent's
  lifecycle change, an evidence delta, the task's completion) goes out at
  once, never folded, so a client sees each one (I-082 F10); a critical delta goes out
  at once as `critical: …`, waiting up to 1 s for room in a full channel. A
  retention gap reopens the stream at the oldest retained event, at most
  three times, with a `progress resynced` line. The tool result adds
  `Evidence (recorded by the runtime):` and `Critical events:` lines, and
  says when the journal lost events. Not covered: decision deltas (the
  plan and gateway outcome stay in the daemon log), deltas to a
  coordinator, acknowledgments, and a persistent evidence store (it waits
  for the Semantic World state).
- **Check evidence (AO5b)** — the runtime keeps each task's validation
  results from its latest validated attempt (`RuntimeSnapshot::checks`,
  in memory, as long as the task), so a retry that passed replaces the
  failed run and a workflow error clears it. The delegation report reads
  them from the same snapshot as the outcome: `Checks (run by the system):
  `UTF-8` passed, `TypeCheck` skipped (no Cargo.toml: not a Rust
  workspace)`, per sub-task when the task split. Clients read them too
  (AO5e): `list_tasks` / `get_task` summaries carry optional `risk` (above
  low), `verification` (the state from the task's checks), and `checks`
  (name, status, message), and `koteli-cli task status` prints a Risk,
  a Verification, and a `Check <name>` row each (messages on one line, cut
  at 200 characters) while `task list` adds a Verification column. Each
  sub-task shows its own; a split parent has no checks of its own, so its
  aggregate stays in the delegation report. Checks are not journaled, so
  a restarted daemon shows `-`. The TUI and GUI show the same (AO5f): a Verified column or label in their task lists, and Risk, Verification, and one line per check in their task details, all formatted by `TaskCheck::line` as the CLI is (the TUI shows at most 8 checks and counts the rest).
- **Verification** — Rust proposals are built, linted, and tested before they
  merge ([workflow](workflow.md)); in a workspace without `Cargo.toml` only
  content checks run (UTF-8, source policy, semantic), and the delegation
  report says which ran and which were skipped. Task states record
  execution (`Passed`, `Merged`).
- **Verification state (AO6a)** — `koteli_core::verification::assess`
  derives a task's state from its recorded checks alone: none →
  `UNVERIFIED`, any failed → `FAILED`, all passed → `VERIFIED`, none failed
  but a recorded `ReviewDispute` (a contested review finding) →
  `CONFLICT` (I-033 S3), else a skipped one whose run timed out (a check
  that gave no verdict) → `UNKNOWN` (I-033 S2), else some skipped →
  `PARTIAL`; a task with sub-tasks takes the weakest of
  every current descendant's and, unless its sub-tasks took all its
  targets (a coordinator's steps do) and none of them staged its change,
  its own, which the report's
  `Checks` line then lists under the task's targets
  (`FAILED` < `CONFLICT` < `UNVERIFIED` < `UNKNOWN` < `PARTIAL` <
  `VERIFIED`). The runtime logs
  `task verification` per validated attempt, and the delegation report
  puts the state in a merged headline and a `Verification (by the
  system):` line naming failed and skipped checks. A high-risk task that
  merged below `VERIFIED` gets a warning, and the report says which
  acceptance criteria the system checked and which it did not. A merged
  task whose committed file changed since reads as `STALE` when it is read
  (`TaskService`, from the files and hashes its record keeps; I-033 S4). Not
  covered: clients showing the state, and
  re-evaluating the mode.
- **System-checked criteria (AO6, I-032 S2)** — a criterion whose whole
  text is `test: <name>` is checked by the system at every risk level
  (`koteli_core::criteria`). After `Tests` passed,
  `CommandValidationPipeline` lists the suite with `cargo test --workspace
  --quiet --no-fail-fast -- --list` and `--list --ignored` in the same checkout, sandbox, and time
  limit. The criterion is met when a listed test's full path is the name or
  ends in `::<name>` and that test is not ignored, nor one of the tests
  `Tests` passed over because they failed without the change too (I-085
  S2). The outcomes form one
  soft `Criteria` check: any unmet criterion fails it, so the change is
  rejected and the retry gets the reason; otherwise any criterion the
  system could not check (`Tests` failed or did not run, the listing
  failed, no checkout) skips it, which gives `PARTIAL`; otherwise it passes.
  A task with no checkable criterion gets no `Criteria` check. Other
  criteria stay prose. `file: <path>` and `no file: <path>` (I-032 S3) hold
  when the path exists, or not, in the same checkout with the change
  applied; the path must pass `validate_workspace_path`, and a path that
  runs through a link is left unchecked. `pub: <file>::<item>` holds when
  that Rust file declares a public, non-test item whose path in the file
  (inline modules, owning type, name) is `<item>` or ends in `::<item>`; it
  is read through `koteli_core::criteria::PublicItems`, which the daemon
  fills with `RustPublicItems` over `koteli-semantic`, so the pipeline that
  holds the checkout decides every form into one `Criteria` check (the
  design's wrapper pipeline was not needed). These three do not wait for
  `Tests`. The `run_coding_task` description teaches every form. The
  independent review (AO7a) leaves these criteria out (I-032 S4).
- **Claims per criterion (I-070 S2)** — `koteli_core::claims` derives one
  claim per acceptance criterion for each validated attempt, recorded by
  the reviewing pipeline as the `Claims` check for every task with
  criteria, reviewed or not: `proven` when its `Criteria` form is listed
  met, or when a Rust file the change writes holds `fn criterion_<n>_…`
  (n: its number in the brief, from 1) and `Tests` passed; `refuted` by a
  grounded `unmet` (its quote shown) or an unmet form; `reviewed` when the
  reviewer found it met; else `unchecked`. The check always passes and
  `verification::assess` ignores it, so the state is unchanged; every
  client shows it as `recorded (1 proven, 1 unchecked): …` rather than
  `passed`, since it judges nothing (I-082 F7); it becomes
  `check` evidence like every recorded check. The report leaves it out of
  the checks line and lists the claims merged across the current
  sub-tasks (a refutation outranks a proof, a proof a review) under
  `Claims per acceptance criterion`. A Tester step with criteria is told
  the naming and given the criteria numbered.
- **The falsifier (I-070 S3)** — after a review's findings are grounded,
  the delegator's prose criteria whose claim is only `reviewed` (found met,
  no passing check proves them) go to the review's model once more, under
  `FALSIFIER_PROMPT`: refute each with one quoted line of a changed file
  after the change, else say met. The answer is parsed and grounded by the
  review's rules; a grounded refutation turns that finding `unmet` (reason
  `falsifier: …`), so the `Review` check fails softly, the retry gets the
  quote, the implementer may dispute it, and the claim reads `refuted
  (falsifier quotes …)`; an ungrounded one is ignored. No request when no
  criterion is only reviewed. Its tokens and usage are added to the
  review's; a timeout, failure, or unreadable answer leaves the review as
  it was, with a note.
- **Completion gate (AO6b)** — between an accepted validation and the
  commit, the workflow asks `koteli_core::completion_gate::CompletionGate`
  about a task whose checks assess below `VERIFIED` when its risk is high or
  its plan's complexity score is at least `HUMAN_REVIEW_SCORE` (0.80, read
  from the plan log through `TaskScores`;
  [model router](../operations/model-router.md#above-080)). The daemon's
  gate (`ChatApprovals`) asks the human whose chat delegated the task, or
  its parent for a sub-task, through that turn's confirmation channel: a
  `merge_unverified` confirmation naming the risk factors or the score and
  its factors, and the skipped or failed checks. An allow (including `ask --yes`) merges and records a
  passed `CompletionGate` result naming the approver, which never raises
  the verification state; a deny, 300 s without an answer, or no human to
  ask — a `task retry` of a delegated task, or a delegation whose chat has
  ended — records a failed one and discards the change as a fatal
  validation failure; the result names the score when the score asked.
  `VERIFIED` changes, and lower-risk ones scoring below 0.80, are never
  asked about. Not covered: approvers other than the delegating human, and
  approving anything but this merge.
- **Adaptation (AO6c)** — the policy decides once, when the task's behavior
  is built, and the gateway is asked at most once per task. One runtime
  re-evaluation exists: when a split task's sub-task fails and its recorded
  failed checks name another step's target (`koteli_core::re_evaluation::missed_coupling`;
  a refused completion gate never counts), the coordinator re-plans once —
  the failed and named steps' targets run as one joined sub-task, the named
  unfinished siblings are cancelled, and unrelated steps keep running. The
  daemon logs `plan re-evaluated`, and the delegation report marks the
  replaced sub-tasks `superseded`, leaves them out of the verification
  state and the checks line, and adds `Plan re-evaluated by the system: …`.
  A second trigger is new risk (AO6d): before a change commits, the
  workflow re-assesses the task's risk with the paths it wrote
  (`task_risk::assess_changes`), so a change under a directory target
  (`src/`, only a broad scope) that writes `src/auth/session.rs` or a
  migration is validated, reviewed (on its specialist checks), and gated
  as high-risk. The daemon logs `changed files raised the task's risk`,
  and the delegation report's risk line adds that the written files made
  it high-risk. A committed change leaves the stored task at its declared
  risk; a rejected one (review, gate, or another check) keeps the raised
  risk on the task (`task risk raised by its rejected change`), so the
  retry is reviewed, gated, and routed to a model at it and `task status`
  shows it. A stored risk never drops.
  A third trigger is no progress (I-034 S2): before a retry, when the
  attempt just rejected and the one before it failed the same checks with
  the same messages on the same model (`re_evaluation::no_progress`; reads
  gone stale and a refused gate never count), the runtime stops retrying
  and ends the task `RetryExhausted`. The daemon logs `retries stopped: no
  progress`, `task status` shows `FAILED (retries stopped early: attempts
  1 and 2 failed the same checks the same way)` (derived from the recorded
  attempts, so it survives a restart), and the delegation report adds
  `Retries stopped by the system: …`. An `escalate` chain changes the
  model, so it is used up first. A hard check's failure is fatal and was
  never retried, so only soft failures (tests, review, criteria) reach it.
  A fourth is budget (I-034 S3): once a worker's attempt has spent 80 %
  of its token budget (`BUDGET_WARNING_PERCENT`, counted after each round
  of tool results), its next model turn gets one message saying what it
  spent of the budget and to write its change now; the daemon logs
  `budget warning sent`. The budget is the one the tool loop enforces, so
  a resumed attempt counts against what it has left. Whether a model acts
  on it is not measured offline. When the budget runs out after the
  attempt wrote a file, the change so far goes to validation as the
  attempt's output instead of being discarded (I-083 S12, the user's
  choice): the daemon logs `token budget ran out; the change so far goes
  to validation`, and a failed check retries as any other. An attempt
  that wrote nothing still fails on Budget.
  The same trigger refuses a retry the budget cannot cover (I-034 S4):
  before a retry is queued, when the time the task has left is less than
  its cheapest attempt took to the end of its workflow, human waits aside
  (`re_evaluation::cheapest_attempt_time`), the runtime fails the task
  with `BudgetExceeded { kind: Duration }`, the attempt recorded `failed
  (budget)` and the daemon logging `retry refused: the budget cannot cover
  another attempt`. Tokens no longer refuse a retry: since I-083 S3 each
  attempt gets the whole token budget (see AO2g above), and the factory's
  token check (`TaskSpend::cheapest_attempt`) was removed. A resumed
  attempt is exempt: it continues the interrupted one with what that one
  left.
  Not covered: escalation to Full Orchestrated, splitting a Single task,
  widening targets, asking the human mid-task, and more than one re-plan
  per task.
- **Independent review (AO7a)** — after every validation check accepted a
  high-risk change, or an elevated-risk change whose brief states
  acceptance criteria (I-011; `reviewer::reviews`), `ReviewingPipeline` asks the task profile's model, in a
  context of its own (the task's words, numbered criteria, constraints, and
  each changed file after and before, then, under `kotelid` with an on-disk
  task repository, that directory's `AGENTS.md` read for each review as
  untrusted data through the
  [chat turn's loader](../agents/conversational-agent.md#project-instructions)
  (I-018 S2), compiled since I-060 S4 under one budget from the reviewer
  model's window with the changed files' project memory, Semantic World
  facts, and recent events (I-068) after a compiled-context header
  ([Context Compiler](../semantic/context-compiler.md#what-exists-today));
  never the implementer's reasoning),
  to rate each criterion `met`, `unmet`, or `unclear` as JSON
  (`koteli_core::review`). An `unmet` that quotes no line of the changed
  file it names counts as unclear; a grounded one fails the `Review` check
  softly, so the commit is rejected and the implementer's next attempt gets
  the finding as retry feedback. A passed or skipped review (timeout,
  provider error, malformed answer, no criteria) never moves the
  verification state; the report calls it an independent model review, not
  verification. When `agents.toml` has a `reviewer` profile (AO7b) the review
  runs on its provider and model, else on the profile its risk routes to
  (`low-risk`, `elevated-risk`, or `high-risk` when declared, see
  [configuration](../architecture/configuration.md)) or the implementer's
  model, and its recorded
  message ends `reviewed by …` naming which; a `reviewer` profile that fails
  to resolve skips the review instead of falling back. Its tokens count
  against the task's budget (AO2g, see AO2 above). The review also
  carries specialist checks the system writes from the risk factors
  (AO7c, `review::specialist_checks`), numbered after the delegator's
  criteria: a security-sensitive target adds `[security]` checks (no
  secret, password, token, or key written into source, logs, or errors;
  authentication and authorization not removed or weakened), a
  persisted-format target a `[persisted format]` check (data written
  before stays readable). They are judged and grounded like criteria, so a
  grounded unmet one is sent back to the implementer, and a high-risk task
  without criteria is still reviewed on them. An elevated-risk change has
  no such factors, so its review covers its criteria alone, and one
  without prose criteria is not reviewed. A criterion the system checks
  itself (System-checked criteria above) is never sent to the reviewer, so
  an elevated-risk change whose criteria are all checkable is not reviewed
  (I-032 S4) (a skipped review would lower its
  verification for nothing); a low-risk change is never reviewed. The
  delegation report says "the files the change wrote made it high-risk"
  only for a gate or a review its declared risk would not have had. Not covered: specialist
  implementers, a different model or prompt per specialist, user-defined
  checklists, prover/falsifier pairs, conflict resolution beyond review
  disputes.
- **Review disputes (Roadmap 4.2, AO7d)** — after a review found criteria
  unmet, the implementer's next attempt gets the `dispute_review` tool
  (`koteli_agents::DisputeReview`), and only then. A dispute names one of
  those criteria and quotes the line of its change that meets it, with a
  one-sentence claim. The system keeps it in `koteli_core::dispute::DisputeLedger`
  and decides what it counts for: a criterion the last review did not find
  unmet is refused, each criterion is disputed once per task, and a dispute
  whose quote is not a line of a changed file is not weighed (the retry
  feedback says so). The next review sees each weighed dispute beside the
  change — a claim the system checked against the change, not the
  implementer's reasoning — and may concede. When it still finds the
  criterion unmet on a quoted line, both sides stand on the change: the
  finding no longer sends the change back; instead a skipped
  `ReviewDispute` check quotes both lines, so the change is `CONFLICT`
  (I-033 S3). For
  a high-risk change the completion gate then asks the delegating human,
  whose question quotes the dispute. An elevated-risk change merges at
  `CONFLICT` without a question, and the check says no human is asked, so
  the report's quoted sides are what the delegating chat reads (I-011).
  For a high-risk change, allow merges it, deny or no human discards it, and the gate
  check records the decision. A worker checkpoint keeps the task's dispute
  state as of its last completed turn, so a worker resumed after a daemon
  restart is offered `dispute_review` for what is still open and refused a
  criterion already disputed. Not covered: voting among more than two
  agents, an LLM judge, and disputes between sibling sub-tasks.
- **Asking the delegating human mid-task (AO6, I-041 S2)** — a worker whose
  task reaches a delegating human (the completion gate's lookup: the task
  or its parent registered by a running delegation) gets the `ask_human`
  tool (`koteli_agents::AskHuman`). The question goes to that turn as a
  `ConfirmRequest` named `ask_human`; a typed reply (`AskAgent`) is the
  answer, a deny is `declined`, an allow with no text `approved`, and
  expiry, no client, or the turn ending `unanswered`. Only a typed answer
  reaches the model as an answer; every other reply tells it to decide and
  say what it assumed, and fails nothing. The system holds the limits: 2
  questions per task across its attempts, a question of at most 2,000
  characters, an answer cut at 16 KiB, and a wait of at most 300 s
  (`CONFIRMATION_TIMEOUT`), queueing behind another prompt of the turn
  included. The wait runs on the attempt's wait clock, so it is not charged
  to the deadline and counts in the attempt's `human_wait`. Each attempt
  records its questions (`AttemptTiming::questions`, kept in the task
  record), and `task status`, `get_task` (`questions` on each attempt), and
  the TUI and GUI task details show them; the daemon logs `worker asked the
  delegating human` and `the delegating human's reply`. A reply is not a
  security decision, so the audit trail does not record it. Not covered: a
  typed reply from the GUI, the dashboard, or `koteli-cli ask` (they reach
  the no-answer path), and sub-tasks two levels below the delegated task
  ([design](#asking-the-delegating-human-mid-task-design)). Without waiting
  (I-072 S2): `ask_human {"question": …, "wait": false}` reserves a
  question and returns at once (`Asked without waiting: the human's answer
  joins a later turn; …`), the ask running in the attempt's
  `BackgroundAnswers`; the worker works on, so the deadline does not move,
  and the reply joins its next model turn after it arrives as `Answer to
  the question you asked without waiting ("<question>"): <the reply text>`.
  One question is pending at a time (another is refused and spends none).
  A worker that answers while its question is pending waits for the reply
  on the wait clock and gets one more turn with it. The ask belongs to the
  attempt and is aborted when the attempt ends, which withdraws the
  question; it stays counted ([design](execution-runtime.md#tools-without-waiting-and-steering-across-a-restart-design-i-072)).

## One commit per split task (design)

**Accepted by the user 2026-11-11 (I-012 S1), with the three recommended decisions; built for implementer sub-tasks by I-012 S2 and for coordinator steps by I-012 S3.** A delegated task that
splits lands all at once or not at all: no sub-task's change reaches the
project unless the task it belongs to commits. Today the authority
protocol leaves this out ([What exists today](#what-exists-today):
"children commit to the base repository on their own").

### Evidence

- **Each sub-task commits to the project on its own.** A worker's
  overlay is a `WorkspaceRepository` over the project
  (`crates/application/src/agent/repository_scope.rs:34`); its
  `commit` forwards to the base (`crates/core/src/repository.rs:681`).
  The workflow driver checks the attempt's reads against the project
  (`crates/infrastructure/src/workflow.rs:133`), validates, and commits
  to it (`workflow.rs:243`). A sub-task's attempt takes the same path,
  so its change lands when it passes, before its parent has finished.
- **The parent is told so.** `spawn_subtask` returns "its changes are
  committed and readable now" (`crates/agents/src/worker/spawn.rs:263`);
  the parent reads them through its overlay from the project.
- **A failed parent leaves them behind.** A parent attempt that ends
  without a commit cancels its unfinished children, but a merged child
  keeps its commit; the report says "Committed by sub-tasks: …; nothing
  else of this task landed."
  (`crates/application/src/daemon/chat/coding_task/report.rs:527`).
  A parent's retry starts from a project that already holds the
  children's work.
- **The parent's checks never see the whole change.** The parent's
  validation and independent review cover only the files it wrote; each
  child was validated against the project without the parent's
  uncommitted edits, so a child that depends on them is validated
  against a tree that never exists.
- **Commits notify readers at once.** Each commit publishes
  `CommitAccepted` and `TaskStale` notices to running tasks that read a
  changed file (`crates/core/src/runtime/outcome.rs:427`, `:451`), so a
  child's commit already reaches other tasks while its parent may still
  fail.
- **Coordinator steps behave the same.** A coordinator's steps are
  child tasks (`crates/agents/src/coordinator.rs:235`) that commit one by
  one; the coordinator has no overlay of its own.
- **What stays safe today.** A queued task whose targets overlap a
  running task's, outside its own ancestry, waits for it
  (`crates/core/src/scheduler.rs:298`), so no other task writes a
  handed-off file meanwhile; chat turns still can.
- **A worker checkpoint stores its staged files.** `save_checkpoint`
  writes the change tracker's current changes and the handed-off paths
  (`crates/agents/src/worker/events.rs:316`); the checkpoint denies
  unknown fields (`crates/core/src/execution/checkpoint.rs:23`).

### Options

| Option | For | Against |
|---|---|---|
| A. A sub-task's overlay sits on its parent's overlay; its commit lands in the parent's overlay | Children read the parent's uncommitted edits and are validated on the tree that will land; nests to any depth; the parent's commit validates and reviews the whole change | Reads checks, pins, and validation must run against the parent's overlay instead of the project; the most code; a child's view moves while the parent writes other files |
| B. A sub-task's accepted change is staged: the workflow validates it as today but does not commit; `spawn_subtask` writes it into the parent's overlay | Closes the gap with the least change: the child's path is today's up to the commit; the parent's commit validates and reviews the whole change; a checkpoint keeps staged files with no schema change | Children still validate without the parent's uncommitted edits (as today); a parent that fails throws its children's work away, and its retry runs them again |
| C. Keep per-child commits; on parent failure, restore the files its children committed | No change to how work flows | The project holds a half-change while the parent runs, visible to the user, chat turns, and other tasks, which were already told; a restore can erase a later chat edit to the same file, or must refuse and leave the half-change; a crash between the two leaves it for good |
| D. Leave it; say it more loudly in the report | Nothing to build | The integrity gap stays |

### Recommended shape (option B, implementer sub-tasks first)

1. **Staging.** The workflow driver gains a mode for a sub-task whose
   parent is a worker: every check, the review, and the completion gate
   run as today, then it returns the validated changes instead of
   committing them. No `CommitAccepted` and no stale-read notices: nothing
   reached the project.
2. **Into the parent's overlay.** `spawn_subtask` writes the staged
   changes into the parent's overlay, past its hand-off refusal (the
   system writes them, not the parent), and tells the parent "its changes
   are staged in your work and land with your commit". The files stay
   handed off: the parent still may not write them.
3. **The parent's commit is the task's.** The parent's workflow sees its
   own and its children's files together: one stale-read check, one
   validation, one review, one completion gate, one commit. The risk
   re-assessment covers the children's files too, so a child that wrote a
   security-sensitive file makes the whole change high-risk.
4. **A failed parent lands nothing.** Its overlay, with the staged
   children's work, is discarded; the report says nothing of the task
   landed, and the "Committed by sub-tasks" line goes away for staged
   children. A retry starts from the project as it was.
5. **Task states stay.** The sub-task ends `Merged` as today, with a
   check or report line saying it was staged into its parent, so no
   persisted or wire state changes. Whether `Merged` should read
   differently is a decision below.
6. **Coordinator steps later.** They need an overlay for the
   coordinator and a final validation of every step together; a second
   slice, once the first is measured.

First build slice, observable acceptance: a scratch daemon where an
implementer hands a file to a sub-task that passes, then the parent fails
validation on its own file. The project's files are unchanged, the
journal holds no `CommitAccepted` for the sub-task, and the report says
nothing landed. The same task with a passing parent lands both files in
one commit.

### Constraints

- No new dependency, no persisted schema change: staged files enter the
  checkpoint as the parent's staged files, which it already stores.
- An added event variant, if one is needed, is additive: clients skip
  variants they do not know ([event system](event-system.md#versioning)).
- The parent's authority already covers what it handed off, so its
  commit stays inside its grants.
- Atomic means "lands all or nothing" within a running daemon; a commit
  is not crash-atomic across files today
  ([security model](security-model.md)), and this does not change that.

### Unknowns

- How often a parent fails after a child passed, and what re-running
  children costs on a retry; the offline benchmark can count it.
- Whether a parent resumed from a checkpoint after a restart keeps its
  staged children's files and their hand-off as the evidence above
  suggests; the build slice must show it.
- Whether children need option A's view of the parent's uncommitted
  edits; that is a separate defect today, and B neither fixes nor worsens
  it.

### Decisions (accepted 2026-11-11)

1. Option B for implementer sub-tasks first, coordinator steps in a
   later slice (recommended), or A, or both kinds at once.
2. A staged sub-task ends `Merged` with a line saying it was staged
   (recommended, no state change), or a new state, which is a wire and
   persisted change.
3. A failed parent's retry re-runs its children (recommended, simple), or
   keeps staged work whose reads still hold.

## System-checked acceptance criteria (design)

**Accepted by the user 2026-11-18 (I-032 S1), with the four recommended decisions; `test:` and the `Criteria` check built by I-032 S2, `file:`, `no file:`, and `pub:` by S3, the review leaving them out by S4 ([What exists today](#what-exists-today)).**
The aim is completion integrity ([Integrity and verification](#integrity-and-verification)) at
every risk level. When an acceptance criterion names something koteli can
check itself, koteli checks it after validation, and the result counts
toward the task's verification state. Today only a model reads criteria,
and only for some tasks.

### Evidence

- **Criteria are free text.** `run_coding_task` takes
  `acceptance_criteria` as up to 8 strings of up to 512 bytes, described
  as "checkable statements", with the example
  `parse returns Err on empty input`
  (`crates/application/src/chat_tools/coding_task.rs:29`, `:76`). They
  are stored as `TaskBrief::acceptance_criteria: Vec<String>`
  (`crates/shared/src/task.rs:138`), which the daemon's task creation also
  takes (`crates/application/src/daemon/tasks.rs:44`). Workers see them in
  their context (`crates/agents/src/worker/context.rs:561`).
- **Only a model reads them, and only for some tasks.** `reviewer::reviews`
  sends a high-risk change, or an elevated-risk change with criteria, to a
  model. It never sends a low-risk change
  (`crates/application/src/agent/reviewer.rs:400`). The model rates each
  criterion and specialist check (`checks_for`, `:420`). A delegation of a
  high-risk task without criteria is refused
  (`crates/application/src/daemon/chat/coding_task.rs:1156`).
- **Criteria never move the verification state.** `verification::assess`
  ignores a passed or skipped `Review` check, so only a grounded `unmet`
  counts (`crates/core/src/verification.rs:91`). The same function
  returns `VERIFIED` when every recorded check passed, whatever the
  criteria say. The report then says the criteria "were not checked by
  the system" or "were reviewed by an independent model, which is not
  verification"
  (`crates/application/src/daemon/chat/coding_task/report.rs:659`).
- **What validation already runs.** `CommandValidationPipeline` runs
  UTF-8, `TypeCheck`, `Lint`, `SourcePolicy`, `Tests` (`cargo test
  --quiet`, a soft check), and `Semantic` in a materialized checkout of
  the project with the change applied, in the container when one is
  configured (`crates/infrastructure/src/validation.rs:667`). In a
  non-Rust project the cargo checks are skipped. With `--quiet`, a passing
  `Tests` run prints no test names, so today nothing records which tests
  ran. Any failed check rejects the change, hard or soft
  (`ValidationReport::accepted`, `crates/core/src/validation.rs:209`), and
  the retry gets the check's message.
- **Public items can be read from a written file.** `retry_measure`
  extracts a file's `Public` non-test items with `koteli-semantic`, from
  its content before and after the change
  (`crates/application/src/agent/retry_measure.rs:33`, I-031 S5).
- **No recorded run used criteria.** The replay task set delegates with
  `criteria: Vec::new()`
  (`crates/application/src/daemon/chat/coding_task/benchmark/history.rs:271`).
  The offline set states only prose criteria, such as
  `a session older than an hour is rejected`. So there is no sample of
  what real delegating models write.

### Options

| Option | For | Against |
|---|---|---|
| A. Typed criterion kinds, as a new optional field in the `run_coding_task` schema and in `TaskBrief` | Unambiguous, and checked when the task is delegated | A tool-schema, persisted, and task-creation wire change (ask first). Criteria would live in two places, and worker and reviewer contexts would change |
| B. A few fixed forms inside today's criterion strings (`test: …`, `file: …`), listed in the tool description | No wire or persisted change. Worker, reviewer, and report all see the same text. A malformed form stays prose | The convention lives in prose: a typo goes unchecked (the report says so), and the delegating model has to learn the forms |
| C. Recognize checkable intent in free prose ("test X passes", "returns Err") | Nothing for the delegator to learn | It is guessing: no pattern maps the tool's own example, and a misread criterion gives a false `FAILED` or `VERIFIED` |
| D. Leave criteria to the model, and extend the review to low-risk changes | The criteria wording stays unchanged | A model call on most delegations, which the owner refused at I-011. A rating is an opinion, not evidence |
| E. A command form (`run: <command>`) whose exit code decides | Very general | The delegating model picks command lines that run in the checkout, possibly outside a container. That widens a security boundary beyond `Tests`, which runs only `cargo test` |

### Recommended shape (option B)

1. **The forms.** A criterion counts as checkable when its whole text
   matches one of these forms. Anything else stays prose.
   - `test: <name>`: a Rust test whose full path is `<name>`, or ends in
     `::<name>`, exists and is not ignored, and the `Tests` check passed.
   - `file: <path>` and `no file: <path>`: the path exists, or does not
     exist, in the project with the change applied. The path goes through
     the project path policy ([security model](security-model.md)).
   - `pub: <file>::<item>`: after the change, the Rust file declares a
     public, non-test item named `<item>`. This is read the way
     `retry_measure` reads public items.
2. **One `Criteria` check.** It is a soft check, like `Tests`, recorded
   with the other checks. Its message names each checkable criterion and
   its result. If any criterion is unmet, the check fails, the change is
   rejected, and the retry gets the message. If a criterion could not be
   checked (`Tests` skipped, a non-Rust project), the check is skipped,
   which gives `PARTIAL`. If every criterion is met, the check passes. A
   task with no checkable criteria gets no `Criteria` check, so its state
   is the same as today. This runs at every risk level, because it costs
   no model call.
3. **Where it runs.** `test:` runs in the `Tests` check's checkout, in the
   same sandbox or container and time limit, after `Tests` passed. It adds
   one `cargo test --quiet -- --list` and one with `--ignored`, both
   against the build `Tests` just made. `file:` and `pub:` run in a
   wrapper pipeline in `koteli-application`, the way `ReviewingPipeline`
   wraps validation. Parsing the forms and mapping the results to a check
   belong in `koteli-core`, which does no I/O.
4. **The reviewer reads only prose.** Criteria the system checked are
   left out of the review. An elevated-risk change whose criteria are all
   checkable is not reviewed.
5. **No `test:` for code that does not exist yet** (I-083 S6, the user's
   choice of 2026-12-02). When none of a delegation's targets exists, each
   `test: NAME` criterion becomes prose ("a test such as NAME covers this
   …"), which the system does not check (`coding_task::tests_as_prose`).
   WHY: live, the chat model named tests of a crate it had not written,
   the worker named its tests otherwise, and every attempt failed
   `Criteria` over names. `file:`, `no file:`, and `pub:` stay checkable.
5. **The report and the tool say so.** The report replaces "were not
   checked by the system" with what was checked and what was left to a
   model or to the reader. The tool description lists the forms with one
   example each.

Build slices, each with its own acceptance:

- **S2**: `test:`, the `Criteria` check and its state mapping, the report
  line, and the tool description. On a scratch daemon with the
  live-check stub, `test: <a test the stub writes>` shows `Criteria`
  passed in `task status`, and a name no test has shows it failed, with a
  retry.
- **S3**: `file:`, `no file:`, and `pub:`, each seen met and unmet in
  `task status`.
- **S4**: the reviewer leaves system-checked criteria out, and an
  elevated-risk change with only checkable criteria is not reviewed.

### Constraints

- No new dependency, and no wire or persisted change: criteria stay
  strings, and `Criteria` is one more recorded check.
- No model judgment: every check is a lookup in the change or a `cargo`
  run that validation already allows.
- A path in a criterion is read, never written, and stays inside the
  project's path policy.

### Unknowns

- Whether real delegating models write the forms when the tool
  description asks for them. No recorded run used criteria (see
  Evidence), so the first real run after S2 is the evidence.
- The exact output of libtest's `--list` across a workspace, with doc
  tests and ignored tests. S2 must pin it with a test on a real cargo
  project.
- How long the two `--list` runs take on a large workspace. They reuse
  `Tests`' build, but they start every test binary.
- Whether criteria for non-Rust projects need a form of their own beyond
  `file:`. That depends on the open question below about non-code checks.

### Decisions (accepted 2026-11-18)

1. Option B (recommended) or A. A would need its own yes as a wire
   change ([compatibility](../../.agents/rules/compatibility.md)).
2. When some criteria stay prose and unchecked, either the state stays
   as today and the report names them (recommended), or any unchecked
   prose criterion holds a task at `PARTIAL`. That second choice would
   lower every task with a prose criterion, including every high-risk
   one.
3. Either an unmet criterion rejects the change so the retry can fix it
   (recommended), or it is only reported.
4. Which forms: `test:`, `file:` and `no file:`, and `pub:`
   (recommended), with no command form (E).

## Claims and adversarial verification (design, I-070)

**Accepted by the user 2026-11-28 (I-070 S1), with every recommendation below. Decisions 1–4 built by S2, the falsifier (decision 5) by S3 on the review's model ([What exists today](#what-exists-today)); the optional `falsifier` profile is deferred: a check records one model call, so a second model needs a persisted change.**

### Evidence

- Criteria in a fixed form (`test:`, `file:`, `no file:`, `pub:`) are
  checked by the system in the `Criteria` check (I-032,
  [above](#system-checked-acceptance-criteria-design)); a prose criterion is
  read only by the reviewer, whose verdict is a decision, never evidence
  (`verification::assess` ignores a passed `Review`).
- The tester step (a coordinated task's last step) writes integration tests
  "of the task's acceptance criteria", but nothing links a test to a
  criterion, so a passing `Tests` check proves no particular one.
- The report says, for the task as a whole, that criteria "were reviewed
  by an independent model, which is not verification"; nothing says, per
  criterion, what holds.
- A `met` verdict needs no quote; only an `unmet` must quote the change.

### Decisions

1. **A claim per criterion**, derived by the runtime for the task's last
   attempt, one of: `proven` (its `Criteria` form passed, or a test named for
   it is in the change and the `Tests` check passed), `refuted` (a grounded
   `unmet`, from the reviewer or the falsifier), `reviewed` (the reviewer
   found it met and the falsifier could not refute it), `unchecked`.
2. **Naming a criterion's test.** The tester step is told to name each
   test after the criterion it covers, `criterion_<n>_<anything>` (n: its
   number in the brief, from 1); a claim is proven when the change adds a
   Rust test function whose name starts so and the `Tests` check passed (no
   output parsing: a passing `Tests` run passed every test). Other tests
   prove nothing in particular.
3. **Where claims go.** The task's report gains a `Claims` block, one line
   per criterion (`1. proven — tests/koteli_…rs::criterion_1_rejects_empty`,
   `2. reviewed`, `3. unchecked`); each claim is also kept as evidence of kind
   `check` (statement `claim <n> <state>: <criterion>`), so no new evidence
   kind and no format change.
4. **Verification.** Unchanged in kind: a refuted claim fails the review
   softly (the attempt retries with the finding); when every criterion is
   proven, the report no longer says the criteria were unchecked or only
   reviewed. A `reviewed` claim never counts as proof.
5. **The falsifier.** After a review finds criteria met, one more request
   to the reviewer's model (or a `falsifier` profile when configured) lists
   the met criteria that are not proven and asks for each a refutation:
   the file and a quoted line of the change that breaks it, or none. A
   refutation is grounded by the reviewer's rule (the quote must be a line
   of a changed file) and turns that criterion `unmet`; an ungrounded one is
   ignored. At most one falsifier request per review, only when a met
   criterion is unproven; its tokens count toward the task like the review's.

### Decided

Decisions 1 to 5, accepted 2026-11-28. No config key beyond the optional
`falsifier` profile name; no persisted or wire change (claims reuse
evidence kind `check`).

## Re-evaluation from progress and budget (design)

**Accepted by the user 2026-11-18 (I-034 S1), with the recommended decisions; P built by S2, B1 by S3, and B2 by S4 ([What exists today](#what-exists-today)).**
The aim is the [runtime adaptation](#runtime-adaptation) rule that the
mode, and how a task spends what is left, is re-evaluated "as progress
… changes it". Today a task changes course on two triggers only (AO6c's
missed coupling and AO6d's new risk, [What exists today](#what-exists-today)),
and nothing reads progress or what is left of a budget.

### Evidence

- **Retries.** The runtime retries only a non-fatal validation failure
  (`handle_task_failure_as` in `crates/core/src/runtime/outcome.rs`),
  up to `budget.max_retries`, adding the checks' reasons to
  `task.retry_feedback`; past it the task ends `RetryExhausted`. Nothing
  compares one attempt's failure with the last.
- **What each attempt records.** `AttemptTiming`
  (`crates/core/src/runtime/timing.rs`) keeps the attempt's agent,
  workflow, and human-wait times, its checks, its outcome
  (`AttemptOutcome`, with a `FailureKind` for a failure), its model usage
  (`AttemptUsage`: calls, input and output tokens), and its stale reads.
  The task record persists all of it, so the attempts' checks survive a
  restart. A rejected change's size and API break are measured for the
  retry's complexity score (`RejectedChanges`, in memory only;
  [model router](../operations/model-router.md#what-exists-today)).
- **Budgets.** The time budget spans all attempts: the clock starts at
  first dispatch and a retry keeps it (`dispatch.rs`,
  `remaining_task_time`). The token budget is enforced per agent run by
  the tool loop (`max_total_tokens`; going over is
  `TaskError::BudgetExceeded { kind: Tokens }`, which is not retried), and
  the factory charges earlier attempts, the policy gateway, and earlier
  reviews against it before each attempt, refusing one whose budget is
  already spent (`ApplicationBehaviorCreationError::SpentBudget`). A
  profile's `budget-usd` is priced the same way
  ([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
  No agent is told how much it has left while it runs.
- **Model escalation exists.** A profile's `escalate` chain already moves
  each rejected attempt's retry one link up, to a stronger profile; the
  last profile in the chain keeps the remaining retries
  ([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
  So "escalate when an attempt fails" is built as configuration; what no
  rule decides is when retrying the same way has stopped helping.
- **Plans per attempt.** The factory recompiles the plan for every
  attempt (`build_behavior`, `execution_plan_and_coupling` in
  `crates/application/src/agent/factory.rs`), asking the policy gateway
  only when the rules leave coupling unresolved. The coordinator re-plans
  at most once (`re_planned` in `crates/agents/src/coordinator.rs`).
- **Real runs.** The two recorded real-model runs retried 0 and 1 tasks
  ([2026-11-14](#recorded-run-2026-11-14-task-set-2),
  [2026-11-17](#recorded-run-2026-11-17-task-set-2)): attempts failed
  first on the provider or the agent. But 3 and 7 attempts went over the
  200 000-token task budget, and the first run's attempts record only
  their failure class, so whether they had written anything is unknown.

### Triggers considered

| Trigger | Decided from | False positives | Evidence |
|---|---|---|---|
| **P, no progress**: two consecutive rejected attempts on the same model failed the same checks with the same messages | the attempts' recorded checks and the model each ran on (`AttemptUsage.model`), both persisted | a message that differs only in a timestamp or path hides a repeat (safe: the task retries as today); a genuinely different change that fails identically is stopped, which a third attempt with the same feedback rarely fixes | offline only; real runs show almost no retries |
| **B1, budget warning in an attempt**: the attempt's spend crosses a share of its token budget (for example 80 %) | the tool loop's running total against `max_total_tokens` | none for the rule; whether the model acts on it is a model question | 3 and 7 real attempts ran out of tokens |
| **B2, a retry that cannot fit**: before a retry, the time or tokens left are below what the cheapest earlier attempt used | `remaining_task_time` and the factory's charged total against each attempt's recorded time and usage | a retry that would have been cheaper than every earlier attempt is refused; using the cheapest attempt, not the last, keeps that rare | none recorded (retries were rare) |
| **M, mode escalation**: Single → Small Multi-Agent or Full Orchestrated on "complex dependencies or missing context" | no recorded fact names either | high: nothing the system records tells a missing-context failure from a model mistake | none; AO6c already covers the one shape evidence showed (a split that missed a coupling) |

### Actions considered

- **Stop retrying (for P).** End the task now instead of spending its
  remaining retries on the same failure. The `escalate` chain still runs
  first: P counts only attempts on the same model, so a configured chain
  is used up before P can fire.
- **Tell the agent (for B1).** One message in the running conversation:
  what it has spent and what is left, and that it should write its change
  now. The rule is deterministic; what the model does with it is not.
- **Refuse the attempt (for B2).** Fail before any model call, as
  `SpentBudget` does today, saying what is left and what the cheapest
  attempt used.
- **Ask the delegating human.** No channel exists to ask mid-task; the
  completion gate asks only at the merge. Deferred, then designed in
  [asking the delegating human mid-task](#asking-the-delegating-human-mid-task-design).
- **Re-plan again or escalate the mode (for M).** Not recommended: no
  recorded fact decides it, so the decision would fall to a model, which
  [ADR-0013](../adr/0013-adaptive-orchestration.md) keeps out of policy.
- **Downgrades.** None of these lowers a mode, a risk, or a model, and none
  skips a check, so the rule that mandatory verification is never skipped
  for budget pressure holds.

### Readers and formats

- **Daemon log**: one line per trigger (`retries stopped: no progress`,
  `budget warning sent`, `retry refused: the budget cannot cover another
  attempt`).
- **`task status` and the delegation report**: the last attempt's row and
  the report's failure line say why. For P this can be derived when read
  from the attempts' recorded checks and models, so it needs no new
  field.
- **Persisted**: `FailureKind` and `TaskError` are serialized (task record
  and event journal). A new variant (`NoProgress`) is a persisted change
  that an older daemon refuses
  ([compatibility](../../.agents/rules/compatibility.md)). Without one, P
  ends the task as `RetryExhausted` with `FailureKind::Checks`, which is
  true (its checks failed) but whose attempts count is below
  `max_retries + 1`, so the report has to say retries were stopped early.
  B2 maps to the existing `BudgetExceeded` (tokens) or the deadline
  (time). B1 changes no format.
- **Wire**: none; the report and `task status` carry text.

### Recommended shape

1. **P, stop on no progress**, without a new variant: the task ends
   `RetryExhausted`, and the daemon log, the report, and `task status` say
   "retries stopped: attempts N−1 and N failed the same checks the same
   way". Offline-checkable with the scripted stub, which can fail the same
   check twice.
2. **B1, budget warning**, once per attempt at 80 % of its token budget.
   It answers the failure real runs show; it needs a real-model run to
   know whether it helps (see unknowns).
3. **B2, refuse a retry that cannot fit**, for time and tokens, measured
   against the cheapest earlier attempt.
4. **Not built**: mode escalation (M), asking the human mid-task, and more
   than one re-plan, each recorded with its reason here.

Build slices: S2 = P, S3 = B1, S4 = B2, each seen on a scratch daemon.

### Constraints

- Every trigger reads facts the runtime or factory records; no model
  decides one ([ADR-0013](../adr/0013-adaptive-orchestration.md)).
- `koteli-core` keeps the rule as a pure function over recorded attempts,
  as `re_evaluation::missed_coupling` does; the runtime and factory call
  it ([architecture](../../.agents/rules/architecture.md)).
- A trigger may end or shorten a task, never widen its targets or skip a
  check.

### Unknowns

- How often real tasks repeat a failure: real runs so far rarely reached a
  retry.
- Whether a model given B1's warning writes its change instead of reading
  on; only a paid run can tell.
- Whether "same messages" is too strict for checks whose output carries
  line numbers that move between attempts (a normalized message would
  catch more and stop more wrongly).

### Decisions (accepted 2026-11-18)

1. Build P, B1, and B2 as recommended, or a subset.
2. For P: end as `RetryExhausted` with the reason in text (recommended),
   or add a `NoProgress` failure kind, a persisted change needing its own
   yes.
3. For B1: the threshold (80 % recommended) and whether it is sent once
   or again at a second threshold.
4. Leave M, asking mid-task, and repeated re-plans unbuilt (recommended).

## Asking the delegating human mid-task (design)

Status of this section: design, I-041 S1 (2026-11-19); accepted by the
user ("confirmed recommendation": option A, the limits as recommended, and
the optional per-attempt `questions` field), built by S2
([what exists today](#what-exists-today)), and seen live by S3
([live check](#live-check-2026-11-19)). The [re-evaluation design](#actions-considered) deferred asking
because "no channel exists to ask mid-task"; this section finds one.

A delegated worker today decides every ambiguity alone: an unclear
description, a criterion with two readings, or a change that seems to need
a file outside its targets. It guesses, and the guess is seen only at the
review, the completion gate, or by the human afterwards. The goal is a
worker that can ask the human whose chat delegated it, wait a bounded time
that does not count against the task deadline, and go on with the answer,
or without one exactly as today.

### Evidence

- **A channel to the delegating human exists.** The completion gate asks
  through the delegating turn's confirmation channel: `ChatApprovals`
  registers each delegation's turn for its root task
  (`register`, `crates/application/src/daemon/chat/coding_task/approval.rs`),
  and `ProgressSink::ask` sends a `ChatEvent::ConfirmRequest` and waits for
  the answer. It reaches every attached client with no new wire message,
  and the turn's root card says `waiting for approval` while it waits
  (`ChatTurnAwaiting`).
- **Its answers can carry text.** `ConfirmationAction` is `AllowOnce`,
  `AllowSession`, `AllowDir`, `AskAgent(String)`, or `Deny`
  (`crates/core/src/chat.rs`), and the wire has `AskAgent { message }`
  (`crates/application/src/protocol_conversion.rs`). The gate keeps only
  yes or no (`allows`), so an `AskAgent` reply refuses the merge and its
  text is dropped.
- **Who can answer, by client.** The TUI's confirmation prompt has a
  free-text mode that sends `AskAgent` (`apps/tui/src/update/chat/confirmation.rs`).
  The GUI shows an `AskAgent` reply but cannot send one (`apps/gui/src/model.rs`).
  The web root card is view-only. `koteli-cli ask` answers every
  confirmation itself: `AllowOnce` with `--yes`, otherwise `Deny`
  (`apps/cli/src/commands/ask.rs`).
- **Questions are serialized and expire.** One turn asks one question at a
  time (`ProgressSink::asking`), because a client shows one prompt and a
  second would replace the first. An unanswered confirmation is removed
  after `CONFIRMATION_TIMEOUT`, 300 s (`crates/application/src/daemon/chat/agent.rs`),
  which the asker reads as no answer.
- **Who is found.** The gate's lookup takes the task's own registration or
  its parent's (`ChatApprovals::asker`), so a root task and its direct
  sub-tasks reach the human; a sub-task two levels down does not.
- **A worker can already wait for a human, off the deadline.** Steering
  waits on the worker's mailbox with its `WaitClock` running
  (`Steering::wait_for`, `crates/agents/src/worker/steering.rs`), and the
  runtime runs the agent under `wait_clock.run_until(deadline, …)`
  (`crates/core/src/runtime/dispatch.rs`), so waiting moves the deadline
  out. Each attempt records the wait as `human_wait` (`crates/core/src/runtime/timing.rs`),
  shown in `task status`. But the human starts every steering wait, and
  one that reaches `HUMAN_WAIT_LIMIT` (30 minutes) fails the worker
  ([steering a worker](../agents/interaction-model.md#steering-a-worker)).
- **Worker tools are offered per attempt.** The factory pushes a tool only
  when it can do something, as `dispute_review` is offered only while a
  dispute is open (`crates/application/src/agent/factory.rs`,
  `crates/agents/src/worker/dispute.rs`).
- **The benchmark already counts human questions**, today only the
  gate's (`crates/application/src/daemon/chat/coding_task/benchmark.rs`).

### Options

- **A. A worker tool `ask_human` over the delegating turn's confirmation
  channel.** The question goes out as a `ConfirmRequest` named
  `ask_human`, and the reply comes back as `AskAgent(text)`. No wire
  change. The TUI can answer in text today; the GUI and web cannot type
  an answer, and `ask` answers by itself. Reuses the gate's registry,
  serialization, expiry, and the wait clock.
- **B. A new wire message for questions** (a `ChatQuestion` event and an
  answer RPC). It names the purpose rather than reusing a confirmation,
  but it is a protocol addition across `koteli-protocol`, the client, the
  TUI, the GUI, the dashboard, and `ask`, for the same first behavior.
- **C. Ask through the agent pane.** The worker publishes its question as
  an agent message and waits for a steering `Ask`. It needs a new
  `AgentMessageRole` (persisted in the journal), reaches only a human who
  opens that agent's pane, and a timeout fails the worker today.

### Limits on asking

A model must not be able to stall a task, or the human, with questions.

- **Who gets the tool**: a worker whose task finds a registered human
  (the gate's lookup), and that works alone (`Steering::works_alone`); a
  human who has taken control can already steer it directly. Every risk
  level: the gate covers only risky merges, and ambiguity is not risk.
- **How often**: at most 2 questions per task across its attempts, so a
  retry cannot ask the same thing again. A third call is refused with a
  tool error telling the worker to decide.
- **How long**: one question waits at most 300 s from the call, queueing
  behind another question of the same turn included, with the wait clock
  running, so the deadline moves out by the wait. No retry, model call, or
  token is spent while it waits.
- **Size**: a question of at most 2,000 characters; an answer is cut at
  the 16 KiB a published message may hold.
- **What an answer can do**: it is text for the model's next turn. It
  never widens targets, grants a tool, or skips a check; authority stays
  what the task compiled.

### No answer, or no human

Every reply that is not text ends the wait without failing anything, and
the tool result says what happened, so the worker goes on as it does
today:

| Reply | Tool result |
|---|---|
| `AskAgent(text)` | the text, as the human's answer |
| `Deny` | the human declined to answer; decide, and say what you assumed in your summary |
| `AllowOnce`, `AllowSession`, `AllowDir` | the human gave no answer, only approval to go on; decide as above |
| expiry, no client, or the turn ended | no human answered in time; decide as above |

### Readers and formats

- **Daemon log**: `worker asked the delegating human` (task, question
  length), then `answered`, `declined`, or `unanswered`, with the wait.
- **The worker's history**: the call and its result are a tool call like
  any other (`AgentNodeToolCall`, journaled), so the agent pane and
  `koteli-cli trace` show the question and the answer.
- **`task status`, `get_task`, the TUI and GUI task details**: the
  attempt's `human_wait` already counts the time. Showing the question and
  the answer there needs an optional field on the attempt (its questions,
  each with its answer or none and its wait), a persisted and wire
  addition that an older reader ignores
  ([compatibility](../../.agents/rules/compatibility.md)).
- **Benchmark**: a worker's question counts in `human questions`.

### Recommended shape

Option A. A worker tool `ask_human { question }`, offered as the limits
say, sends a `ConfirmRequest` named `ask_human` through the delegating
turn's `ProgressSink`, under the wait clock, and returns the table's result.
Add the optional per-attempt `questions` field so `task status`, `get_task`,
and the TUI and GUI task details show what was asked and answered.

S2 acceptance, offline with the scripted stub model:

1. A test, seen failing first, where a stub worker calls `ask_human`, the
   test answers `AskAgent("use seconds")`, and the worker's next model
   request carries that answer; the attempt's `human_wait` is above zero
   and its deadline is not spent by the wait.
2. A test where nobody answers: the call returns the no-answer result after
   the (test-shortened) limit, the worker goes on, and the task succeeds.
3. A third question in one task is refused; a task with no registered
   human is not offered the tool.
4. `task status` shows the question, the answer, and the wait; the daemon
   log shows the three lines.

S3 then sees it live through the stub model, answered from the TUI.

### Constraints

- No model decides whether a question may be asked or what a non-answer
  means; the limits are the system's ([ADR-0013](../adr/0013-adaptive-orchestration.md)).
- `koteli-agents` cannot reach the chat channel: the tool takes an
  injected asker, built in `koteli-application` from `ChatApprovals`
  ([architecture](../../.agents/rules/architecture.md)).
- A question shares the turn's one-at-a-time slot with the completion
  gate, so a waiting question delays a sibling's gate prompt by at most
  the limit.
- The wait never fails the attempt, unlike a steering wait at its limit.

### Unknowns

- Whether real models ask when a description is ambiguous, ask too
  often, or ask for permission instead of facts; only real-model runs
  tell. The tool description says to ask only when two readings change
  the code.
- Whether 300 s suits a human who delegated and looked away; it is the
  confirmation timeout every other prompt already uses.
- Answering from the GUI or the dashboard, and from `ask`, which cannot
  type an answer today; they reach the no-answer path. Adding a text
  reply there is client work outside S2.
- A sub-task two levels down cannot reach the human (the gate's lookup);
  making the lookup walk the ancestry is left to S2 if its test needs it.

### Decisions (accepted 2026-11-19)

1. Option A (recommended), B, or C.
2. The limits: 2 questions per task, 300 s per question, every risk level
   (recommended), or other values.
3. The optional per-attempt `questions` field, a persisted and wire
   addition (recommended), or no field, with the question and answer only
   in the worker's history and the daemon log.

### Live check (2026-11-19)

I-041 S3 ran one delegated task through a scratch `kotelid` (its own
`HOME`, ports 47320/47321) and a copy of the
[live delegation check](../../.agents/skills/live-check-delegation/SKILL.md)'s
stub model whose worker, when offered `ask_human`, asks "Should the timeout
be stated in seconds or milliseconds?" once and then appends the tool's
result to its target, `notes.md`. No client command types a reply
(`koteli-cli ask --yes` allows every prompt), so a small Python driver did
what `ask` does over the TCP protocol (`authenticate`, `chat_agent.start`
with the `build` profile, `chat_session.attach`) and answered the
`ask_human` prompt with `chat_agent.confirm` and
`{"action": "ask_agent", "message": "Seconds; name it TIMEOUT_SECS."}`.

The driver saw the prompt and delivered the answer:

```text
prompt ask_human (ask_human-task-01a1f21a-7f15-7971-bb99-983731a1eba7-1): A worker on coding task task-01a1f21a-7f15-7971-bb99-983731a1eba7 asks: Should the timeout be stated in seconds or milliseconds?
  answered {'action': 'ask_agent', 'message': 'Seconds; name it TIMEOUT_SECS.'} -> {"delivered": true}
```

The stub log shows the worker get the answer and write:

```text
chat delegates ['notes.md']
worker asks 'Should the timeout be stated in seconds or milliseconds?'
worker got 'The human answered: Seconds; name it TIMEOUT_SECS.'
worker writes ['notes.md']
```

`notes.md` ends with `<!-- The human answered: Seconds; name it
TIMEOUT_SECS. -->`, the task is `Merged`, and `koteli-cli task status`
shows the attempt (its JSON carries the same `questions` entry with
`"waited_ms": 73`):

```text
Attempt 1 | committed; agent 90ms (73ms waiting for a human); workflow 3ms; asked "Should the timeout be stated in seconds or milliseconds?": answered "Seconds; name it TIMEOUT_SECS." after 73ms; stub 3 calls: 30 in, 15 out
```

The daemon logged:

```text
INFO koteli_agents::ask_human: worker asked the delegating human task=task-01a1f21a-7f15-7971-bb99-983731a1eba7 chars=56
INFO koteli_agents::ask_human: the delegating human's reply task=task-01a1f21a-7f15-7971-bb99-983731a1eba7 reply="answered" waited_ms=73
```

Control: the same task through `koteli-cli ask --yes`, which allows the
prompt without text. The worker got "The human gave no answer, only
approval to go on. Decide yourself, and say what you assumed in your
summary.", wrote, and the task merged; `task status` read `asked "Should
the timeout be stated in seconds or milliseconds?": approved after 248ms`
and the daemon logged `reply="approved" waited_ms=248`.

What the run shows is the path, not a human's or a real model's behavior:
the stub always asks, and the answer came back within milliseconds, so the
300 s limit and its expiry were not reached live (the offline tests cover
them). Whether real models ask well is one of the [unknowns](#unknowns-5).

## Ordered plan steps (design)

**Accepted by the user 2026-11-25 (I-051 S4), with the four decisions below; built by I-051 S4b (2026-11-25), with one more decision: a step that later steps wait for runs its hard checks as information (its failures recorded as `skipped`, `deferred to the split task's combined check`), since a definition that changes before its callers cannot compile alone; the coordinator's combined change gets the full validation before its one commit. A child may now depend on its siblings, and only on them.** Seen live on a scratch daemon: `[src/parser.rs] [src/lib.rs] after 1; because: 2 ordered steps`, the second step dispatched once the first staged, its worker reading that change, and one commit of both files. Not measured: whether ordered steps succeed more often than one coupled step (no real-model run yet). A
split task's steps can wait for each other: a file that defines what other
targets use changes first, and the files that use it change after, in
smaller steps, still landing in one commit. Today every coupled group is
one step and all steps run at once ([execution runtime](execution-runtime.md#delivery-slices), S6).

### Evidence

- **Coupled targets are merged, not ordered.** `task_policy::target_groups`
  joins every pair of targets with a call edge into one group (union-find,
  `crates/core/src/task_policy.rs:295`), and `execution_plan::compile`
  makes each group one step that "run[s] in parallel"
  (`crates/core/src/execution_plan.rs:18`). The edge's direction
  (`CallEdge { caller, callee }`) is known and thrown away.
- **The recorded runs had no long chains.** Two real-model runs (I-026,
  I-028; [recorded runs](#recorded-run-2026-11-17-task-set-2)) split 16
  plans into at most 2 steps, each with one coupled step of up to 6 targets,
  and re-planned none. Every attempt failed first on the provider or the
  agent, so the runs cannot say whether smaller steps would succeed more
  often (UNVERIFIED). The user chose on 2026-11-25 to design ordering anyway
  (I-051 S4).
- **Tasks already wait for each other.** `Task::dependencies` and the
  scheduler's DAG hold a task until its dependencies merge
  (`crates/core/src/scheduler.rs`), and cancel dependents of one that fails;
  a coordinator's steps are child tasks
  (`crates/agents/src/coordinator.rs`) submitted with no dependencies.
- **A later step cannot see an earlier step's change.** Steps stage their
  accepted change into the coordinator (one commit per split task); a step's
  worker reads the project, and its validation runs against the project, not
  against what earlier steps staged ([one commit per split
  task](#one-commit-per-split-task-design)).

### Options

| Option | What changes | Cost |
|---|---|---|
| A. Order coupled groups by reference direction | A coupled group splits into layers by its call edges: callees (the files that define) first, each caller in a later layer. Each layer's targets are steps that depend on every earlier layer's steps; a step starts from the earlier steps' staged changes and is validated on that tree. One commit as now. | Runtime: child tasks with dependencies, staging that seeds a dependent step; the plan shows the order (an optional wire field). Longer wall time: layers run one after another. |
| B. Keep one step, order inside the worker | The coupled step's brief lists its targets in reference order ("change `lexer.rs` before `parser.rs`"). | Prompt only; no runtime change; no smaller steps, so no gain in focus or budget per step. |
| C. Keep as is | Nothing. | The evidence's default; leaves the Design row open. |

### Recommended shape (option A)

1. **Layers from the call edges.** Within a coupled group, a target whose
   callees in the group are all in earlier layers goes in the next layer
   (Kahn's order over `callee -> caller`). Targets in a cycle stay together
   as one step in the layer where the cycle becomes ready. A group with one
   layer is one step, as today, so an uncoupled plan does not change.
2. **Steps wait for earlier layers.** Each step of layer *n* is a child task
   whose `dependencies` are every step of layers before *n*; the scheduler
   already holds it and cancels it when one fails, and a re-plan supersedes
   dependents with the rest.
3. **A dependent step builds on what came before.** Its worker's overlay is
   seeded with the staged changes of the steps it depends on, and its
   validation runs on the project plus those changes, so it compiles against
   the definitions it uses. Nothing reaches the project until the
   coordinator's one commit, as today.
4. **Budgets and time.** Tokens split by target count as now; a chain's
   layers share the task's time budget in order, and a step whose
   dependencies took the time left fails by the existing budget checks.
5. **Visible.** `TaskPlan` gains an optional `after` per step (the indices
   of the steps it waits for), shown by `task status` (`step 2 after 1`);
   absent when no step waits, so older clients read the plan as before.

### Constraints

- One commit per split task stays: a failed layer lands nothing.
- Deterministic: the order comes from the code graph's call edges, never a
  model (ADR-0013).
- No cycle is ever split: mutually calling targets change in one worker.
- A plan's step count stays within the coordinator's limits; layering adds
  steps only inside a group that already was one step.

### Unknowns

- Whether smaller, ordered steps succeed more often than one coupled step
  (no recorded success to compare; UNVERIFIED until a benchmark run).
- How often coupled groups are acyclic in real tasks; the recorded plans'
  coupled steps were not inspected for direction.

### Decisions (accepted 2026-11-25)

1. Build option A.
2. Order by `callee` before `caller`; keep cycles as one step.
3. Seed a dependent step's overlay and validation with the staged changes
   of the steps it waits for.
4. Add the optional `after` field to `TaskPlan` (wire; older clients ignore
   it, older daemons never send it).

## Specialist agent roles (design)

**Accepted by the user 2026-11-25 (I-052 S1), with the four decisions below and the Tester on by default (`[tester] enabled = true` unless turned off). The Tester is built (I-052 S2), with one change the user agreed to: the delegation adds the Tester's file (`<crate>/tests/koteli_<id8>.rs`) to the task's targets when it creates an elevated or high-risk task in a library crate, and the policy runs any `tests/koteli_*.rs` target as the last step, because every scope a step is held to comes from the task. Seen live on a scratch crate: `[src/auth.rs] [tests/koteli_01a210dd.rs] after 1; because: one writable target, a tester step`, the Tester's integration test run by the combined `Tests` check, `VERIFIED`, one commit. The Planner is built too (I-052 S3): the policy gateway's question runs on the `planner` profile when declared, and its answer's optional `before` pairs order the plan's steps when they name targets of two different steps and form no cycle (reason `the planner ordered the steps`); seen live, `[docs/b.md] [docs/c.md] [docs/a.md] after 2`, asked on the planner's model. The Domain Lead is built too (I-052 S4): a plan with at least four implementer steps across two or more areas (a Rust target's crate, else its top-level directory) becomes one step per area, keeping the order between areas and a Tester last (reason `N domain leads`); each area step coordinates its own steps when the analysis covers its targets and finds two or more (reason `a domain lead`; never the gateway), and its children also build on what its own dependencies staged (`StagingRegistry::inherit`). Seen live on two crates of two files each: `2 steps: [crates/a/…] [crates/b/…]; because: 4 separable groups, 2 domain leads`, each lead's plan `2 steps …; because: a domain lead`, one `VERIFIED` commit. Not seen live: an order between areas (unit-tested).**
Delegated work gets agents with narrower jobs than today's implementer: a
**Tester** that writes tests for a change before it is judged, a **Planner**
that decides a split the rules cannot, and a **Domain Lead** that runs one
area's share of a large task. The system decides when each runs (ADR-0013);
no model chooses a role.

### Evidence

- **Two roles exist.** `koteli_core::authority::Role` has `Manager` (a
  coordinator, `spawn:implementer`) and `Implementer` (writes its targets);
  `AgentRole::DomainLead`, `Reviewer`, and `Planner` are model values with no
  behavior ([agent model](../agents/agent-model.md)).
- **Review is a pipeline stage, not an agent.** The independent review
  (AO7a) runs inside validation (`ReviewingPipeline`) on a `reviewer` profile
  when one is declared, and judges criteria; it writes nothing.
- **Nothing writes tests.** A change's `Tests` check runs whatever tests the
  implementer left; a change with no test for its behavior still passes, and
  verification cannot tell. Checkable criteria (`test: …`) only run tests
  that already exist.
- **A planner exists in all but name.** The LLM policy gateway answers which
  targets must change together when the code graph's coupling is incomplete
  (`policy_gateway.rs`); its answer joins targets in no direction, so plans
  built from it are never ordered (I-051 S4b).
- **Ordered steps give a place to run after the implementation.** A step can
  wait for earlier steps, read their staged changes, and land in the split
  task's one commit (I-051 S4b); the coordinator validates the combined
  change before it lands.
- **Nesting is bounded.** A child may itself coordinate (`max_depth` 3,
  `max_children` 4 per implementer); no plan nests today, because a step of
  a parent's plan always runs Single.

### Options

| Role | Option | For | Against |
|---|---|---|---|
| Tester | **T1. A final plan step** with role `Tester`, waiting for every implementer step, writing only test paths, its tests run by the combined validation | Reuses ordered steps, staging, one commit, and the existing checks; its tests are evidence the same `Tests` check records | Every tested task runs as a coordinator, one more model run |
| Tester | T2. A validation stage after the checks, like the review, adding test files to the change | No plan change | A stage that writes breaks "validation judges, never writes"; its tests would bypass the implementer's scope and the workflow's checks |
| Planner | **P1. The gateway becomes the Planner**: a `planner` profile, and its answer may also order groups (`before`) | Small; the decision point already exists and is bounded | Still asked only when the rules cannot decide |
| Planner | P2. A Planner agent that writes the whole plan | Most capable | A model deciding the plan contradicts ADR-0013 |
| Domain Lead | **D1. A nested coordinator per area** when a plan's steps span two or more crates (or top-level directories) and at least four steps: the root coordinator gets one step per area, each run by a Domain Lead that plans and coordinates its own area's steps | Uses the existing coordinator and depth limit; areas fail and re-plan apart | More model runs and depth; only worth it on large tasks |
| Domain Lead | D2. Leave Domain Lead out | Nothing to build | The design row stays open |

### Recommended shape (T1, P1, D1, in that order)

1. **Tester (S2).**
   - *Trigger:* a delegated task assessed high or elevated risk whose targets
     are in a Rust crate (a `Cargo.toml` above them) and that runs the
     `Tests` check, unless `[tester] enabled = false`.
   - *Plan:* the policy appends one step with role `Tester`, `after` every
     implementer step; a task that ran Single now runs as a coordinator.
   - *Grants:* `read:**`; `write:` only `tests/**` of each crate the change
     touches (a new file `tests/koteli_<task>.rs`, or an existing test file the
     brief names); no `spawn`.
   - *Context:* the task's words and criteria, the implementers' staged
     changes (through the staged base), never their reasoning; its brief asks
     for tests of the change's behavior and its criteria, which must fail on
     the code before the change (it may read the old version from the
     overlay's base).
   - *Profile:* `tester` in `agents.toml`, else the implementer's.
   - *Evidence:* its tests run in the combined validation's `Tests` check;
     the report and `task status` name `tests written by the Tester: …`. A
     Tester step that fails its own checks (its tests do not compile) is
     retried like any step; one that writes no test fails, so the task cannot
     pass as "tested" without tests.
2. **Planner (S3).** The gateway's question runs on a `planner` profile when
   declared; its JSON answer gains optional `before: [[a, b]]` pairs (group a
   changes before group b), accepted only when they form no cycle and every
   name is a target, so a plan from an incomplete coupling can be ordered.
3. **Domain Lead (S4).** When a plan has at least four steps across two or
   more crates, the root plan becomes one step per crate (ordered by the
   steps' `after` across crates); each runs as a coordinator with role
   `Manager` over its crate's steps (`ParentPlanStep` no longer forces Single
   for such a step), within `max_depth`.

### Constraints

- The system picks every role from the task, its risk, and the plan; no
  model asks for a Tester or a Domain Lead.
- A Tester never writes outside test paths, and nothing it writes lands
  unless the whole split task passes.
- Budgets: each role's step gets a share like any step (tokens by targets,
  a Tester counted as one target); a Tester adds one model run.

### Unknowns

- Whether a stub-written or real-model Tester's tests catch real defects
  (no benchmark yet; UNVERIFIED until a real-model run).
- How many real tasks span enough crates for a Domain Lead to pay off.

### Decisions (accepted 2026-11-25)

1. Build T1, then P1, then D1.
2. Tester trigger, grants, and evidence as above; `tester`, `planner`
   profiles and `[tester] enabled` in configuration.
3. The gateway's answer may carry `before` (a wire change to the gateway's
   JSON contract only; nothing persisted).
4. The task record's plan shows the Tester and Domain Lead steps through the
   existing `steps`/`after` (no new persisted field) and a step role in the
   plan line.

## Open questions

- The root of a delegated task's subtree: the session's chat agent for the
  whole tree, or a lead agent per task that reports to it.
- Whether typed grants replace `ToolPermissions` on `Task` itself; `Task`
  is held in memory only, so the change is workspace-internal.
- Which non-code checks give a non-Rust proposal real verification.
- Which real tasks extend the offline benchmark set ([Evaluation](#evaluation)),
  and how it is run against real models: task set 1 runs against a real
  model, and task set 2 replays six past koteli changes
  ([recorded runs](#recorded-run-2026-11-14-task-set-2) on 2026-11-14 and
  [2026-11-17](#recorded-run-2026-11-17-task-set-2)). Open: a model and
  provider whose rate limit lets split tasks and retries finish, so re-plans
  and staged work can be read; on Mistral's `ministral-3b-2512` 48% of
  attempts still failed on the provider and only 1 task retried.

## Related documents

- [ADR-0013: Adaptive orchestration](../adr/0013-adaptive-orchestration.md)
- [ADR-0012: Sessions own the orchestration](../adr/0012-sessions-own-orchestration.md)
- [ADR-0010: Semantic World direction](../adr/0010-semantic-world-direction.md)
- [Task system](task-system.md), [workflow](workflow.md), [security model](security-model.md), [event system](event-system.md)
- [Agent model](../agents/agent-model.md)
- [World state](../semantic/world-state.md), [cognitive state](../semantic/cognitive-state.md), [verification model](../semantic/verification-model.md), [interaction routing](../semantic/interaction-routing.md)
- [Roadmap](../vision/roadmap.md#phase-4-advanced-orchestration)
