# I-066 S1 — `decide` delegates a `new_task` turn without a model call (plan)

Status: done — agreed 2026-11-28; built and seen live (T-292).

Builds item 3 of the [router design](../../docs/semantic/interaction-routing.md#recommended-shape) ("a `new_task` turn calls `run_coding_task` itself … without a model call"), which I-056 S5 replaced by withholding the turn's writing tools.

## Behavior

1. With `[router] mode = "decide"`, a fresh turn routed `new_task` runs on a **routed backend** instead of the chat model: its first call answers with one `run_coding_task` tool call (description: the user's message; targets: the routed files; no criteria); its second answers with the tool's result, the task's report, as the turn's reply. Everything else is the normal turn: the tool runs through the same pipeline, approvals, and stream; the conversation stores the user's message, the tool call and result, and the reply; the routing notice is kept as today. The turn spends no chat model tokens (its usage shows none for the chat profile).
2. When the delegation's result is a refusal (the pipeline refused the task before it ran, e.g. a high-risk target without acceptance criteria), the turn's reply says so and suggests rephrasing with criteria; the next turn routes again. (A fallback to a model turn inside the same turn would need a second backend mid-turn; one turn, one backend keeps the turn simple and visible.)
3. `advise` and `off` are unchanged; under `decide`, `answer` and `control` turns are unchanged.

## Files

`crates/application/src/daemon/chat.rs` (choose the routed backend), `crates/application/src/daemon/chat/routed.rs` (the backend); docs (interaction routing "what exists today", configuration's `[router] mode`), `CHANGELOG.md`, trackers.

No persisted or wire change; the meaning of `decide` changes (opt-in; the documented one).

## Tests (each seen failing first)

The routed backend: the first call is one `run_coding_task` with the message and targets; the second returns the last tool result as the reply; it reports no tokens. **Live**: `decide` on the scratch daemon; "fix src/lib.rs" (stub counting chat requests) → a task runs and merges, the conversation has the report, and the stub saw no chat request; a high-risk target without criteria → the reply names the refusal.
