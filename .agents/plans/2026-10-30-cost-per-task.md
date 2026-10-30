# Cost per task measurement — minimal spec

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
