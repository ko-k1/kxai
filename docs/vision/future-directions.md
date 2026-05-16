---
title: Future Directions
tags: [future, roadmap, vision, extensions]
related: [../vision/roadmap.md, ../core/scheduler.md, ../core/consistency-model.md]
glossary: [Self-Improving Scheduler, Recursive Agent, Negotiation Protocol, CRDT, Custom Agent SDK]
priority: optional
reading_order: 9
---

# Future Directions

## Overview

Beyond the 5-phase roadmap, several advanced concepts emerged from the design discussions. These are longer-term directions that extend the system's capabilities in fundamentally new ways.

## 1. Self-Improving Scheduler

The scheduler currently uses static heuristics for task priority, parallelism detection, and resource allocation. A self-improving scheduler would learn from execution history to make better decisions.

### Concept

```
Execution History
    │
    ▼
Learned Model
    │
    ├── "This repo: 3-way parallelism is optimal"
    ├── "Rust tasks: review agent is required for safety"
    ├── "Frontend tasks: speculative execution is effective"
    └── "Auth changes: must run serially to prevent conflicts"
    │
    ▼
Better scheduling decisions over time
```

### What Would Be Learned

| Decision | Learning Signal | Outcome |
|----------|----------------|---------|
| Parallelism depth | Conflict rate vs. throughput | Optimal concurrency per repo |
| Agent selection | Success rate per task type | Best agent/task matching |
| Model routing | Token cost vs. success rate | Per-task model optimization |
| Context size | Validation pass rate vs. context size | Optimal context compression ratio |
| Retry strategy | Retry success rate by failure mode | Best retry pattern per failure |

### Implementation Consideration

The learning is done by the system analyzing its own metrics — not by AI. It's a deterministic analysis of historical data, similar to database query plan optimization.

## 2. Recursive Agent Spawning (AI Creates Sub-AI)

Currently, only the coordinator can spawn agents. A recursive model would allow agents to create sub-agents for sub-tasks.

### Concept

```
Root Coordinator
  └── Backend Agent
       └── SQL Optimization Agent (created by Backend Agent)
            └── Index Analysis Agent (created by SQL Agent)
```

### Rules

- Each agent can only spawn sub-agents within its own capability domain
- Sub-agents automatically inherit a subset of the parent's capabilities
- Maximum recursion depth is bounded (e.g., 5 levels)
- Parent is responsible for sub-agent output (if sub fails, parent retries)
- Sub-agent lifecycle is tied to parent lifecycle
- All spawns are tracked in the event log with full parent chain

### Challenges

- Context compression gets harder at each level (grandparent context relevance decays)
- Error propagation (a deep failure must bubble up through the hierarchy)
- Cost tracking becomes hierarchical

## 3. AI Negotiation Protocol (AI Politics)

When agents disagree — e.g., Frontend Agent says "this API is hard to use" while Backend Agent says "this is the most performant design" — the system needs a resolution mechanism.

### Concept

```
Disagreement detected
    │
    ▼
Negotiation Phase
    │
    ├── Voting (each agent presents case)
    ├── Evidence collection (benchmarks, usage data)
    ├── Arbitration (coordinator or human decides)
    └── Resolution (binding decision, logged)
```

### Protocol

```rust
enum NegotiationMessage {
    // Propose a position
    Proposal {
        agent_id: AgentId,
        subject: String,         // What is being debated
        position: String,        // Stance
        evidence: Vec<Evidence>, // Supporting data
        priority: u8,            // How strongly held
    },

    // Counter-argument
    Rebuttal {
        agent_id: AgentId,
        target_proposal: ProposalId,
        evidence: Vec<Evidence>,
    },

    // Vote for resolution
    Vote {
        agent_id: AgentId,
        for_proposal: ProposalId,
        confidence: f64,
    },

    // Binding decision
    Resolution {
        arbitrator: AgentId,    // Coordinator or human
        decision: String,
        rationale: String,
        overrides: Vec<ProposalId>,
    },
}
```

### Resolution Strategies

| Strategy | When | How |
|----------|------|-----|
| Priority-based | One agent has clearly higher priority | Higher priority wins |
| Evidence-based | Measurable tradeoff | Data decides (e.g., benchmark numbers) |
| Voting | Peer agents can evaluate | Majority wins, coordinator breaks ties |
| Escalation | Equally strong cases | Human decides |
| Compromise | Both can be partially satisfied | Merge both approaches |

## 4. CRDT-Based Collaboration

Full eventual consistency for maximum parallelism, inspired by CRDT (Conflict-Free Replicated Data Types).

### Concept

Instead of locking and merge, allow concurrent edits that are mathematically guaranteed to converge.

```
Worker A: add_function("foo")      Worker B: add_function("bar")
    │                                    │
    └────────────► CRDT Merge ◄──────────┘
                        │
                        ▼
                  Both functions exist
                  (add is commutative)
```

### Applicability

| Operation | CRDT Compatible | Notes |
|-----------|----------------|-------|
| Add new function | Yes | Order-independent |
| Add new file | Yes | Order-independent |
| Modify existing function | No | Must be sequentialized |
| Delete function | Partial | Tombstone-based |
| Rename symbol | No | Requires coordination |

### Hybrid Approach

Use CRDT for additions (new files, new functions, new tests) and semantic locking for modifications and deletions. This captures the best of both approaches — maximum parallelism for non-conflicting changes, safety for conflicting ones.

## 5. Language-Native Interface (Discord/Slack Bot)

Beyond the CLI, a chat interface for natural language system control.

```
/task implement src/auth "Add password reset flow"
  → Task created, tracking...

/review feature-branch
  → Review agent spawned...

/status
  → 3 active agents, queue depth: 2

/metrics
  → Today: 12 tasks, $0.42 in tokens, 2 failures
```

### Architecture

```
User ⟷ Discord/Slack Bot ⟷ Event Bus ⟷ System Runtime
```

The bot is a thin adapter that converts chat commands to events on the bus. The runtime treats bot commands the same as CLI commands or API calls.

## 6. IDE Plugin

Tight integration with VS Code, JetBrains, or Helix.

### Features

- **Inline task creation** — Select code → right-click → "Fix with AI" → task created
- **Live agent tree** — See running agents in sidebar
- **Inline review** — AI review comments appear as editor annotations
- **Conflict visualization** — Semantic conflicts shown directly in code
- **Task history** — Browse completed tasks and rollback if needed

## 7. Custom Agent SDK

Allow third-party developers to write custom agents.

```
extern crate kxai_agent_sdk;

#[kxai_agent]
struct MyCustomFormatter;

#[async_trait]
impl Agent for MyCustomFormatter {
    async fn handle(&mut self, event: Event) -> Result<Vec<Action>> {
        match event {
            Event::TaskAssigned(task) => {
                // Custom logic
            }
            _ => Ok(vec![])
        }
    }
}
```

### SDK Capabilities

- Agent trait implementation
- Capability declaration (what resources this agent needs)
- Memory access (within capability scope)
- Event subscription patterns
- Custom validation hooks

## 8. Distributed Build Cache

Share AI outputs across sessions and developers.

### Concept

When two developers assign the same task (same description, same codebase state), the result should be cached and reused rather than invoking AI again.

```rust
struct CacheKey {
    task_hash: Hash,     // Hash of task description + scope
    repo_snapshot: Hash, // Hash of current repo state
    model: String,       // Which model was used
}

struct CacheEntry {
    result: Response,
    validation: ValidationReport,
    created_at: DateTime<Utc>,
    hit_count: u64,
}
```

This is especially valuable for:
- CI/CD pipelines (repeated build fixes)
- Team onboarding (common setup tasks)
- Regression testing (cached "known good" responses)

## 9. Multi-Repository Support

Extend the repository abstraction to support workspace-level analysis.

```
Workspace
 ├── repo/api-service
 ├── repo/web-app
 ├── repo/mobile-app
 └── repo/shared-types
```

Capabilities:
- Cross-repository impact analysis
- Shared service contract verification
- Coordinated multi-repo changes
- Dependency version synchronization
