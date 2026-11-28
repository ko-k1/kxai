---
title: Chat Compaction Architecture
tags: [compaction, chat, tokens, persistence]
glossary: [Chat Compaction, LLM Session Compaction]
related: [../agents/interaction-model.md, ../migrations/phase-12-compatibility-release.md]
priority: required
reading_order: 3
---

# Chat Compaction Architecture

Status: **Current — production path; removed prototypes are not capabilities** as
of 2026-11-24.

Conversations are compacted in the daemon, which holds the copy every client
shares ([ADR-0015](../adr/0015-daemon-owned-conversations.md)); the TUI keeps
a local copy and compacts it alone only when the daemon cannot. The
former smart-pipeline, CCR, crusher, router, offload, progressive, skeleton,
LTSC/LZW, and auto-tuning prototypes were removed in Phase 10 because they had
no production caller or retrieval contract.

## Current behavior

Manual `/compact` and automatic threshold compaction take the same path:

1. the TUI synchronizes the active tab to its session and picks a target
   (below);
2. it asks the daemon to compact the stored conversation
   (`conversation.compact` with `target_tokens`, `context_window`, and the
   message count it holds as `expected_message_count`);
3. the daemon splits history only at a complete conversation-turn boundary,
   asks its `compactor` chat profile for a summary, accepts the summary only
   when it shrinks the removed context, falls back to a structured local
   summary when the LLM fails or does not shrink, and stores the result;
4. the TUI applies the same cut (the daemon's `removed_messages`) to its local
   copy, retaining the current turn and any queued user turn, and
   transactionally persists the archive, replacement message log, and session
   index.

When the daemon cannot compact (it is not connected, is older than
`conversation.compact`, does not hold the conversation, or holds a copy of a
different length), the TUI runs the same split, summary, shrink check, and
fallback itself, against the `compactor` profile through the daemon's chat
completion, and persists as in step 4.

The application owns each compaction task. Closing its tab drops the pending
compaction and aborts the task. Only one compaction can run per tab.

## Automatic threshold

The daemon status provides a default auto-compaction flag and threshold. A
session may persist its own override. Before a prepared turn is sent, the TUI
estimates the projected request tokens and starts compaction when:

```text
projected_tokens * 100 >= context_window * threshold_percent
```

Thresholds outside 51–95 percent are rejected. If the prepared turn is still
too large after compaction, attachment fallbacks are reduced before the turn
is sent.

The two paths cut to different history budgets. `/compact` keeps history
within half the window. Automatic compaction keeps it within half the
*trigger*, less the request's fixed part (system prompt and tool definitions)
and the summary's budget, so the next request lands well below the trigger;
with the manual target it landed just under the lowest threshold and
compaction ran again before every turn. Before compacting automatically, the
TUI also estimates the request afterwards — fixed part, summary budget, kept
turns, the queued turn, and room for one more of its size — and:

- sends the turn uncompacted while only the latest turn exists, since a
  compaction keeps that turn whole and needs an earlier one to cut;
- skips compaction when the estimate is still at the trigger, because the
  fixed part takes most of the window, and says so once per tab: a larger
  window or a higher threshold is needed.

## Summary contract

`llm_extract::extract_session_summary` asks the compactor to preserve:

- the user's goal and exact outstanding requests;
- decisions and rationale;
- files, symbols, errors, constraints, and tests;
- current state and progress;
- references to relevant tool output already in the conversation.

It also tells the compactor that delegated coding tasks' outcomes (state,
verification, changed definitions) are kept outside the summary, in the
conversation ledger every later turn is given
([Context Compiler](../semantic/context-compiler.md#what-exists-today), I-069),
so the summary keeps goals, decisions with their reasons, and outstanding
requests instead of restating task results.

The prompt does not create CCR/offload markers. A candidate must be non-empty,
fit its output limit, and estimate smaller than the removed messages.

The deterministic fallback groups goals, decisions, files/symbols, tool
results, constraints, and current state. It is subject to the same shrink
check. If neither candidate shrinks, compaction fails without advancing the
session index.

## Versioned persistence

New compaction archives are structured version-1 JSON documents under:

```text
~/.koteli/session/{session-id}/compactions/{uuid}-raw.json
```

An archive records session ID, creation time, raw/replacement counts,
agent/model, cumulative token usage, telemetry, the compaction record, and the
removed messages. Existing legacy `*-raw.jsonl` archives remain untouched.

Archive, message log, and `sessions.json` updates are one recoverable
transaction. Stage files and a committed manifest live temporarily under
`~/.koteli/session/.transactions/`. Startup replays a partially applied committed
transaction and removes an uncommitted staging directory.

Ordinary chat messages do not use a transaction: each is appended to
`messages.jsonl` in one synced write, then `sessions.json` is updated. The log
is the source of truth, so a crash between the two leaves the index's message
count low until the next append recounts it. A crash mid-append leaves a torn
final line: loading skips it, and the next write copies it to
`messages.jsonl.torn-<id>` beside the log before cutting it off.

See the [0.1.0 compatibility migration
guide](../migrations/phase-12-compatibility-release.md) for format and recovery
details.

## Deliberate absences

The production crate does not contain or expose:

- CCR hash markers or a CCR storage/retrieval tool;
- a general content-routing/transformation pipeline;
- `/compact deep`;
- SQLite compaction storage;
- LTSC/LZW or source-skeleton compression;
- cross-session compaction learning.

Those ideas are not runtime capabilities. Reintroducing one requires a
separate product decision, a retrieval/security contract, bounded storage, and
tests; it is not part of this refactor.

## Related documents

- [Conversational Agent](../agents/conversational-agent.md)
- [Knowledge Compression](../operations/knowledge-compression.md)
- [Implementation Gaps](../../dev/gaps.md)
