# AO5a: state deltas, first slice

Status: complete — 2026-10-28

## Goal

A delegated task's root (the chat turn that ran `run_coding_task`) gets
small, ordered state deltas instead of a sampled display stream: critical
events always arrive immediately, and the final report lists the evidence
each outcome rests on. The system derives every delta from the events the
runtime already journals; no agent self-report becomes a delta.

## Today (checked in code)

- `CodingTaskPipeline::settle` (`daemon/chat/coding_task.rs`) turns every
  relevant journal record into a display line and publishes at most one per
  second (`PROGRESS_MIN_INTERVAL`); lines in between are dropped, so a
  `BuildFailed` or `CommitRejected` right after a tool call can be lost.
  `ProgressSink::publish` uses `try_send`, so a full channel also drops it.
- `TaskStory` (`coding_task/report.rs`) collects reports, failures, turns,
  tool calls, and tokens; it names no commits, builds, tests, or proposals.
- The coordinator polls child states every `OUTCOME_RECONCILE_INTERVAL`
  and reads no events. The Semantic World versioned store is ⚪ Design.

## Scope

- In: `koteli_core::state_delta` (kinds, classification, ordering); the
  chat delegation's priority path and sequence/gap tracking; evidence
  references in the delegation report; tests; docs.
- Out: decision deltas (the plan and gateway outcome stay in the daemon
  log; publishing them needs a new `Event` variant, a wire change), deltas
  to the coordinator, acknowledgments from the root, a persistent evidence
  store (waits for Semantic World state), A2A messages, a delta kind on the
  wire for clients.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/state_delta.rs` (new), `lib.rs` | `DeltaKind { Progress, Critical, Evidence }`; `EvidenceRef { Proposal { id, files }, Commit(id), Build { name, passed }, Test { name, passed } }`; `StateDelta { seq, cursor, base, task, kind, evidence }`; `classify(&EventRecord) -> Option<(DeltaKind, Option<EvidenceRef>)>`: Critical for `TaskFailed`, `AgentFailed`, failed `TaskCompleted`, `BuildFailed`, `TestFailed`, `CommitRejected`, `RollbackInitiated`, `ConflictDetected`, a denied approval; Evidence for `ChangeProposed`, `CommitAccepted`, `BuildPassed`, `TestPassed`; Progress otherwise, `None` for tokens/telemetry/ticks. `DeltaLog` numbers deltas per root task (`seq`), keeps the journal cursor as the state version and the delegation's start cursor as `base`, drops a record it has seen (dedup by `EventId`), and records a gap when the journal reports one |
| `crates/application/src/daemon/chat/coding_task.rs` | `settle` feeds records through `DeltaLog`; Critical lines bypass the 1 Hz throttle and go out with a bounded `send` (not `try_send`), prefixed `critical:`; Progress keeps the throttle and says how many lines it folded (`… 4 more`); a journal gap publishes one `progress resynced` line; `progress_line` keeps its filter |
| `crates/application/src/daemon/chat/coding_task/report.rs` | `TaskStory` absorbs the log's evidence and critical deltas; the report adds `Evidence:` (proposals with their files, commits, builds and tests with pass/fail) and `Critical:` lines, so the root sees what the outcome rests on |
| docs | `docs/core/adaptive-orchestration.md` (what exists: AO5 bullet, state updates), `docs/core/event-system.md` if it describes the progress stream, `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

The chat sees every critical event of its delegated task immediately, a
count of folded routine lines, and a longer report with evidence. Text only:
`ChatAgentEvent::ToolProgress` keeps `{ task_id, text }`, so no wire,
persisted, config, or CLI change and no migration guide. `DeltaLog` is in
memory per delegation.

## Tests

- core: `classify` table over every `Event` variant (critical, evidence,
  progress, ignored); `DeltaLog` numbers in order, drops a duplicate
  `EventId`, keeps `base`, records a gap.
- application: a `BuildFailed` 10 ms after a progress line is still
  published; a full progress channel still receives a critical line within
  the bound; folded count appears on the next routine line; the report lists
  the proposal's files, the commit, and the test result of a merged task,
  and the failed build of a failed one.

## Verification

`cargo test -p koteli-core`, `-p koteli-application`; full gate; strict
Clippy on latest stable; a live check with live-check-delegation: a merged
two-target task shows `Evidence:` in the tool result, and a forced build
failure shows `critical:` in the chat progress.

## Risks and rollback

A blocking `send` for critical lines could stall `settle`; it is bounded
(≤ 1 s) and falls back to dropping with a warning. A longer report costs the
chat context; evidence lines are capped (as report lines are today). Revert
the branch.

## Approvals needed

None: no new dependency, file deletion or rename, persisted schema, or
migration guide.

## Progress log

- 2026-10-28 — drafted after #75 (AO4a merged). Next: agreement.
- 2026-10-28 — agreed ("go ahead"). Built on `worktree-state-deltas`.
  Narrowed while building, within the agreed files: the runtime journals
  only `CommitAccepted` and task/agent failures, never `Build*`, `Test*`,
  `ChangeProposed`, or `CommitRejected`, so the report's evidence is commits
  plus the critical lines; `classify` still covers every variant, and
  publishing per-check evidence (`runtime/outcome.rs`, `workflow.rs`) is
  left for a later slice. Commits name their agent, not their task, so the
  follower tracks the agents that ran the delegation's tasks, and it drains
  to the journal's end once the outcome is known (the runtime marks a task
  merged before it journals the commit). A retention gap now reopens the
  stream instead of silencing it, so `a_lost_journal_…` was rewritten.
  Verified: `state_delta` 7, `coding_task` 38 (5 new, 2 updated; 10/10
  repeat runs), `koteli-core` lib 93, `koteli-application` lib 211; full
  gate (10 steps) and strict Clippy on Rust 1.99.1 (latest stable). Live,
  with live-check-delegation on `[src/lib.rs, src/util.rs]`: both children
  merged and the tool result read `Evidence (recorded by the runtime):
  commit commit-…; commit commit-…`; a task whose validation failed streamed
  `critical: ❌ Task failed: … Validation failed: …` and its result listed
  `Critical events:`. The skill's stub logs no tool results, so a copy
  that logs them ran in the job's tmp dir.
