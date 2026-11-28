# I-068 S1 — recent events in the reviewer's compiled history (plan)

Status: done — agreed 2026-11-28; built and seen live (T-296).

## Behavior

`ReviewHints` gains the changed files' recent events (the factory's `recent_events_of`, the workers' and chat's selection); `compiled_hints` adds them as a third section after the project memory and Semantic World facts (source `review_recent_events`, cut at whole lines by the reviewer's budget, `UNKNOWN` when the journal cannot be read). Nothing else in the review changes.

## Files

`crates/application/src/agent/reviewer.rs`; docs (Context Compiler, adaptive orchestration's AO7a line), `CHANGELOG.md`, trackers.

No config, persisted, or wire change.

## Tests (each seen failing first)

The compiled review hints carry `review_recent_events` after the world facts; an unreadable journal is an `UNKNOWN` header line. **Live**: a reviewed task on `src/auth/session.rs` after an earlier one; the stub logs the review request with `Recent events about these files`.
