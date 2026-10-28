# AO2d: targets that reference each other by path stay together

Status: complete — 2026-10-28

## Goal

Give non-Rust targets a deterministic coupling floor: when one target's
own content refers to another target — a Markdown link that resolves to
it, or its repository path written out — the two are coupled, and no
gateway answer or gateway failure can split them. Today only the Rust
code graph proves coupling; for every other file the split rests on the
LLM gateway alone.

## Today (checked in code)

- `ApplicationBehaviorFactory::execution_plan` takes coupling from the
  code graph for several targets (`.rs` call edges; complete only when
  every target is an indexed `.rs` file), else `Coupling::unknown()`.
- An incomplete coupling asks the gateway; its answer may only add edges
  (`GatewayAnswer::complete`), and `target_groups` unions every edge,
  complete or not.
- A gateway failure or high uncertainty leaves the coupling as it was, so
  two linked docs are split into separate sub-tasks.
- `dev/gaps.md` AO2: "Missing: structural coupling for non-Rust targets".

## Scope

- In: `koteli_core::reference_coupling::references(files)` — pure: for
  each file target, Markdown links resolving to another target and
  bounded mentions of another target's repository path, as edges; the
  factory reads the file targets (missing, non-UTF-8, or over 256 KiB
  skipped) and adds the edges before the policy decides; the edges appear
  in the daemon log and the report's plan line; a benchmark scenario;
  tests; docs.
- Out: language imports (Python, TypeScript, …), directory targets as
  sources, anchors and fragments beyond stripping them, treating the scan
  as complete, reading files outside the targets.

## Decision: is a scan with no references proof of independence?

- **A (recommended): no.** References only add edges; an incomplete
  coupling still asks the gateway. Two docs that share a term without
  linking are not proven independent.
- **B: yes, for text-only tasks.** When every target is a readable
  non-code file, the scan counts as complete and the gateway is not asked
  — one fewer model call, but a split could now separate files the scan
  could not see were related.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/reference_coupling.rs` (new), `lib.rs` | `references(&[(String, String)]) -> Vec<CallEdge>`: Markdown `](path)` relative to the file (fragments and `./` stripped, `..` resolved), and a target's path named with bounded edges (as `re_evaluation` matches paths) |
| `crates/application/src/agent/factory.rs` | read file targets, add reference edges to the coupling (keeping `complete`), log `references=` |
| `crates/application/src/agent/plan_log.rs`, `daemon/chat/coding_task/report.rs` | `PlanRecord.references`; the plan line adds `; references: docs/a.md → docs/b.md` |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | scenario 8: two docs, one links the other, the gateway answers "independent" → single, one step |
| docs | `docs/core/adaptive-orchestration.md`, `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

Linked or path-naming targets now run together where they were split;
everything else plans as before. The factory reads each file target once
more per plan (bounded). No wire, persisted, config, or CLI change; no
migration guide.

## Tests

- core: a Markdown link (relative, `./`, `..`, with a fragment), a path
  mention, a mention inside a longer path (ignored), a link to a non-target
  (ignored), a self-reference (ignored).
- application: the benchmark's scenario 8; the existing scenarios
  unchanged.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable.

## Risks and rollback

- A path mentioned in prose (a changelog naming a file) couples it too;
  coupling only joins steps, so the cost is less parallelism, never a
  broken split. Revert the branch.

## Approvals needed

One new file; no dependency, deletion, rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #84 (AO2c merged). Next: agreement and the
  completeness decision.
- 2026-10-28 — agreed ("go ahead A"). Built on `feat/reference-coupling`.
  `re_evaluation::names` is now `pub(crate)` and reused for whole-path
  mentions. `execution_plan` returns the edges with the plan, so the log
  line and `PlanRecord.references` name them. Found while running: when
  the references join every target, the decision is settled (all coupled)
  and the gateway is not asked at all — scenario 8 was renamed "linked
  docs stay together without asking the gateway". A path written inside a
  longer one (`"../docs/a.md"` in a string) is not matched, since its
  left neighbour is a path character; Markdown links resolve such relative
  forms. Verified: `reference_coupling` 3; the benchmark's eight rows pass;
  workspace tests all pass; full gate (10 steps, strict Clippy on Rust
  1.99.1, latest stable).
