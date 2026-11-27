# I-057 S2 — domains and their limits (plan)

Status: done — agreed 2026-11-27; built and seen live (T-263).

Builds items 1 and 2 of the [scheduler design](../../docs/core/scheduler.md#domains-scoring-and-deadlock-design-i-057).

## Behavior

1. **Domain** (`koteli-core::scheduler`): a task's domain is `execution_plan::area_of` of its first writable target (`root` for the project root's area); no writable target, no domain.
2. **Limits**: `DomainLimits { default: usize (0 = none), by_domain: {area: n} }`, given to the scheduler (`with_domain_limits`). A queued task whose domain already has its limit of running tasks (not counting its own ancestors, which wait for their children) waits; the wait is reported once per blocker like a write wait (`TaskBlocked` naming the lowest-id running task of that domain) and logged with the domain and its limit.
3. **Config**: `[scheduler] domain_limit = N` and `[scheduler.domains] "<area>" = N` in `koteli.toml` (unknown keys refused; a limit of 0 means none).

## Files

`crates/core/src/scheduler.rs`; `crates/application/src/daemon/{config.rs, bootstrap.rs}`; docs (scheduler, configuration), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

Scheduler: two tasks of a domain capped at 1 run one after the other while a task of another domain runs beside them; the default cap applies to every domain and a per-domain cap beats it; a task without targets is never limited; a parent waiting for its children does not count against their domain; the wait is reported once. Config: both keys read, unknown key refused. **Live**: stub copy holding each worker 15 s; `[scheduler.domains] "src" = 1` with three `ask`s (two on `src/…`, one on `docs/…`): the docs task holds beside the first src task; the second src task starts after the first ends.
