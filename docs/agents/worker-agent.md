---
title: Worker Agent
last_updated: 2026-07-16
---

# Worker Agent

## Current Implementation

`WorkerAgent` executes single-file task work through a real
`SamplingBackend` pipeline. It snapshots task files, assembles prompt context,
calls the model, executes repository tools, emits runtime events, and reports
`AgentOutput` changes. Repository tool writes are held in a per-worker
`WorkspaceRepository`; the shared repository is only changed later by the
validated workflow commit.

The old `MockWorkerAgent` name remains only as a temporary type alias for
compatibility. `AppBehaviorFactory` constructs `WorkerAgent` directly.

## Architecture

Common loop control lives in `kxai-core`; repository and runtime-specific
behavior stays at the edges.

| Module | Responsibility |
|--------|----------------|
| `kxai-core::tool_loop` | Generic model/tool turn loop over `ChatBackend`, `Tool`, `ToolDef`, `ToolCall`, and `ToolResult` |
| `kxai-core::chat` | Interactive conversation state, destructive-tool confirmation, and chat UI event mapping |
| `kxai-infrastructure::repository_tools` | Repository-backed `read_file`, `write_file`, `search_files`, and `grep_code` tools |
| `kxai-agents::worker` | `WorkerAgent` orchestration split across prompt, context, backend adapter, event observer, and change tracking modules |
| `kxai-agents::factory` | Stable task-to-behavior routing: multi-file tasks use `CoordinatorAgent`, single-file tasks use `WorkerAgent` |

## Boundaries

- The daemon protocol, CLI commands, HTTP/SSE routes, task structs, and event
  enum remain stable.
- Worker tools keep the existing names and core argument schemas:
  `read_file`, `write_file`, `search_files`, and `grep_code`.
- Write enforcement stays layered: task writable paths are checked by the
  worker tool and repository capabilities are still enforced by
  `CapabilityEnforcer`.
- Worker write isolation is real, but stable snapshot reads are still partial:
  reads not already in the overlay fall through to the live base repository.
  Original content hashes prevent a later commit from silently overwriting a
  concurrently modified target.
- The non-GUI verification gate is `cargo test --workspace --exclude kxai-gui`.
  The GUI remains platform/GPU-dependent and is not part of this refactor gate.

## Verified Behavior

The non-GUI workspace gate passes:

```bash
cargo test --workspace --exclude kxai-gui
```

Worker behavior is covered by tests for plain text responses, tool calls,
write-scope denial, unknown tools, output change tracking, and proof that tool
writes do not mutate the shared repository. Chat behavior continues to pass
the existing chat-agent tests while using the shared loop.
