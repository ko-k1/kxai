# I-062 S2 — a chat turn's compiled context (plan)

Status: done — agreed 2026-11-28; built and seen live (T-284).

Builds decisions 1–4 and 6 of the [design](../../docs/semantic/context-compiler.md#the-chat-agents-projection-design-i-062) for memory and world facts (recent events are S3).

## Behavior

1. `router::named_files(message, is_file, files_of)`: the files a message names (paths, and the files defining named definitions), the same scan `route` uses, sorted, at most 8; `route` keeps its behavior.
2. For each fresh chat turn (any router mode; a retry reuses nothing new), the daemon finds the last user message's named files; when there are any, it asks the behavior factory for their history: the project memory of those files (and their dependents, as for workers) and their Semantic World facts (named definitions first, with `STALE`/`UNKNOWN` and who changed each block), and compiles them under a fixed 16 KiB with the header.
3. The compiled text (header, then the kept sections) is one more guidance message after the project instructions and the router's line (untrusted data, source `chat_context`): sent with each call of the turn, never stored in the conversation. Nothing named, or nothing kept and no notes: no message.
4. The factory's memory and world-facts helpers gain task-free forms the chat path uses; workers and reviewers are unchanged.

## Files

`crates/application/src/{router.rs, agent/factory.rs, daemon/chat.rs, daemon/bootstrap.rs}`; docs (Context Compiler "what exists today", conversational agent's guidance), `CHANGELOG.md`, trackers.

No config, persisted, or wire change.

## Tests (each seen failing first)

`named_files` for a question, a change request, paths, definitions, the cap; the chat context text for memory and facts, its header, and none when nothing is named; a turn's guidance carries `chat_context` after the instructions and it is not in the stored conversation. **Live**: the stub logs a chat turn's request for "why does `TTL` matter?": the compiled header, the memory, and `const src/auth/session.rs::TTL (… by task-…)`; a turn naming nothing has no `chat_context`.
