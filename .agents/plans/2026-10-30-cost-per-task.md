# Cost per task measurement — minimal spec

Status: complete — 2026-11-03 (C1–C3 built; next is the §3 measurement: log a week of real tasks before cutting anything)

Purpose: make it possible to measure what an orchestrated agent task costs
in koteli itself. Comparisons of coding-agent harnesses keep finding that
harness differences show up in cost per task before they show up in pass
rates. koteli should have its own numbers before v1 release work begins.

koteli context (from the README): chat intent is decomposed into agent
tasks; the daemon owns state, scheduling, and event routing. Deterministic
parts belong to the system, non-deterministic parts go to AI.

## 1. Record per task (enough to aggregate later)

- task_id, start/end time, model name, routing (which agent / subagent)
- step count, tool call count
- per-step input / output / cache-read token counts
- first-call token count (the harness fixed payload: system prompt +
  tool schemas + re-sent state, approximately)
- outcome (success / failure / timeout), wall time
- task cost computed from a dated price-table snapshot

## 2. Aggregate metrics

- cost per task (mean and median, failed runs included)
- cost per solved task (total cost including failures, per success)
- tokens per solved task
- cache hit rate; fixed-payload share (first-call tokens / total input tokens)

## 3. First measurement (measure only, optimise later)

- Measure the fixed payload with a first call that only replies "OK".
  Secondary roundups report harness fixed payloads ranging roughly from
  1,894 to 31,798 tokens. Whatever the daemon adds per step (state, events)
  should show up in this number.
- Log one week of real tasks before deciding what to cut (system prompt,
  tool schemas, history re-sending). Separate cache effects from
  history-pruning effects before changing prices or prompts.

## 4. External reference ranges (secondary sources; ballpark only)

- Typical 20-step agent task: about $0.30 with caching, about $1.45 without
  (official prices as of 2026-10-23, explainer article):
  https://medium.com/@connectwithjalal/how-much-does-it-cost-to-run-an-ai-agent-the-token-math-step-by-step-2026-e2f82de745c1
- 94,000-trial roundup: Anthropic-based harnesses $0.74–$1.57 per trial,
  OpenAI-based $0.20–$0.49, open-weight $0.62–$1.96, with accuracy spread
  within a few points:
  https://www.factualminds.com/blog/harness-choice-cost-94000-trials-2026/
- Harness comparison synthesis: pass rates 50.0–66.7% while cost ranged
  $1.05–$18.34 (17.5x), attributed mainly to cache hit rate differences:
  https://autocoder.dev/blog/harness-tax-cost-per-solved-task
- Controlled comparison reported 2026-10-25 (Claude Code / OpenCode /
  mini-SWE-agent): pass rates within rerun noise, cost up to about 3x,
  driven mainly by the system prompt being re-sent at every step:
  https://www.renascence.io/news/133754/coding-agent-harnesses-pass-rates-flat-costs-can-triple

Note: these numbers include vendor-published and secondary-roundup figures.
They set the order of magnitude only. Decisions for koteli use its own logs.

## 5. Open decisions

1. Log location: integrate into the daemon event log, or a dedicated
   measurement log.
2. Subagent tasks: roll cost up into the parent task, or count separately.
3. Price table: keep a fixed snapshot of official provider prices.

## 6. Timing

Wanted before v1 release work begins, so cost regressions are visible from
the first release onward. Tracked as a known issue (see the issue linking
this plan).

## Decisions (agreed 2026-11-03)

1. Log location: finished tasks keep their usage in their task record
   (`task status`), and each finished task also appends one JSONL line to
   `~/.koteli/runtime/<project-hash>/usage.jsonl`, so aggregation is not
   capped at the 200 kept records.
2. Sub-tasks: each task records its own usage; aggregates count root tasks
   with their descendants' usage added, so solved-task metrics count each
   delegation once.
3. Prices: a user-config `[prices]` table (per-million rates per model and
   an `as_of` date). Cost is computed when read, never stored; a model with
   no price reads "unpriced", never $0. No vendor prices in code
   (`docs/operations/model-router.md`).

## Slices (one PR each)

| Slice | Builds | Verified by |
|---|---|---|
| C1 | Per-attempt usage: model, calls, tool calls, input/output/cached/cache-write/reasoning tokens, first call's input tokens, gateway and review tokens; kept in task records, on the wire, in `task status` | core, application, protocol, cli tests |
| C2 | `[prices]` config and cost per attempt and task in `task status` | config and format tests |
| C3 | `usage.jsonl` per finished task and `koteli-cli task cost` (mean/median cost per task, cost and tokens per solved task, cache hit rate, fixed-payload share) | store and aggregate tests |

## C1 plan: record usage per attempt

- `koteli_core::usage`: `AttemptUsage` (serde) and `UsageTally`, a shared
  per-attempt sum the `Mailbox` carries like its `WaitClock`, so the runtime
  reads it on a failed attempt too.
- Worker: its loop observer adds each response's provider usage and tool
  calls; a call without provider usage counts as estimated.
- `Authorized` (application factory) adds the attempt's gateway tokens.
- Review: the `Review` check's `CheckRun` carries the tokens it spent, so the
  last attempt's review is counted where it ran.
- `AttemptTiming.usage: Option<AttemptUsage>` — optional, so v1 records
  without it still read and older builds ignore it (no version bump).
- Wire: `TaskAttempt.usage` (optional); `task status` prints a usage line
  per attempt.

## C3 plan: usage log and `task cost`

- `koteli_core::usage`: `UsageRecord` (versioned: task, parent, session,
  final state, times, each attempt's outcome and usage), the `UsageLog`
  trait, and `CostReport`, which rolls each task into its root (parent
  chain within the log) and computes the metrics at a `PriceTable`.
- Runtime: on `TaskCompleted`/`TaskFailed` it sends `AppendUsage` to the
  snapshot writer beside `SaveTask` (same stop exemption).
- Infrastructure: `JsonlUsageLog` at `runtime/<project-hash>/usage.jsonl`,
  one line per finished task; reading skips and counts unreadable lines.
- `koteli-cli task cost`: the project is the running daemon's
  `project_root`, else the discovered project root; prices come from the
  same `koteli.toml` levels. Text and JSON output. Reads files only.

## Progress log

- 2026-11-03: decisions agreed; C1 started.
- 2026-11-03: C1 built. Usage reaches the runtime through the mailbox
  tally, so failed attempts keep theirs; review tokens ride on the Review
  check's `CheckRun`. Not covered: an attempt a daemon stop interrupted
  (its restored timing has no usage), and the policy gateway's tokens when
  behavior creation fails before an agent runs. Next: C2.
- 2026-11-03: C2 built. `[prices]` in `koteli.toml`, costed when a task is
  read; cost is integer micro-USD. Found and fixed: the OpenAI-compatible
  adapter left reasoning inside `output_tokens` while every sum added
  `reasoning_tokens` again (Gemini reports them apart, per Google's
  UsageMetadata reference). Gateway and review tokens stay unpriced: their
  model is not recorded. Next: C3.
- 2026-11-03: C3 built. `usage.jsonl` appended by the runtime's writer on
  each task end (not on a stop; an interrupted task is logged once at the
  next start), `koteli-cli task cost` over it. Found: the daemon reads
  `[prices]` from `~/.koteli/koteli.toml` only, so C2's docs saying a
  project's file replaces it were wrong; corrected, and `task cost` loads
  prices the same way. Live-checked the CLI on a scratch HOME with a torn
  line and hand-checked totals. Open: gateway and review models are not
  recorded, so their tokens stay unpriced; the log only grows.
