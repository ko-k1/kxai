---
title: Interaction Model
tags: [cli, discord, slack, api, ui, interface]
related: [../core/workflow.md, ../architecture/configuration.md]
glossary: [CLI, API, Discord Bot, Slack Bot, Web Dashboard, Event-Driven Control]
priority: required
reading_order: 8
---

# Interaction Model

## Design Principle

The system is **not an IDE** — it is a **distributed engineering runtime** that can be controlled from multiple interfaces. The primary interaction model is command/event-based, not GUI-based.

```
User
 ├── CLI          (direct command)
 ├── Discord Bot  (chat command)
 ├── Slack Bot    (chat command)
 ├── Web Dashboard (visual monitoring)
 └── API           (programmatic control)
      │
      ▼
  ┌──────────┐
  │ System   │
  │ Runtime  │
  └──────────┘
      │
      ▼
  Agent Workers
```

## CLI

Primary interface during development. Designed for scriptability and composability.

### Commands

```
Task Management:
  kxai task create      Create a new task
  kxai task list        List all tasks (with status, priority)
  kxai task status      Show task details and trace
  kxai task cancel      Cancel a running task
  kxai task retry       Retry a failed task

Agent Management:
  kxai agent list       List active agents
  kxai agent inspect    Show agent details + trace
  kxai agent kill       Terminate a specific agent

System Control:
  kxai status           System overview (agents, queue, tokens, cost)
  kxai pause            Pause task processing
  kxai resume           Resume task processing

Observability:
  kxai trace            Show trace tree for a task or agent
  kxai log              View event log (filtered)
  kxai metrics          Show system metrics

Configuration:
  kxai config show      Show current config
  kxai config set       Set config value
  kxai config validate  Validate config file
```

### Example Session

```
$ kxai task create --kind implement --scope "src/auth/" --description "Add OAuth support"
✓ Task created: task_abc123
  Dependencies resolved: 3
   · task_abc122 (Schema: User migration)
   · task_abc121 (Trait: AuthService definition)
   · task_abc120 (Tests: auth service)

$ kxai task status task_abc123
Task:     task_abc123 · Add OAuth support
Status:   Running (Worker #42, Backend Lead)
┌──────────────────────┬──────────┬────────┐
│ Phase                │ Status   │ Time   │
├──────────────────────┼──────────┼────────┤
│ Context Assembly     │ ✓        │ 0.1s   │
│ Snapshot Created     │ ✓        │ 0.05s  │
│ AI Think             │ ●        │ 1.2s   │
│ Validation           │ pending  │        │
│ Commit               │ pending  │        │
└──────────────────────┴──────────┴────────┘
Tokens: 340 used of 4000 budgeted
Model: claude-haiku (escalation: claude-sonnet)

$ kxai trace task_abc123
task_abc123: Add OAuth support
  ├── [10:20:01] WorkerSpawned      backend-worker-42
  ├── [10:20:01] ContextAssembled  2 files, 3400 tokens
  ├── [10:20:01] SnapshotCreated   /tmp/kxai/snap_abc
  ├── [10:20:02] AIThinkStarted    claude-haiku
  ├── [10:20:03] AIThinkCompleted  340/860 tokens, 1.2s
  ├── [10:20:03] ValidationStarted
  │    ├── AST     ✓
  │    ├── TypeCheck ✓
  │    ├── Lint    ✓
  │    └── Security ✓
  ├── [10:20:03] CommitProposed    1 file, +42/-5
  └── [10:20:03] CommitAccepted    merged to main
```

## Discord / Slack Bot

Planned future chat interface for quick operations. Designed for non-blocking, async control once the integration is implemented.

### Command Pattern

```
/task <kind> <scope> <description>
  Create a new task
  Example: /task implement src/auth "Add OAuth support"

/status
  Show system overview

/review <branch-or-task>
  Request review

/spawn <agent-type> <task>
  Explicitly spawn an agent for a task

/cancel <task-id>
  Cancel a running task

/trace <task-id>
  Show task trace

/metrics
  Show system metrics
```

### Bot Example

```
User: /task implement src/auth "Add OAuth login flow"

Bot: ✓ Task created: task_abc123
  ├── Kind: Implement
  ├── Scope: src/auth/
  ├── Priority: Normal
  └── Status: Scheduled (dependencies: 2)

  I'll notify you when it completes.

User: /status

Bot: System Status
  ├── Active agents: 2
  ├── Queue depth: 1
  ├── Tokens today: 12,450
  ├── Cost today: $0.31
  └── Tasks today: 5/6 passed

  Recent:
  ✓ task_abc122: Schema migration (1.2s)
  ● task_abc123: OAuth flow (running, 0.8s)
  ◌ task_abc124: Frontend form (queued)
```

## Web Dashboard

Visual interface for monitoring and management.

### Views

1. **Overview** — Active agents, queue, token usage, cost, recent events
2. **Agent Tree** — Hierarchical visualization of running agents
3. **Task Board** — Kanban-style view of task states
4. **Trace View** — Span-by-span timeline of task execution
5. **Metrics** — Graphs of system metrics over time
6. **Settings** — Configuration management

### API

Programmatic interface for integration with other tools.

```http
POST /api/v1/tasks
Content-Type: application/json

{
    "kind": "implement",
    "scope": "src/auth",
    "description": "Add OAuth support",
    "priority": 100
}

Response: {
    "task_id": "task_abc123",
    "status": "created",
    "created_at": "2026-05-11T10:20:00Z"
}
```

```http
GET /api/v1/tasks/task_abc123
Response: {
    "task_id": "task_abc123",
    "status": "running",
    "agent_id": "backend-worker-42",
    "phases": [...],
    "tokens_used": 340,
    "created_at": "2026-05-11T10:20:00Z"
}
```

```http
GET /api/v1/metrics
Response: {
    "active_agents": 2,
    "queue_depth": 1,
    "tokens_today": 12450,
    "cost_today": 0.31,
    "tasks_today": {"total": 6, "passed": 5, "failed": 1}
}
```

## Event-Driven Control

Advanced users can interact via the event bus directly:

```
Publish: TaskCreated
  → System reacts
Subscribe: TaskCompleted, TaskFailed
  → User receives notifications
```

This enables:
- CI/CD integration (e.g., automatically fix build failures)
- IDE plugins (e.g., submit tasks from editor)
- Custom automation scripts
