---
title: Smart Compaction Architecture
tags: [compaction, pipeline, ccr, compression, chat, tokens]
glossary: [Chat Compaction, Smart Compaction, CCR, LLM Session Compaction]
---

# Smart Compaction Architecture

This document separates the currently wired `/compact` behavior from the richer smart-compaction pipeline that exists as helper/prototype code or planned architecture.

## Current Implementation vs Planned Pipeline

| Surface | Status | Current behavior |
|---------|--------|------------------|
| `/compact` slash command | Implemented | Deterministic chat compaction. Keeps the last 5 messages, prepends a local summary message, archives removed messages, and resets session token usage. |
| LLM-backed session compaction | Helper code only | `PipelineOrchestrator::run_session_compaction(..., compact_backend, ...)` can call `llm_extract` when a backend is supplied, but `/compact` does not call this path. |
| Smart pipeline transforms | Helper/prototype code | `apps/tui/src/compaction/` contains safety, reformat, routing, offload, progressive, LTSC/LZW, dedup, and CCR helpers. These are not the `/compact` slash-command path. |
| `/compact deep` | Not wired | No slash-command match exists for `/compact deep`. |
| `compact_smart()` | Not wired | The current `ChatModel` exposes `default_compaction_summary()` and `compact_with_summary()`, not a user-facing `compact_smart()` method. |
| SQLite CCR | Planned/not implemented | CCR helpers are in-memory, no-op, and file-backed. There is no SQLite CCR backend in the current source. |
| `read_compacted_log` retrieval | Planned/not implemented | No tool is registered to let the LLM retrieve archived compacted messages or CCR payloads. |

## Current `/compact` Flow

The TUI slash command is deterministic and does not make an LLM call.

1. `apps/tui/src/update/chat.rs` matches `input == "/compact"` and calls `App::compact_chat_session()`.
2. `App::compact_chat_session()` syncs the chat session, refuses to compact while the agent is busy, and sets `keep = 5`.
3. `ChatModel::default_compaction_summary(5)` builds a local summary from the first line of each removed message, capped to 160 characters per snippet.
4. `ChatModel::compact_with_summary(summary, 5)` replaces the in-memory chat history with one assistant summary message plus the last 5 original messages.
5. `SessionStore::archive_compacted_messages()` writes the removed original messages to:

```text
.kxai/session/{uuid}/compactions/{ts}-raw.jsonl
```

The `{ts}` value is generated from the current timestamp in nanoseconds.

6. The active messages are appended back to the session store with zero token usage.
7. `SessionStore::update_token_usage(session_id, 0)` resets tracked session token usage.

If a chat has 5 or fewer messages, compaction is skipped and the UI reports that there is nothing to compact. If the agent is busy, compaction is skipped until the current turn finishes or is interrupted.

### Important Properties

- `/compact` is deterministic and local.
- `/compact` does not call `PipelineOrchestrator::run_session_compaction()`.
- `/compact` does not call `llm_extract::extract_session_summary()`.
- `/compact` does not emit CCR markers.
- The raw archive is a local JSONL record of removed messages. It is not currently exposed through an LLM retrieval tool.
- Token usage resets only when the session is compacted or cleared, not when the user switches agents.

## Internal Helper Code

The smart-compaction module contains reusable building blocks for a future or separately wired compaction pipeline.

| Code | Current role |
|------|--------------|
| `PipelineOrchestrator::run()` | Runs transform stages over a single content string. Not called by `/compact`. |
| `PipelineOrchestrator::run_message_compaction()` | Applies `run()` to multiple message-like strings. Not called by `/compact`. |
| `PipelineOrchestrator::run_session_compaction()` | Builds a session text, applies deterministic preprocessing, and optionally asks a supplied `ChatBackend` for an LLM summary. Not called by `/compact`. |
| `llm_extract::extract_session_summary()` | Prompted LLM summarizer used only when a caller passes `Some(compact_backend)` into `run_session_compaction()`. |
| `ccr::{InMemoryCcrStore, FileCcrStore, NoopCcrStore}` | Helper stores for hash-addressed payloads. There is no SQLite implementation today. |
| `ccr::marker_for(hash)` | Produces `<<ccr:HASH>>` markers for helper code. No current retrieval tool consumes those markers. |

## Planned Smart Pipeline

The target smart pipeline is still useful as architecture, but it should be read as planned/prototype behavior unless a call site explicitly wires it.

```text
Tool output / messages
        |
        v
PipelineOrchestrator
  1. Pre-call filtering and command quieting
  2. Safety: redact secrets, detect binary output, suppress oversized output
  3. Reformat: lossless cleanup and denser text representations
  4. Route: detect content type and command family
  5. Offload: fold bulky logs, diffs, and repeated content
  6. Progressive compression as context fills
  7. Advanced compression such as LTSC and LZW
  8. Conservative filter so a stage cannot inflate token usage
        |
        v
Compacted output plus optional CCR markers
```

### Design Heritage

Kxai's planned smart compaction borrows patterns from two open-source projects:

| Source | Key contribution |
|--------|------------------|
| [Headroom](https://github.com/chopratejas/headroom) | Content routing, CCR (Compress-Cache-Retrieve), two-phase compaction, net-cost mutation gates, and cross-session learning ideas. |
| [OpenToken](https://github.com/MrGray17/opentoken) | Pipeline staging, pre-call rewriting, command-family routing, conservative filtering, progressive disclosure, LTSC/LZW ideas, AST skeletons, deduplication, and denser text formats. |

### Planned Stages

| Stage | Intent | Current source status |
|-------|--------|-----------------------|
| Pre-call filtering | Reduce output at the source by quieting commands or blocking known bulky/generated reads. | Helper code in `precall.rs`. |
| Safety | Redact secrets, suppress binary or oversized output. | Helper code in `safety.rs`. |
| Reformat | Lossless transformations such as ANSI stripping, whitespace normalization, path shortening, URL cleanup, JSON cleanup, and TOON-style conversion. | Helper code in `reformat.rs`. |
| Routing | Detect content type and command family to choose transforms. | Helper code in `router.rs` and `offload.rs`. |
| Offload/folding | Fold diffs, logs, repeated lines, and command-family noise. | Helper code in `offload.rs`; CCR retrieval surface is not wired. |
| Progressive disclosure | Replace large content with fetchable/offloaded references as context fills. | Helper code in `progressive.rs`; not wired to `/compact`. |
| Advanced algorithms | LTSC/LZW-style repeat compression. | Helper code in `algorithms.rs`; guarded by configuration in the orchestrator. |
| Conservative filter | Keep the original output if a transform increases estimated token count. | Helper code in `conservative.rs`. |

## CCR Status

CCR means Compress-Cache-Retrieve: compacted output may carry a marker for an original payload stored by hash.

```text
hash = BLAKE3(original_payload)[0..12 bytes as hex]
marker = <<ccr:{hash}>>
```

Current helper stores:

| Store | Status |
|-------|--------|
| `InMemoryCcrStore` | Implemented helper. Process-local, capacity-limited FIFO map. |
| `FileCcrStore` | Implemented helper. Stores JSON files under a caller-provided base path. |
| `NoopCcrStore` | Implemented helper for disabled storage. |
| SQLite CCR | Not implemented. |

The `/compact` archive under `.kxai/session/{uuid}/compactions/` is separate from CCR helper storage. It preserves removed chat messages as JSONL, but no current tool reads it back into the model.

## Relationship to Knowledge Compression

[Knowledge Compression](../operations/knowledge-compression.md) describes deterministic context reduction for task and agent context assembly. This page describes chat/session compaction and the planned smart-compaction helpers around TUI conversation history. The two concerns overlap conceptually, but the current `/compact` command is its own deterministic chat-history operation.

## Related

- [Conversational Agent](../agents/conversational-agent.md)
- [Knowledge Compression](../operations/knowledge-compression.md)
- [Implementation Gaps](../../dev/gaps.md)
