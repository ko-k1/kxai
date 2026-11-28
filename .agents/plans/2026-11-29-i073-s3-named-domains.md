# I-073 S3 — named domains (plan)

Status: done — agreed 2026-11-29; built and seen live (T-312), the longest prefix winning instead of the first in the file.

Builds decision 6 of the [design](../../docs/core/scheduler.md#domain-spend-limits-and-named-domains-design-i-073).

## Behavior

1. `koteli_core::scheduler::NamedDomains` (pure): named path prefixes in config order; `of_target(target)` is the first name whose prefix the target starts with (a prefix matches whole path segments: `crates/auth/` and `crates/auth` both match `crates/auth/src/lib.rs`, neither matches `crates/authz/…`), else the area as today; `domain_of(task)` applies it to the first writable target. The free `domain_of` keeps the area-only answer for callers without names.
2. The scheduler takes them (`with_named_domains`): the domain gate, the running tasks it counts, and its wait log use the name, so `[scheduler.domains] "<name>" = N` caps a named domain.
3. The runtime's usage record takes the scheduler's names, so spend counts toward the named domain.
4. `run_coding_task`'s spend refusal and the running tasks it sums use the same names.
5. `[scheduler.named_domains."<name>"] paths = ["…", …]` parses into `NamedDomains` (an empty `paths` or a name that is not a single word of path characters is refused at start); the names are matched in the file's order, so the TOML table's order is kept (a `Vec` from an ordered map).

## Files

`crates/core/src/{scheduler.rs, runtime/mod.rs}`; `crates/application/src/daemon/{config.rs, bootstrap.rs, chat/coding_task.rs}`; docs (scheduler, configuration), `CHANGELOG.md`, trackers.

No persisted or wire change (the usage record's `domain` now holds a name when one matches). Config: compatible addition.

## Tests (each seen failing first)

Prefix matching on whole segments and the first match winning; the area as fallback; the scheduler holding a second task of a named domain at its limit and not one of another; the usage record naming the domain; config parsing and refusals; the spend refusal under a name. **Live**: `[scheduler.named_domains.auth] paths = ["src/auth/"]` with `[scheduler.spend.domains.auth] max_tokens = 20`: a task on `src/auth/session.rs` merges, the next one is refused as `domain auth`, and a task on `src/lib.rs` (`root`) still runs.
