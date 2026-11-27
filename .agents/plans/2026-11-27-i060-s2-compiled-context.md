# I-060 S2 — workers' context through the Context Compiler (plan)

Status: done — agreed 2026-11-27; built and seen live (T-276). Stacked on #483 (S1).

Builds decisions 1–5 of the [design](../../docs/semantic/context-compiler.md#the-first-compiled-projection-design-i-060) for workers.

## Behavior

1. `koteli_core::context` (pure): `budget(context_window)` = 25 % of the window at 4 bytes a token, else 64 KiB, at least 16 KiB; `compile(world_version, budget, sections)` fills optional sections in order (instructions, code map, project memory, recent events; world facts come in S3), a whole section or, for a list, the whole lines that fit after its first (preamble) line, and returns their messages plus a header.
2. The header, first among the context messages (untrusted data, source `worker_context_header`): `Compiled context at world v<N>: <used> of <budget> bytes for hints.` then one line per section that was cut or left out: `Omitted: recent events (3 of 8 lines; budget)`, `Omitted: code map (budget)`, `UNKNOWN: project memory (the store could not be read)`. No header line for a section with nothing to say. Without a world (memory mode) the header says `world unknown`.
3. `assemble_context` keeps the task, retry feedback, target files, and `Cargo.toml` as they are (required, 4 MiB failure) and hands the optional blocks to the compiler; their messages keep today's source tags. Memory and recent events now count against the budget.
4. The factory gives the worker the world version (a `WorldClock`, created before the factory in bootstrap) and says when the memory or the journal could not be read (`UNKNOWN`), instead of only logging it.

## Files

`crates/core/src/{context.rs, lib.rs}`; `crates/agents/src/worker/{context.rs, tests.rs}`; `crates/application/src/{agent/factory.rs, daemon/bootstrap.rs}`; docs (Context Compiler "what exists today", worker context in the agents docs if they list blocks), `CHANGELOG.md`, trackers.

No config, persisted, or wire change.

## Tests (each seen failing first)

Budget from a window and the floor; order and whole-or-nothing; list sections cut at whole lines with an `Omitted` count; `UNKNOWN` lines; no line for an empty section; header world version; a worker's first request starts its hints with the header and keeps the tags; memory counted in the budget. **Live**: the stub logs a worker's first request: the header with the world version; with a tiny `context_window` profile, `Omitted` lines appear.
