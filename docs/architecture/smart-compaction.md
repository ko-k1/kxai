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
of 2026-12-28.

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
   asks a model for a summary, accepts the summary only when it shrinks the
   removed context, falls back to a structured local summary when the LLM
   fails or does not shrink, and stores the result;
4. the TUI applies the same cut (the daemon's `removed_messages`) to its local
   copy, retaining the current turn and any queued user turn, and
   transactionally persists the archive, replacement message log, and session
   index.

The model is the `compactor` profile's when `agents.toml` has one, else the
session's own, resolved as its next turn resolves it (T-506: the profile is
commented out by default, and until then no model was asked). The TUI says so
when a compaction ended with the local summary. The summary is asked for as a
stream, though nothing shows it as it comes (T-520): asked for in one piece, a
server sends nothing before the last word, and one that needed more than two
minutes for the whole was given up on six times.

When the daemon cannot compact (it is not connected, is older than
`conversation.compact`, does not hold the conversation, or holds a copy of a
different length), the TUI runs the same split, summary, shrink check, and
fallback itself, against the same model through the daemon's chat completion
(there without a `compactor` profile the last picked model answers), and
persists as in step 4.

While a compaction runs, the row above the TUI's composer reads `Compacting the
conversation…` with a running clock, and the message it holds back stands
under it as `↳ queued  <message>` (T-521). `Esc` does not stop it: the daemon
would go on, and its copy and the tab's would differ.

The application owns each compaction task. Closing its tab drops the pending
compaction and aborts the task. Only one compaction can run per tab.

## Automatic threshold

The daemon status provides a default auto-compaction flag and threshold. A
session may persist its own override. Before a prepared turn is sent, the TUI
estimates the projected request tokens and starts compaction when:

```text
projected_tokens * 100 >= context_window * threshold_percent
```

The estimate follows what the daemon last sent for the chat (T-513): each model
call reports its size, from which the TUI takes the part that is not messages
(system prompt and tool definitions) and how the provider's count compares with
koteli's estimate of four bytes a token. Before a tab's first call, it counts
the prompt and tools the TUI knows. The context meter in the status bar and
`/context` show the same number; while a turn runs they grow with each call.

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

## The context window

The window everything here is planned with is the smaller of two:

- `context_window` in `koteli.toml` or in the agent's profile;
- what the model's provider says when the daemon asks it (T-506): LM Studio
  the window the model is loaded with (`GET /api/v0/models`,
  `loaded_context_length`), the others in their model list (`context_length`,
  `max_model_len`, Anthropic's `max_input_tokens`, Gemini's
  `inputTokenLimit`).

The daemon asks when a turn starts and for its status, waits at most 1.5 s, and
reuses the answer for 10 minutes, a local server's for 30 s, since a model may
be loaded again with another window. LM Studio says it only once the model is
loaded, and Ollama's list does not hold it; the window is unknown then, and
only the section below applies.

## When a turn fills the window

A compaction runs between turns and keeps the latest turn whole, so one long
turn can still fill the window. The tool loop then shortens the request
(`crates/core/src/tool_loop/fit.rs`, T-506), when the request reaches
`auto_compact_threshold` of a known window, or when the provider refuses it as
too long. What it leaves out, oldest first, down to half that threshold:

1. the output of tool calls the model has already answered, and the text of
   files it wrote; a note stands in its place;

and only while the request is still over 95 % of the window:

2. the middle of the newest results, when they take more than half the room;
3. earlier tool calls with their results;
4. whole earlier turns, but not a compaction's summary.

Only the request is shortened: the session, `/undo`, and a later compaction
have every message. A refusal's own counts set the window for the rest of the
turn; without counts it is taken to be a tenth under what was refused. When
nothing more can be left out the turn fails with "Context window full" and what
to do. `ContextWarning` is sent only when the shortened request is still at the
threshold.

An agent of the `agent` tool is told to answer at 80 % and shortens its requests
only at 95 %. A worker does not shorten: it goes on with a model that has a
larger window ([model router](../operations/model-router.md)).

Other harnesses make room in the same place: opencode and Claude Code leave out
old tool output and compact while a turn runs, Codex drops the oldest items.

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

The transcript the compactor reads holds each tool call and at most 2,000
characters of its result, and is cut to half the model's window: every message
shorter first, then the middle ones left out. When the model still refuses it
as too long, it is sent at half the length, up to three times. The request names
the summary's limit and allows four times as much output, which a model that
thinks first needs.

The prompt does not create CCR/offload markers. A candidate must be non-empty
and estimate smaller than the removed messages.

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
