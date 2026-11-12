---
title: Vision
tags: [philosophy, core, design-principle, orchestration]
related: [../architecture/architecture.md, ../core/workflow.md, ../vision/roadmap.md, ../operations/node-graph.md]
glossary: [AI as cognition, chat-first, system-first, deterministic core, node graph, orchestration]
priority: required
reading_order: 1
---

# Vision

Status: **Future — product vision, not a Current capability matrix** as of
2026-11-11. Current behavior is defined by the architecture, package, and
interaction pages; the [roadmap](roadmap.md) says which parts of this vision
are built.

## Core Principle

**AI is cognition, not infrastructure.**

koteli is built on a single design principle: **AI should never be the system itself — it should be the reasoning engine that the system invokes for semantic work.**

Most AI "tools" are thin wrappers that treat the LLM as the entire application. koteli takes the opposite approach: a deterministic runtime orchestrates agents, while AI provides the semantic reasoning layer on top.

## Scope: Any Knowledge Work

koteli is **not** limited to software development. The same orchestration layer that spawns a code-writing agent can spawn an OSINT researcher, a literature analyst, a creative writer, or a data scientist. Task types are open-ended — the AI determines what kind of work is needed from context.

| User Type | Example Work |
|-----------|-------------|
| Developer | Code generation, refactoring, debugging, review |
| Researcher | OSINT, literature search, data analysis |
| Creator | Document generation, content creation |
| Analyst | Data processing, report generation |
| General | Research, planning, problem-solving |

## Target interaction model: Chat-First

The product direction is natural conversation:

1. **Chat** — Express your intent naturally ("research the auth landscape and write a comparison")
2. **AI decomposes** — The AI breaks your request into subtasks behind the scenes
3. **Orchestration** — Agents spawn for each subtask, visible in the node graph
4. **Live visualization** — Watch agents think, use tools, and produce results as a node graph
5. **Inspect** — Click any node to see agent thinking context, tool calls, output

Current CLI, TUI, and GUI chat use the shared conversational tool loop, and
`koteli` and `koteli-cli` without a subcommand open chat. The TUI, the web
dashboard, and the GUI draw the agent graph with clickable cards
([node graph](../operations/node-graph.md)). General decomposition into
arbitrary knowledge-work agents and the full sequence above are Future. Per [ADR-0012](../adr/0012-sessions-own-orchestration.md) a
session is the frame of work, its graph shows and controls the agents
orchestrating it, and only agents create tasks: every human task-creation
path, `task create` included, is removed.

## Target system responsibility (deterministic)

The target is for deterministic code to own everything that can be automated.
Current runtime/scheduler/event/repository responsibilities are documented in
their source-backed pages; memory and OS sandboxing beyond the optional OCI
container for `bash` are Future.

- Agent orchestration and lifecycle management
- Event routing and message passing
- Node graph state tracking
- Session persistence and memory
- Tool execution and sandboxing
- Retry and failure recovery
- Token and resource budgeting

## AI Responsibility (Non-Deterministic)

AI handles everything that requires semantic understanding:

- Intent interpretation and task decomposition
- Research, analysis, and synthesis
- Code, text, and content generation
- Planning and architecture decisions
- Creative problem-solving
- Root cause analysis

## The Orchestration Pattern

```
user chat → AI interprets intent
    → AI creates sub-tasks (internal)
    → System spawns agents for each sub-task
    → Agents execute with tool-use
    → Node graph updates live
    → Results stream back to chat
```

## Design Philosophy

- **Chat-first** — Natural conversation is the primary UX. Tasks are generated internally by AI.
- **System-first, AI-assisted** — The runtime is a deterministic state machine. AI operates on top.
- **Open task types** — No fixed categories. AI determines the kind of work from context.
- **Live orchestration** — Every agent is a node in a live graph. Click to inspect thinking and output.
- **Any knowledge work** — Not just code. Research, writing, analysis, design — any task.
- **AI as pluggable engine** — The LLM backend is a replaceable component behind a `SamplingBackend` trait.
- **Observability by default** — Every AI action must be traceable to its decision and context.

## Non-Goals

- Fully autonomous AGI
- Replacing human judgment
- Shared mutable memory between agents
- Unrestricted agent permissions
- Blocking the runtime on AI responses

---

## Related documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | Implements this vision as a concrete system structure |
| [Node Graph](../operations/node-graph.md) | Live agent orchestration visualization |
| [Roadmap](../vision/roadmap.md) | Phased plan to build toward this vision |
| [Glossary](../glossary.md) | Terminology used throughout this document |
