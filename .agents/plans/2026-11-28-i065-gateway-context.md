# I-065 S1 — the policy gateway's compiled context (plan)

Status: done — agreed 2026-11-28; built and seen live (T-291).

## Behavior

1. When the routing policy asks the gateway which targets must change together (`policy_gateway::ask`, only when the rules leave it open), the request gains, after its question, one message (untrusted data, source `gateway_context`): the compiled header and the targets' project memory, Semantic World facts, and recent events, under the chat projection's fixed 16 KiB (`ApplicationBehaviorFactory::chat_context`, which compiles exactly those for a list of files, renamed `files_context` since it now serves both).
2. Nothing to say (no memory, world, or journal, or nothing about the targets): no message, the request as today.
3. The answer and its use are unchanged.

## Files

`crates/application/src/agent/{policy_gateway.rs (an optional history message), factory.rs (pass it; the rename)}`, `crates/application/src/daemon/chat.rs` (the renamed call); docs (Context Compiler, adaptive orchestration's AO2b gateway), `CHANGELOG.md`, trackers.

No config, persisted, or wire change.

## Tests (each seen failing first)

The gateway's conversation carries the history after the question when given and none when not. **Live**: a two-file task on the scratch project whose rules ask the gateway; the stub logs the gateway request with the compiled header and the targets' facts.
