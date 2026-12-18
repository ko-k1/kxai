---
title: Cost-Aware Model Router
tags: [llm, routing, cost, model-selection, escalation]
related: [../core/task-system.md, ../core/workflow.md, ../core/scheduler.md, ../quality/failure-mode.md]
glossary: [Model Router, Model Tier, Complexity Score, Fallback Chain, Cost Escalation, Provider Abstraction]
priority: required
reading_order: 7
---

# Cost-Aware Model Router

Status: **Partial — router design with a Current complexity score, tier
routing, and routing by cost for delegated tasks, which run only with
`[subagents] run_coding_task = true` (I-098 S5); on a default daemon only a
profile's `fallback` chain applies, to chat turns** as of 2026-11-19. Each delegated task's plan carries a rule-based complexity
score and the tier it selects, optional `fast`, `balanced`, and
`powerful` profiles run tasks of that tier, and a spend budget too small
for the routed model routes an attempt down to a cheaper declared one
([what exists today](#what-exists-today)). There is no
confidence-driven escalation. A profile's `fallback` profiles
answer the calls its provider could not serve
([configuration](../architecture/configuration.md#agentstoml-and-prompts));
that chain is static, not a tier fallback. Every section but
[what exists today](#what-exists-today) describes a proposal. (`Task.kind` is a free-form string, so any `match` on
kinds below is sketch notation, not a real enum.)

## Design Principle

Not all tasks need the most powerful (and expensive) LLM. Route each task to
the cheapest adequate model — **cheap models first, escalate only when
necessary** — using task kind, estimated complexity, required skills, and
budget as inputs, and emitting the selected model, token budget, and fallback
chain.

## Model Tier Definitions

```rust
enum ModelTier {
    Fast,                          // simple tasks; cheapest, lowest latency
    Balanced,                      // normal coding tasks
    Powerful,                      // complex reasoning
    Specialized(ModelCapability),  // math, vision, etc.
}
```

Relative cost/latency classes only — never hard-code vendor prices here; they
rot faster than the design.

## Task-to-Model Mapping

| Task | Complexity | Tier | Fallback |
|------|-----------|------|----------|
| Implement / Refactor (mechanical) / Review (formatting) / Test (simple) / Fix (known pattern) / Benchmark / Document | Low | Fast | Fast → Balanced (or Fast alone) |
| Implement (complex) / Review (semantic) / Test (integration) / Fix (root-cause) | High | Balanced | Balanced → Powerful (or Balanced alone) |
| Refactor (architectural) / Plan / Security review | High | Powerful | Powerful (→ Human for plan/security) |

## Complexity Scoring

Deterministic, no AI involved: a 0.0–1.0 total from weighted factors —
lines/files/dependencies changed, architecture decision required,
public-API break, new-feature vs fix, cross-domain, security-sensitive, test
coverage gap. Thresholds: <0.3 Fast, <0.6 Balanced, <0.8 Powerful, above that
Powerful plus human review.

## Cost Tracking and Escalation

Track per model: name, provider, prompt/completion price, average latency and
prompt size, capabilities. Escalation example: a moderate task tries Fast
within budget, fails confidence, retries on Balanced with prior attempt plus
feedback in context, and succeeds — total spend stays far below starting at
Powerful. Fallback rules: Fast → Balanced on timeout/error/confidence <0.5;
Balanced → Powerful on error/confidence <0.4; Powerful → human on
error/confidence <0.3; each escalation doubles the token budget; max 3
attempts per task before human escalation.

## Provider Abstraction

```rust
enum Provider { Anthropic, OpenAI, Google, Local(String) }  // vLLM, Ollama
struct ModelConfig { tier: ModelTier, provider: Provider, model_name: String,
                     max_tokens: u64, timeout: Duration, cost_per_token: f64 }
```

Selection preferences: Fast → lowest latency wins; Balanced → best
quality-per-cost; Powerful → highest capability; fallback → alternate
provider (avoid cascading a provider outage).

## Observability

Record per decision: model selected per task kind (routing quality),
escalation rate per model (adequacy), cost per task kind (budget planning),
latency per model (performance), failure rate per provider (reliability), and
escalation savings (ROI of cheap-first).

## What exists today

**Current.** `koteli_core::task_complexity::score` gives each attempt's plan a
score from 0.00 to 1.00, computed when the factory compiles the plan from
what is known before the change exists, and for a retry from what its
rejected attempt changed. Each factor is normalized to 0..1 and weighted;
the weights sum to 1.00
([design](#measuring-the-missing-factors-design)):

| Factor | Weight | Measure |
|---|---|---|
| files | 0.175 | writable targets ÷ 8, capped; any directory target or `.` counts full |
| dependents | 0.15 | files outside the targets that depend on one (code graph, one hop of the Rust module graph) ÷ 10, capped |
| coupling | 0.10 | distinct target pairs the code graph or references couple ÷ 5, capped |
| security | 0.125 | the risk has a security-sensitive factor |
| persisted or build | 0.075 | the risk has a persisted-format or build/release factor |
| areas | 0.075 | (distinct `crates/<x>`, `apps/<x>`, or top-level areas − 1) ÷ 3, capped |
| new work | 0.05 | the kind is not `fix`, `test`, `docs`, or `review` |
| public API | 0.125 | files outside a target's library package that name it (`CodeGraphService::other_package_dependents`; a directory target or `.` stands for its indexed files; a target outside every library counts none) ÷ 5, capped |
| coverage gap | 0.075 | Rust target files that define a function, hold no test code of their own, and none of whose functions test code calls by name (`CodeGraphService::untested_targets`; a directory target or `.` stands for its indexed files) ÷ 4, capped |
| lines changed | 0.05 | retries only: lines added plus removed by the last rejected attempt, compared per file as a multiset of lines ÷ 400, capped |
| public API break | the rest of public API's 0.125 | retries only: the last rejected attempt removed a `pub` non-test item of a Rust file, or changed its signature (its text up to `{`, `=`, or `;`) |

When validation rejects a change, the workflow driver hands each written
file's content before and after to `koteli_core::rejected_change::RejectedChanges`;
the plan log measures it (`rejected change measured for the retry` in the
daemon log) and keeps the measure in memory for the task's next plan, so
`task status` on a retry shows, for example, `lines changed 250 (+0.03)`
(I-031 S5).

The tier follows the thresholds above: below 0.30 `fast`, below 0.60
`balanced`, else `powerful`. The plan log keeps the score with the plan, and
the task's record keeps both across a restart, the daemon logs it with `execution plan
compiled`, `get_task` and `list_tasks` carry it as `plan.complexity` (score,
tier, factors), and `koteli-cli task status` shows it as a `Complexity` row:
`0.12 fast: files 1 (+0.02), dependents 1 (+0.01), new work 1 (+0.05),
public API 1 (+0.02), coverage gap 1 (+0.01)` for an untested library file
a binary of another package uses. The TUI and GUI task details show the same text on a
`Complexity:` line under `Plan:`, or `-` for a task whose plan has no score
(I-030).

A change whose task scores 0.80 or more and whose checks assess below
`VERIFIED` merges only when a human approves it: the completion gate reads
the score from the plan log (`TaskScores`), asks with the score and its
factors, and records the score in its result
([adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today), I-031 S4).

When `agents.toml` declares the profile named for a task's tier (`fast`,
`balanced`, `powerful`), the task's calls run on that profile's provider and
model, with the task profile's prompt and tools; a declared risk profile
(`low-risk`, `elevated-risk`, `high-risk`) for the task's risk wins over the
tier, and `escalate` chains start from whichever profile the task started on
([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
The daemon logs `task model routed` with the tier, and the model that ran is
in the task's usage.

When a `budget-usd` that covers a worker attempt would cap its routed model
below the attempt's token limit, the attempt runs on a cheaper declared
profile instead ([design](#routing-by-cost-design), I-040 S2). The candidates
are the profiles named `fast`, `balanced`, and `powerful`, and the task's
own, whose models are priced and whose dearest token costs less than the
routed model's; not a profile the task's `escalate` chain already visited,
and none at all when the task started on its risk profile, when the attempt
resumes an interrupted one, or when the task runs as a coordinator. The
dearest candidate whose cap covers the full limit wins; when none does, the
one with the largest cap, if that beats the routed model's. The attempt is
then capped at its own model's price. `charge_spend_budget`
(`crates/application/src/agent/factory.rs`) makes both decisions; the
daemon logs `routing the attempt down to a cheaper model its spend budget
affords`, then `task model routed` with `routed_down_from`. The plan keeps
the route, the task's record keeps it across a restart, `get_task` and
`list_tasks` carry it as `plan.routed` (profile, from, reason), and
`koteli-cli task status` and the TUI and GUI task details show a `Routed`
row: `fast, routed from powerful: $0.2500 left of $0.2500: 25000 tokens on
powerful-model, 625000 tokens on fast-model` (`-` when not routed down).

Limits: lines changed and a public API break are measured only from a
change validation rejected (not one refused for stale reads or by a human),
and a daemon restart forgets them; a public item's signature is its text,
so a struct's fields or an item reached only through a private module are
not compared; dependents, public API, and coverage gap come from the index
as it stands, so an index not built yet counts
none; the coverage gap matches calls by name, so a common name any test
calls counts as covered; the first
attempt's coupling question runs before the score exists; routing by cost
compares models only by their dearest token price, and the policy gateway's
question and reviews are not routed by cost; there is no
`Specialized` tier, and no confidence- or spend-driven escalation. A
design for the missing factors is
[below](#measuring-the-missing-factors-design).

A stalled attempt moves to a stronger tier (I-075 S2,
[design](#re-routing-a-stalled-attempt-design-i-075)): the worker's loop
counts, deterministically, 4 model turns in a row whose every tool call
failed, one call (name and arguments) 3 times in a row, and, for a worker
that may write, 12 turns without a change to its files
(`worker::stall::StallWatch`). When the factory says the attempt may move
(`stall_may_move`: a stronger declared tier exists, and the task has not
moved for a stall yet), the first signal ends the attempt with
`AgentError::Stalled(<reason>)`; the runtime asks `reroute_for_stall`, which
picks the next declared tier above the attempt's (`fast` → `balanced` →
`powerful`), or the strongest declared tier from a profile that is no tier,
records it as the task's route, and the task continues from its checkpoint
on it, once per task beside the context-window move. `task status` shows
`Routed: balanced, routed from fast: stalled on <model> (<reason>);
continued on balanced`. With nowhere to move, the first stall warns the
worker once, naming what it repeated and that the attempt ends at the next
stall, and its counts start again; a second stall ends the attempt with
`AgentError::Stalled(<reason>)`, so a worker that recovers still finishes and
one that does not stops before its budget (I-083 F33, the user's choice of
2026-12-03; until then such an attempt ran on, and live a worker repeated one
read 50 more times to the end of its budget).

A non-Rust target (Python, JavaScript/TypeScript, Go, C/C++, Java/Kotlin,
Ruby) scores its dependents, public API, and coverage gap from one scan by
the reference scanner (I-053 S5, I-076 S2,
[design](#public-api-and-coverage-gap-for-non-rust-targets-design-i-076)):
the files importing it are dependents; those in another package than the
target, the nearest directory above each holding its ecosystem's manifest
(`package.json`, `pyproject.toml`, `go.mod`, `pom.xml`, `Gemfile`, …), add
to the public API, each file once; a target that is no test file and that
no test file imports (`*.test.*`, `test_*.py`, `*_test.go`, `src/test/`,
`*_spec.rb`, …) adds to the coverage gap, a test the task itself writes
counting as one that imports it. Both add to the Rust targets' counts
(`agent::non_rust_structure`). Seen live: `web/price.ts`, imported from
`api/` and by no test, scored `public API 1 (+0.02), coverage gap 1
(+0.01)`; `web/tax.ts`, imported only by its own test, neither.
Limits: an import is matched by the scanner's rules, so a path alias or a
re-export is missed; a test file of another language than its target is
not scanned; C and C++ files share one package.

## Measuring the missing factors (design)

**Design, I-031 S1 (2026-11-18); built** by S2–S5: the weights, the public
API and coverage gap factors, the gate at 0.80, and the retry's lines
changed and public API break are [current](#what-exists-today). How the score could measure
the four factors [complexity scoring](#complexity-scoring) names but the
code does not, and the design's "above 0.8, Powerful plus human review".
The score stays deterministic: no model call decides a factor.

### Evidence

- **What the scorer sees.** `task_complexity::score`
  (`crates/core/src/task_complexity.rs`) takes the `Task` and
  `ComplexityInputs { dependents, coupled_pairs }`. `ApplicationBehaviorFactory::complexity`
  (`crates/application/src/agent/factory.rs`) fills `dependents` from
  `CodeGraphService::file_dependents`, the module graph's files that name a
  target; the daemon's task planning (`crates/application/src/daemon/tasks.rs`)
  scores too. Everything is known before the change exists.
- **What the index knows.** `koteli_semantic::Symbol`
  (`crates/semantic/src/symbols.rs`) records each definition's
  `visibility` (`Public`, `PubCrate`, `Restricted`, `Private`), its line
  range, and `is_test` (a `#[test]`-style function or anything in a
  `#[cfg(test)]` module). `CodeIndex::crates` maps each crate's `src/`
  directory to its name, so a dependent's crate is known.
  `IndexView::references` returns every call site naming a symbol, with the
  calling function (`Reference::caller`), and so whether test code calls it.
  Matching is by name, not by resolved path.
- **What a rejected attempt leaves.** At completion the workflow driver
  holds each written file as a `FileChange` (`path`, `old_hash`,
  `new_content`, `change_type`; `crates/shared/src/event.rs`).
  `with_changed_risk` (`crates/infrastructure/src/workflow.rs`) already
  re-assesses risk from those paths, and a rejection hands the raised risk
  back (`WorkflowResult::ValidationFailed::raised_risk`), which the runtime
  writes into the task (`raise_risk`, `crates/core/src/runtime/outcome.rs`).
- **A retry is scored and routed again.** Each attempt compiles a plan
  with its own score; `ApplicationBehaviorFactory::tier` reads the tier from that plan,
  and `resolve_task_backend` routes the attempt by it. So a factor a
  rejected attempt measured can move the retry to a stronger tier, as a
  raised risk already does.
- **What persists.** `TaskRecord` (`crates/core/src/execution/task_record.rs`)
  stores the whole `Task`, so a new field on it is a persisted-format
  change. The factors themselves travel as strings, in
  `StoredComplexity::factors` and the wire's `TaskComplexity::factors`
  (`crates/protocol/src/task.rs`), so a new factor name changes neither.
- **The gate a human answers.** `completion_gate::needs_approval`
  (`crates/core/src/completion_gate.rs`) asks a human before a high-risk
  change below `VERIFIED` merges, and only then: asking on every change
  "would train people to approve without reading".
- **No recorded real scores.** Neither recorded task set run kept its
  plans' scores ([adaptive orchestration](../core/adaptive-orchestration.md)),
  so the weights' effect on real tiers cannot be replayed; the worked
  examples below stand in.

### Options

| Factor | A: estimate before the change | B: measure a rejected attempt's change, for the retry | C: leave unmeasured |
|---|---|---|---|
| lines changed | lines in the target files: the size at stake, not the change (a one-line fix in a 2,000-line file scores as large) | lines added plus removed across the written files | first attempts never count it |
| public API | files in another crate that name a target (the module-graph edges `dependents` already counts, filtered by `CodeIndex::crates`); finer: the targets' `Public` non-test items another crate names | a `Public` item the change removed, renamed, or re-signed (old and new content both parsed) | the design's main miss stays: a small change other crates depend on scores low |
| coverage gap | target files with no `#[cfg(test)]` module of their own whose non-test functions no test code calls (`references`, by name) | written non-test files with no test file written beside them | no signal of untested work |
| architecture decision | a target is a workspace manifest, `docs/adr/`, or a new crate root, or the kind is `plan`; each overlaps a factor already counted (build/release risk, areas, kind) | none: judgment, not a measurement | the design's factor is dropped; its signals are already counted |

### Weights

Adding factors means the weights shrink to keep the sum at 1.00. Proposed
(thousandths, with each factor's full count):

| Factor | Now | Proposed | Full at |
|---|---|---|---|
| files | 250 | 175 | 8 targets |
| dependents | 200 | 150 | 10 files |
| coupling | 150 | 100 | 5 pairs |
| security | 150 | 125 | yes |
| persisted or build | 100 | 75 | yes |
| areas | 100 | 75 | 3 beyond the first |
| new work | 50 | 50 | yes |
| public API | — | 125 | 5 files in other crates |
| coverage gap | — | 75 | 4 untested targets |
| lines changed | — | 50 | 400 lines (retries only) |

Worked examples (scores truncated to two decimals, as shown):

- One file, new work (the I-030 live check): 0.08 now; 0.07 proposed, or
  0.08 if nothing tests it. `fast` either way.
- Two targets in one crate, 6 dependents, 1 coupled pair, new work, named
  by 3 files in other crates, neither tested: 0.26 `fast` now; 0.31
  `balanced` proposed (files 0.04, dependents 0.09, coupling 0.02, new
  work 0.05, public API 0.07, coverage gap 0.03). Its retry after a
  rejected 300-line change: 0.35.
- One security-sensitive file, a fix: 0.18 now, 0.14 proposed: `fast`
  either way, and the `high-risk` profile still wins over the tier.
- A `.` target, new work: 0.30 `balanced` now. Proposed, a directory
  counts the indexed files under it, so in an indexed workspace public API
  and coverage gap fill: 0.42 `balanced`; with no index built, 0.22 `fast`.

A task's score drops slightly where no new factor applies, so a task just
above 0.30 or 0.60 today can move down a tier.

### Above 0.80

The design says "Powerful plus human review". Options: (1) `needs_approval`
also asks when the score is 0.80 or more and the change is below
`VERIFIED`, reusing the gate, its `approve:unverified-merge` grant, and the
clients' existing prompt; (2) ask at 0.80 even when verified, which the
gate's own reasoning argues against; (3) a fourth tier with its own
profile, which is the `Specialized` question and out of scope. Reaching
0.80 takes most factors at once (for example full files, dependents,
coupling, security, public API, coverage gap, and new work), so the gate
would ask rarely.

### Recommendation

- **public API: A**, at file granularity (files in other crates that name
  a target). It uses the edges the factory already fetches, needs no new
  index data, and is the factor whose absence lets a small change many
  crates depend on route to `fast`.
- **coverage gap: A.** Name matching over-reports coverage (a common name
  like `new` called from any test counts), which errs toward a lower
  score, the same direction as today.
- **lines changed: B**, for retries only, and **public API: B** added to
  the same hand-back (a removed or re-signed `Public` item counts as full).
  The measure goes back beside `raised_risk` and is kept in the runtime's
  memory with the plan log, not in `Task`, so no persisted format changes;
  a daemon restart loses it, as the interrupted attempt is failed anyway.
- **architecture decision: C.** Drop it from the design: every
  deterministic proxy is already a factor.
- **Above 0.80: option 1**, the gate asks for a change scoring 0.80 or
  more below `VERIFIED`, and the report names the score as the reason.
- **Weights:** as proposed above, constants in `task_complexity.rs`.

Build slices this implies, each a test seen failing first and the factor
seen in `koteli-cli task status` on a scratch daemon: (1) the weights and
the public API factor; (2) the coverage gap factor; (3) the gate at 0.80;
(4) the rejected attempt's lines changed and public API break for the
retry.

### Unknowns

- How real tasks' tiers shift: no recorded run kept scores. The first
  build slice's scratch daemon shows a few; a recorded run would show more.
- Name-matching precision for coverage gap, and how often a common name
  hides an untested file.
- Non-Rust targets: neither the module graph nor the symbol index covers
  them; their factors come from the reference scanner since I-076 S2
  ([design](#public-api-and-coverage-gap-for-non-rust-targets-design-i-076)).
- An index not built yet scores both new factors at zero, as it does
  dependents today.

## Routing by cost (design)

**Design, I-040 S1 (2026-11-19); accepted** by the user (candidates A, trigger 1, shown as R1), built by S2 ([what exists today](#what-exists-today)), and seen live by S3 ([live check](#live-check-2026-11-19)). How a delegated task could run on a
cheaper declared model when its spend budget cannot pay for the one it was
routed to, the "cheap models first" of the [design principle](#design-principle).
The choice stays deterministic: prices, budgets, and declared profiles
decide it, never a model call.

### Evidence

- **Routing order.** `ApplicationBehaviorFactory::model_profile`
  (`crates/application/src/agent/factory.rs:418`) starts at the risk
  profile (`low-risk`, `elevated-risk`, `high-risk`) when one is declared,
  else the tier profile (`fast`, `balanced`, `powerful`), else the task's
  own profile, then follows `escalate` one link per rejected attempt.
  `resolve_task_backend` (`factory.rs:473`) builds that profile's backend
  and logs `task model routed`. Price plays no part.
- **What a budget does today.** `charge_spend_budget` (`factory.rs:516`)
  runs before each attempt. It resolves the routed model, then for each
  `budget-usd` covering the task (`budget_holders`, `factory.rs:1305`) takes
  what is left. `budget_cap` (`factory.rs:1358`) refuses the attempt
  (`SpentMoney`, `failed (budget)`) only when nothing is left, or too little
  for one token. Otherwise `tokens_within` (`factory.rs:1378`) lowers the
  attempt's token limit to what is left ÷ the model's dearest token price.
  Every task attempt starts at `TASK_MAX_TOKENS`, 200,000
  (`crates/application/src/daemon/chat/coding_task.rs:70`).
- **So the case cost routing can change is the cap, not the refusal.** A
  budget with nothing left has nothing left on any model. A budget with
  some left caps a dear model's attempt far below a full one. For example,
  $0.25 left at a $10-per-million dearest price caps the attempt at 25,000
  tokens. A declared model at $0.40 per million would get the full 200,000.
  The capped attempt stops like any attempt over its token budget,
  `failed (budget)`, and its retry is capped tighter still. An `escalate`
  retry makes this worse: it moves to a dearer model with less money left.
- **Prices.** `[prices.models."<model>"]` (`ModelPrice`,
  `crates/core/src/usage.rs:214`) gives input, output, cached-input, and
  cache-write prices per million tokens. No prices ship, and a model with
  no price gets no cap ([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
- **Recorded usage.** The local usage log here holds 3 task records, none
  with a worker model call, so it shows nothing. The two recorded real-model
  runs ([2026-11-14](../core/adaptive-orchestration.md#recorded-run-2026-11-14-task-set-2)
  and [2026-11-17](../core/adaptive-orchestration.md#recorded-run-2026-11-17-task-set-2)) used one model, cost $0.000000 to $0.019987 per
  delegation under a $1.00 cap, and counted 3 and 7 `budget` failures. The first
  run's text says its 3 ran past the 200,000-token limit while reading
  large files; the second run's 7 are not explained. No recorded run shows a
  spend budget's cap stopping an attempt (UNVERIFIED either way).

### Options

**Which profiles are cheaper candidates**

- **A. The declared tier profiles and the task's own profile**, priced
  below the routed model by dearest token price. No new key: the tiers
  already order capability, and the user already declared them.
- **B. A new `cheaper = "<profile>"` key**, the reverse of `escalate`: an
  explicit chain. It says exactly what to fall back to, but it is a new
  `agents.toml` key ([compatibility](../../.agents/rules/compatibility.md)).
- **C. Every declared profile with a price**, cheapest that fits. It can
  pick a profile declared for another purpose (`reviewer`, a chat profile).

**When to route down**

- **1. The cap on the routed model is below a full attempt's token limit**,
  and a candidate's cap is larger. This uses the cap the attempt would
  really run under, so it moves exactly the attempts that today run short.
  The dearest-price cap is cautious: an attempt that is mostly input tokens
  would have fit for less. So with a small budget, dear models get routed
  down often.
- **2. Only when the attempt would be refused.** This almost never helps:
  a budget with nothing left has nothing left on any model.
- **3. Only when the cap is below what the task's cheapest earlier attempt
  used.** This is measured, but it has nothing to go on for a first attempt,
  and retries are rare in the recorded runs.

**Where the choice shows**

- **R1. A `routed` entry in the attempt's plan** (`plan.routed`: profile,
  the profile it came from, and the reason with the two caps). It shows
  in `task status`, `get_task`, and the TUI and GUI task details, beside
  `plan.complexity`. It is an optional field added to the task record and
  the wire, the same kind of addition as `plan.complexity` (I-030).
- **R2. The daemon log only** (`task model routed` with `routed_down_from`),
  plus the model the attempt's usage already records. No format change,
  but `task status` would not say why the model changed.

### Constraints

- **A risk profile is never routed down.** A high-risk task keeps the
  model its risk routes it to (I-002, the WHY on `model_profile`). An
  attempt starting from a risk profile is capped or refused as today.
- **Unpriced models are not compared.** When the routed model or a
  candidate has no price, cost routing leaves that model alone, since its
  cost is unknown and must not be read as free.
- **No quiet fallback to the routed model.** A cheaper profile that cannot
  be built fails the attempt, as a tier profile does today.
- **A retry does not go back down to a model it escalated away from.**
  A profile earlier in the task's `escalate` chain is not a candidate.
- **Down-routing and the cap must agree.** The cap is computed for the
  model the attempt really runs on, so both decisions happen in one place.

### Recommendation

- **Candidates: A.** Profiles named `fast`, `balanced`, `powerful`, and
  the task's own profile, when declared, priced, and cheaper by dearest
  token price than the routed model. Not risk profiles, and not a profile
  earlier in the task's `escalate` chain.
- **When: 1.** Before each attempt, when the tightest budget's cap on the
  routed model is below the attempt's token limit, pick the dearest
  candidate whose cap covers the full limit. If none does, pick the
  candidate with the largest cap, but only if that cap is larger than the
  routed model's. Otherwise keep the routed model.
- **Shown: R1.** "Why did my task run on the small model?" is the question
  `task status` exists to answer. The new field needs your approval (it is a
  persisted and wire addition).

The build is one slice (I-040 S2). `charge_spend_budget` chooses the
profile and returns it for the attempt, which is built on it. The plan carries `routed`. Acceptance, with
a test seen failing first for each:

- A task with `budget-usd = 0.25`, a priced `powerful` tier routed model,
  and a declared, cheaper, priced `fast` profile runs on `fast` with the
  full 200,000-token limit. Today the same task runs on `powerful` capped
  at 25,000 tokens.
- `task status` shows the route with both caps, and the daemon log shows
  `task model routed` with `routed_down_from`.
- These are left as today: a risk-routed task, an unpriced routed model, a
  budget that covers a full attempt, and no cheaper candidate.

### Live check (2026-11-19)

I-040 S3 ran one delegated task through the [live delegation
check](../../.agents/skills/live-check-delegation/SKILL.md): a scratch
`kotelid` built from `origin/dev` at `20438dd`, the scripted stub model, and
`koteli-cli ask --yes "TARGETS: notes.md"` in a scratch git repo. `agents.toml`
gave `[agent.build]` (the turn's profile, so the task's own) `model =
"stub-dear"` and `budget-usd = 0.25`, and declared `[agent.balanced]` with
`model = "stub-cheap"` and no `fast` profile. `koteli.toml` priced
`stub-dear` at $10 and `stub-cheap` at $0.40 per million input and output
tokens. The one-file target scored `0.07 fast`. No `fast` profile is
declared, so the task started on `build`, and the budget routed it down.
From `koteli-cli task status`:

```text
 Complexity         | 0.07 fast: files 1 (+0.02), new work 1 (+0.05)
 Routed             | balanced, down from build: $0.2500 left of $0.2500: 25000 tokens on stub-dear, 625000 tokens on stub-cheap
 Attempt 1          | committed; agent 14ms; workflow 5ms; stub-cheap 2 calls: 20 in, 10 out; $0.0000
```

`task status --output json` carried `"routed": {"profile": "balanced",
"from": "build", "reason": "$0.2500 left of $0.2500: 25000 tokens on
stub-dear, 625000 tokens on stub-cheap"}`, and the daemon logged:

```text
INFO koteli_application::agent::factory: routing the attempt down to a cheaper model its spend budget affords task=task-01a1f1df-283d-7ae1-8694-f4808952ea50 budget_of=task-01a1f1df-283d-7ae1-8694-f4808952ea50 profile=balanced routed_down_from=build reason=$0.2500 left of $0.2500: 25000 tokens on stub-dear, 625000 tokens on stub-cheap
INFO koteli_application::agent::factory: task model routed task=task-01a1f1df-283d-7ae1-8694-f4808952ea50 risk="low" tier="fast" rejected_attempts=0 profile="balanced" routed_down_from="build" model=stub-cheap
```

The task merged, and `notes.md` gained the stub's marker line. A second run
with `[agent.balanced]` removed and nothing else changed showed `Routed |
-`, and its attempt ran on `stub-dear 2 calls: 20 in, 10 out; $0.0003`
under the 25,000-token cap. The stub answers within the cap, so this run
shows the route taken. It does not show a capped attempt failing, or how
well the cheaper model does (see [unknowns](#unknowns-1)).

### Unknowns

- Whether a cheaper model with a full limit finishes more often than a
  dearer model with a small cap. No recorded run had a spend budget bind.
  S3's live check shows the route taken, not the quality of the result.
- How often the cautious dearest-price cap routes down an attempt that
  would have fit. Usage split by input and output from a real run would
  show it.
- Gateway and review calls run on their own profiles and are not routed
  by cost.

## Finishing the router (design)

**Accepted by the user 2026-11-25 (I-053 S1), with the three decisions below. R1 is built (I-053 S2): an attempt that fails with `ContextOverflow` (the tool loop's guard, or a provider's `context_length_exceeded`, now mapped to it) and left a checkpoint continues at once on the declared profile with the next larger `context-window` (smallest above, by name among equals), once per task; `plan.routed` says `context window full on <model> (<n> tokens); continued on <profile> (<m> tokens)`, and every route line now reads `<profile>, routed from <profile>: …`. Seen live with two stub profiles (8,000 and 200,000 tokens): attempt 1 `retried` on `stub-small`, attempt 2 resumed from its checkpoint and `committed` on `stub-big`, `VERIFIED`. C1 is built too (I-053 S3): profiles declare `capabilities`, a task's needs come from its files ([configuration](../architecture/configuration.md#agentstoml-and-prompts)), and an attempt whose routed profile lacks one runs on the cheapest declared profile that has them all, over a cost route but under a context-window move; seen live, a Python target routed `snake, routed from build: needs python; snake (stub-python) has it`. S1 is built too (I-053 S4): a retry after an attempt that cost half of what its budgets had left moves one more link up its `escalate` chain, and is refused as `failed (budget)` when the rest cannot pay for its own tokens on the next model; seen live, a $4.50 attempt of a $5.00 budget sent its retry from `stub-build` past `mid` to `stub-top`, and with `stub-top` priced out of reach the retry was refused (`the spend budget has $0.5000 left, less than another attempt on stub-top would cost …`). N1 is built too (I-053 S5): files that import a non-Rust target (Python, JavaScript/TypeScript, Go, C/C++, Java/Kotlin, Ruby), found by the reference scanner over at most 2,000 files of the targets' languages, count as its dependents beside the code graph's Rust dependents; coupling between non-Rust targets was already counted. Seen live, `lib/shop/price.rb` required by two files scored `dependents 2 (+0.03)`. The public-API and coverage-gap factors for non-Rust targets followed (I-076 S2).** The
rows of the [model router](../../dev/gaps.md#model-router) list what is
missing: the `Specialized` tier, routing a task across providers by what it
needs, escalation driven by spend, re-routing within an attempt, and
structure factors for non-Rust targets. Every choice below is the system's,
from declared profiles, prices, and measured signals (ADR-0013).

### Evidence

- **Routing has three inputs today:** the assessed risk (`low-risk`,
  `elevated-risk`, `high-risk` profiles), the complexity tier (`fast`,
  `balanced`, `powerful`), and spend (`budget-usd` routes an attempt down to
  a cheaper declared profile, I-040). A profile's `escalate` moves a retry
  after a rejected attempt one link up; `fallback` profiles answer a call a
  provider could not serve.
- **Nothing describes what a model can do.** Profiles carry provider, model,
  context window, prices, and prompt; no capability. A task targeting an
  image or a 400 KB file runs wherever risk and tier send it.
- **A full context window ends the attempt.** The tool loop refuses a turn
  whose estimate reaches its window (`LLMError::ContextOverflow`), and a
  provider's `context_length_exceeded` maps to `InvalidRequest`; either
  fails the attempt, and its retry runs on the same model.
- **Attempts are measured and resumable.** Each attempt records its usage
  and cost (`AttemptUsage`), and a code worker checkpoints after every turn,
  so an attempt can continue elsewhere (I-051 S2, S3).
- **Complexity sees Rust only.** The code-graph dependents, coupling, and
  public-API factors read Rust; other targets score files, kind, and risk
  factors alone.

### Options and recommendations

| Gap | Recommended | Alternative |
|---|---|---|
| Re-routing within an attempt | **R1.** On `ContextOverflow` (and a provider's `context_length_exceeded`, mapped to it), the runtime continues the attempt from its checkpoint on the declared profile with the next larger `context-window` (cheapest among equals), once per attempt; none larger fails as today | R2. Compact the conversation and retry on the same model (loses detail; already done in chats) |
| Specialized tier | **C1.** Profiles may declare `capabilities = ["vision", "long-context", "<language>"]`; a task's needs come from its targets: an image file needs `vision`, a target language (`.py` → `python`) its name when some profile declares it, and targets whose estimated tokens exceed half the routed model's window need `long-context`. The routed profile is kept when it has the needs, else the cheapest declared profile that has them all; none does → routed as today, with the reason in the plan | C2. A tier picked by the task kind |
| Routing across providers by task | Covered by C1: the capability match picks a profile, and so its provider; risk, tier, and cost still choose among those that fit | — |
| Spend-driven escalation | **S1.** Before a retry, when the rejected attempt spent at least half of what the task's budget had left, the retry skips to the `escalate` profile even without a rejection count, and when the rest cannot cover one more attempt at the escalated price (from the rejected attempt's usage), the task stops with that reason instead of starting an attempt that would run out | S2. Escalate mid-attempt at a spend threshold (needs R1's handoff for a different reason; more moves per attempt) |
| Non-Rust structure | **N1.** The code graph's import references for the languages it indexes (JVM, Ruby, and those its references cover) count as dependents and coupling in the score, as Rust's do | N2. Leave non-Rust scoring as is |

### Order

R1 first (a concrete failure that ends attempts today, built on checkpoints),
then C1, then S1, then N1; each its own slice, seen live with stub providers
of different models, windows, prices, and capabilities.

### Changes for the user to decide

- Config: `capabilities` on a profile in `agents.toml` (new key; absent =
  none).
- Persisted: why an attempt moved is recorded in the existing
  `StoredRoute.reason` text of the task record's plan (`context window full
  on …`, `needs vision`, `spent 62% of the budget left`), so no field is
  added: `StoredRoute` refuses unknown fields, and a new one would make older
  daemons skip such records.
- Wire: none beyond the existing `plan.routed` text.

### Unknowns

- How often real attempts overflow their window (no measurement yet).
- Whether capability declarations match what users' providers really do.

### Decisions (accepted 2026-11-25)

1. Build R1, C1, S1, N1 in that order.
2. The `capabilities` profile key and its vocabulary (`vision`,
   `long-context`, language names).
3. Record every new move in `StoredRoute.reason` text, with no schema
   change.

## Re-routing a stalled attempt (design, I-075)

**Accepted by the user 2026-11-29 (I-075 S1), with every recommendation below; built by S2 ([what exists today](#what-exists-today)), decision 3 refined: with no stronger tier a stall warns the worker once and ends the attempt at the next stall (I-083 F33).**

### Evidence

- A worker whose context window fills fails with `LLMError::ContextOverflow`;
  the runtime then asks `reroute_for_context`, which picks the declared
  profile with the next larger window and records it as the task's
  `context_route` (`plan.routed`, reason `context window full on …;
  continued on …`), and `continue_elsewhere` re-queues the task from its
  checkpoint, once per task (`context_rerouted`) (I-053 S2).
- Nothing watches an attempt's progress: a worker whose calls keep failing,
  or that repeats one call, runs until its turn guard or budget ends it, on
  the same model.
- Tiers are the declared `fast`, `balanced`, and `powerful` profiles (I-031).

### Decisions

1. **Stall signals**, counted by the worker's loop, deterministic: (a) 4
   model turns in a row whose every tool call returned an error; (b) the
   same tool call (name and arguments) 3 times in a row; (c) for a worker
   that may write, 12 model turns with no change to its targets since the
   attempt began or since its last change. The first reached ends the
   attempt.
2. **The typed ending.** The worker fails with a new
   `AgentError::Stalled(reason)` (`reason`: `4 turns of failed tool calls`,
   `the same read_file call 3 times`, `12 turns without an edit`); its failure
   kind stays `agent`. A persisted change: an older daemon cannot read a
   journal or task record that holds it.
3. **The next tier.** From the attempt's route: the next declared tier above
   a tier profile (`fast` → `balanced` → `powerful`); from a profile that is
   no tier, the strongest declared tier that is not it. None, no checkpoint,
   or the daemon stopping: the attempt fails as today, with the stall reason.
4. **Limits.** At most once per task, apart from the context move (each
   happens at most once). The continued attempt resumes the checkpoint and
   keeps what was spent against the task's budget, as the context move does.
5. **What is shown.** The route is recorded like the context move's:
   `plan.routed` with `stalled on <model> (<reason>); continued on <tier>`,
   in `task status`, `get_task`, and the delegation report, and a warning in
   the daemon log.

### Decided

Decisions 1 to 5, accepted 2026-11-29, decision 2's persisted change (a new
error variant) among them.

## Public API and coverage gap for non-Rust targets (design, I-076)

**Accepted by the user 2026-11-29 (I-076 S1), with every recommendation below. Built by S2 ([what exists today](#what-exists-today)).**

### Evidence

- The public-API factor counts files of other Cargo packages that name a
  Rust target (`CodeGraphService::other_package_dependents`), and the
  coverage gap counts Rust targets whose public items no test names
  (`untested_targets`); a non-Rust target adds nothing to either.
- For a non-Rust target, `non_rust_dependents` already scans the project's
  files of its extension (at most 2,000, each at most 256 KiB) with the
  reference scanner and returns the files that import it (I-053 S5); they
  count as dependents.

### Decisions

1. **One scan.** Both factors come from the importers that scan already
   finds; no second pass, the same bounds.
2. **Package roots.** A file's package is the nearest directory above it
   that holds its ecosystem's manifest: `package.json` (JavaScript,
   TypeScript), `pyproject.toml`, `setup.py`, or `setup.cfg` (Python),
   `go.mod` (Go), `pom.xml`, `build.gradle`, or `build.gradle.kts` (Java,
   Kotlin), a `Gemfile` or `*.gemspec` (Ruby); without one, the project root.
   C and C++ have no manifest here, so their files share one package and add
   no public API.
3. **Public API.** An importer whose package differs from its target's
   counts, each file once, added to Rust's count.
4. **Test files.** `*.test.*` and `*.spec.*`, or under `__tests__/`
   (JavaScript, TypeScript); `test_*.py`, `*_test.py`, or under `tests/`
   (Python); `*_test.go`; under `src/test/` (Java, Kotlin); `*_spec.rb`,
   `*_test.rb`, or under `spec/` or `test/` (Ruby). A non-Rust target that
   no test file imports is untested, added to Rust's count. A target that is
   itself a test file is never untested.
5. **Shown.** As today: the factors' shares in the score, `task status`, and
   the TUI and GUI task details; no new field.

### Decided

Decisions 1 to 5, accepted 2026-11-29, for every language the scanner
reads. No config, persisted, or wire change.

## Related documents

- [Task system](../core/task-system.md)
- [Workflow](../core/workflow.md)
- [Scheduler](../core/scheduler.md)
- [Failure Mode Catalog](../quality/failure-mode.md)
