---
title: Model Router
tags: [llm, routing, cost, model-selection, escalation]
related: [../core/task-system.md, ../core/workflow.md, ../core/scheduler.md, ../quality/failure-mode.md]
glossary: [Model Router, Model Tier, Complexity Score, Fallback Chain, Cost Escalation, Provider Abstraction]
priority: required
reading_order: 7
---

# Cost-Aware Model Router

Status: **Future design** as of 2026-07-26. Current provider/model selection is
explicit configuration plus named profiles; there is no cost/complexity
router, tier enum, fallback chain, or automatic escalation. All sections below
describe a proposal.

## Design Principle

Not all tasks need the most powerful (and expensive) LLM. The system routes each task to the optimal model based on task type, complexity, cost, and latency requirements. **Cheap models first, escalate only when necessary.**

```
Task Created
    │
    ▼
┌────────────────────┐
│  Model Router      │
│                    │
│  Input:            │
│  - Task kind       │
│  - Complexity score│
│  - Required skills │
│  - Budget          │
│                    │
│  Output:           │
│  - Selected model  │
│  - Max tokens      │
│  - Fallback chain  │
└────────────────────┘
    │
    ▼
LLM Execution (with fallback)
```

## Model Tier Definitions

```rust
enum ModelTier {
    /// Fast, cheap, for simple tasks
    /// ~$0.15/M tokens, ~500ms latency
    Fast,

    /// Balanced, for normal coding tasks
    /// ~$3/M tokens, ~2s latency
    Balanced,

    /// Powerful, for complex reasoning
    /// ~$15/M tokens, ~5s latency
    Powerful,

    /// Specialized (math, vision, etc.)
    /// Varies by capability
    Specialized(ModelCapability),
}
```

## Task-to-Model Mapping

| Task Type | Complexity | Recommended Tier | Fallback Chain |
|-----------|-----------|-----------------|----------------|
| **Implement** (simple) | Low | Fast | Fast → Balanced |
| **Implement** (complex) | High | Balanced | Balanced → Powerful |
| **Refactor** (mechanical) | Low | Fast | Fast → Balanced |
| **Refactor** (architectural) | High | Powerful | Powerful |
| **Review** (formatting) | Low | Fast | Fast |
| **Review** (semantic) | High | Balanced | Balanced → Powerful |
| **Test** (simple) | Low | Fast | Fast |
| **Test** (integration) | High | Balanced | Balanced |
| **Fix** (known pattern) | Low | Fast | Fast |
| **Fix** (root cause analysis) | High | Powerful | Powerful |
| **Plan** (task decomposition) | High | Powerful | Powerful → Human |
| **Benchmark** | Low | Fast | Fast |
| **Document** | Low | Fast | Fast → Balanced |
| **Security review** | High | Powerful | Powerful → Human |

## Complexity Scoring

The complexity score is calculated deterministically (no AI involved):

```rust
struct ComplexityScore {
    total: f64,                    // 0.0 (trivial) to 1.0 (extremely complex)
    factors: Vec<ComplexityFactor>,
}

enum ComplexityFactor {
    LinesChanged(u64),
    FilesAffected(u64),
    DependenciesChanged(u64),
    RequiresArchitectureDecision(bool),
    BreaksPublicAPI(bool),
    NewFeature(bool),           // vs. bug fix
    CrossDomain(bool),          // touches multiple domains
    SecuritySensitive(bool),
    TestCoverageGap(f64),       // how much of the affected code has tests
}
```

Complexity thresholds:
```
0.0 - 0.3 → Fast tier
0.3 - 0.6 → Balanced tier
0.6 - 0.8 → Powerful tier
0.8 - 1.0 → Powerful tier + human review
```

## Cost Tracking Per Model

```rust
struct ModelCost {
    model_name: String,
    provider: String,
    prompt_token_cost: f64,      // $/1K tokens
    completion_token_cost: f64,
    avg_latency: Duration,
    avg_prompt_tokens: u64,
    capabilities: Vec<Capability>,
}
```

### Cost Escalation Flow

```
Request: "Implement User authentication endpoints"
Complexity: 0.45 (moderate)

Step 1: Try Fast model (claude-haiku)
  → Budget: 2000 tokens
  → Result: Generated basic CRUD, but missing error handling
  → Outcome: Low confidence (0.6)

Step 2: Escalate to Balanced model (claude-sonnet)
  → Budget: 4000 tokens
  → Context: Previous attempt + feedback
  → Result: Full implementation with error handling, validation
  → Outcome: High confidence (0.9) → Accept

Total cost: Fast attempt (200 tok) + Balanced (1200 tok) = $0.004
            vs. starting with Powerful: (1800 tok) = $0.027
            Savings: 85%
```

## Model Selection Algorithm

```rust
fn select_model(task: &Task, complexity: ComplexityScore) -> ModelSelection {
    // 1. Determine base tier from task kind + complexity
    let base_tier = match (task.kind, complexity.total) {
        (Implement, c) if c < 0.3 => ModelTier::Fast,
        (Implement, c) if c < 0.6 => ModelTier::Balanced,
        (Implement, _) => ModelTier::Powerful,
        (Review, c) if c < 0.3 => ModelTier::Fast,
        (Review, _) => ModelTier::Balanced,
        (Plan, _) => ModelTier::Powerful,
        (Fix, c) if c < 0.3 => ModelTier::Fast,
        (Fix, _) => ModelTier::Balanced,
        (Test, c) if c < 0.4 => ModelTier::Fast,
        (Test, _) => ModelTier::Balanced,
        _ => ModelTier::Balanced,  // default
    };

    // 2. Check task budgets
    // 3. Build fallback chain
    // 4. Return selection
}
```

## Fallback and Retry

When a model fails (timeout, error, or low confidence):

```
Attempt 1: Fast model
  → Timeout (retry with longer timeout)
Attempt 2: Fast model
  → Low confidence score
Attempt 3: Balanced model (escalate)
  → Success ✓
```

Fallback rules:
- Fast → Balanced: On timeout, error, or low confidence (<0.5)
- Balanced → Powerful: On error or low confidence (<0.4)
- Powerful → Human escalation: On error or low confidence (<0.3)
- Each escalation doubles the token budget
- Max 3 attempts per task before human escalation

## Provider Abstraction

The router supports multiple providers for the same tier:

```rust
enum Provider {
    Anthropic,
    OpenAI,
    Google,
    Local(String),      // vLLM, Ollama
}

struct ModelConfig {
    tier: ModelTier,
    provider: Provider,
    model_name: String,
    max_tokens: u64,
    timeout: Duration,
    cost_per_token: f64,
}
```

### Provider Selection

```
Preferences:
  - Fast tasks → lowest latency provider wins
  - Balanced tasks → best quality/$ ratio
  - Powerful tasks → highest capability provider
  - Fallback → alternate provider (avoid cascading provider outages)
```

## Observability

Every model routing decision is tracked:

```
Metric                          | Purpose
Model selected per task type    | Routing quality
Escalation rate per model       | Model adequacy
Cost per task kind              | Budget planning
Average latency per model       | Performance monitoring
Failure rate per provider       | Reliability
Escalation savings              | ROI of cheap-first strategy
```
