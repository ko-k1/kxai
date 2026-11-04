---
title: Cost-Aware Model Router
tags: [llm, routing, cost, model-selection, escalation]
related: [../core/task-system.md, ../core/workflow.md, ../core/scheduler.md, ../quality/failure-mode.md]
glossary: [Model Router, Model Tier, Complexity Score, Fallback Chain, Cost Escalation, Provider Abstraction]
priority: required
reading_order: 7
---

# Cost-Aware Model Router

Status: **Future design** as of 2026-07-26. Current provider/model selection is
explicit configuration plus named profiles; there is no cost/complexity
router, tier enum, or automatic escalation. A profile's `fallback` profiles
answer the calls its provider could not serve
([configuration](../architecture/configuration.md#agentstoml-and-prompts));
that chain is static, not a tier fallback. All sections below describe a
proposal. (`Task.kind` is a free-form string, so any `match` on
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

## Related documents

- [Task system](../core/task-system.md)
- [Workflow](../core/workflow.md)
- [Scheduler](../core/scheduler.md)
- [Failure Mode Catalog](../quality/failure-mode.md)
