---
title: Cost-Aware Model Router
tags: [llm, routing, cost, model-selection, escalation]
related: [../core/task-system.md, ../core/workflow.md, ../core/scheduler.md, ../quality/failure-mode.md]
glossary: [Model Router, Model Tier, Complexity Score, Fallback Chain, Cost Escalation, Provider Abstraction]
priority: required
reading_order: 7
---

# Cost-Aware Model Router

Status: **Partial — router design with a Current complexity score and tier
routing** as of 2026-11-11. Each delegated task's plan carries a rule-based complexity
score and the tier it selects, and optional `fast`, `balanced`, and
`powerful` profiles run tasks of that tier
([what exists today](#what-exists-today)). There is no cost-driven router or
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
what is known before the change exists. Each factor is normalized to 0..1
and weighted (weights sum to 1):

| Factor | Weight | Measure |
|---|---|---|
| files | 0.25 | writable targets ÷ 8, capped; any directory target or `.` counts full |
| dependents | 0.20 | files outside the targets that depend on one (code graph, one hop of the Rust module graph) ÷ 10, capped |
| coupling | 0.15 | distinct target pairs the code graph or references couple ÷ 5, capped |
| security | 0.15 | the risk has a security-sensitive factor |
| persisted or build | 0.10 | the risk has a persisted-format or build/release factor |
| areas | 0.10 | (distinct `crates/<x>`, `apps/<x>`, or top-level areas − 1) ÷ 3, capped |
| new work | 0.05 | the kind is not `fix`, `test`, `docs`, or `review` |

The tier follows the thresholds above: below 0.30 `fast`, below 0.60
`balanced`, else `powerful`. The plan log keeps the score with the plan, and
the task's record keeps both across a restart, the daemon logs it with `execution plan
compiled`, `get_task` and `list_tasks` carry it as `plan.complexity` (score,
tier, factors), and `koteli-cli task status` shows it as a `Complexity` row:
`0.16 fast: files 2 (+0.06), dependents 1 (+0.02), coupling 1 (+0.03), new
work 1 (+0.05)`. The TUI and GUI task details show the same text on a
`Complexity:` line under `Plan:`, or `-` for a task whose plan has no score
(I-030).

When `agents.toml` declares the profile named for a task's tier (`fast`,
`balanced`, `powerful`), the task's calls run on that profile's provider and
model, with the task profile's prompt and tools; a declared risk profile
(`low-risk`, `elevated-risk`, `high-risk`) for the task's risk wins over the
tier, and `escalate` chains start from whichever profile the task started on
([configuration](../architecture/configuration.md#agentstoml-and-prompts)).
The daemon logs `task model routed` with the tier, and the model that ran is
in the task's usage.

Limits: the design's lines-changed, architecture-decision, public-API, and
coverage-gap factors are not measured, since they need the finished change
or judgment; dependents come from the index as it stands, so an index not
built yet counts none; non-Rust dependents are not counted; the first
attempt's coupling question runs before the score exists; there is no
`Specialized` tier, no confidence- or spend-driven escalation, and the TUI
and GUI do not show the score.

## Related documents

- [Task system](../core/task-system.md)
- [Workflow](../core/workflow.md)
- [Scheduler](../core/scheduler.md)
- [Failure Mode Catalog](../quality/failure-mode.md)
