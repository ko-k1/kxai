# AO7b: the independent review runs on its own model when one is configured

Status: complete — 2026-10-28

## Goal

AO7a's reviewer is independent in context only: it asks the implementer's
own model, and "several agents can share one wrong assumption". When the
user configures a reviewer profile, the review runs on that profile's
provider and model instead, and the report says which model reviewed — a
separate one, or the implementer's — so a reader knows how independent the
review was.

## Today (checked in code)

- `ReviewModels for ApplicationBehaviorFactory` resolves the task's own
  profile (`task.agent_profile`), so the reviewer always shares the
  implementer's model.
- Profiles come from `~/.koteli/agents.toml` `[agent.<name>]`. One profile
  name already has a system role: `compactor`, which the TUI asks the
  daemon for by name (`apps/tui/src/app/chat/compaction.rs`), shipped as a
  commented example in the seeded file
  (`crates/infrastructure/src/agent_profiles.rs:452`).
- The seeded file also has `[agent.code-reviewer]`, a user-facing chat
  agent with its own prompt and tools (the TUI's Refactor agent).

## Scope

- In: an optional `reviewer` profile whose provider and model the review
  uses (never its prompt or tools: the reviewer keeps its own system
  prompt and has no tools); fallback to the task's profile when it is
  absent; a failing reviewer profile skips the review with the reason (it
  does not fall back silently); the review's recorded message names its
  model; the seeded file gets a commented `[agent.reviewer]` example;
  tests; docs.
- Out: several reviewers, choosing a reviewer per risk factor, prompts per
  profile for the reviewer, a CLI or config key beyond the profile name,
  changing `code-reviewer`.

## Decision: which profile is the reviewer

- **A (recommended): a new reserved name, `reviewer`**, like `compactor`.
  Nothing changes until a user adds it; existing configs are untouched.
- **B: reuse `code-reviewer`.** Many configs already point it at another
  provider, so independence is immediate — but it silently couples a
  user-facing chat agent to the merge path, and editing it for chat would
  change reviews.

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/reviewer.rs` | `ReviewModels::model_for` returns the backend and a label: `profile reviewer (<model>)` when the profile exists, else `the implementer's model (<model>)`; a passed or skipped review's message ends `; reviewed by <label>`; tests with a scripted `ReviewModels` |
| `crates/application/src/agent/factory.rs` | expose whether a named profile exists (or resolve `reviewer` and map "unknown profile" to the fallback) |
| `crates/infrastructure/src/agent_profiles.rs` | commented `[agent.reviewer]` example beside `compactor` in the seeded template (new files only) |
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | scenario 3 asserts the review message names the implementer's model (no reviewer profile) |
| docs | `docs/architecture/configuration.md` (reserved profile names), `docs/core/adaptive-orchestration.md` (AO7 bullet), `dev/gaps.md`, `dev/tasks.md`, `docs/vision/roadmap.md`, `CHANGELOG.md` |

## Behavior and compatibility

Without a `reviewer` profile nothing changes except the review message's
suffix. With one, reviews run on it. A new reserved profile name is a
config surface: additive, optional, documented; no migration guide. The
seeded template change affects only newly created files.

## Tests

- application: with a `reviewer` profile the review asks it and labels it;
  without one it asks the task's profile and says so; a reviewer profile
  that fails to resolve skips the review naming the error, never using the
  implementer's model instead.
- benchmark: scenario 3's message names the implementer's model.

## Verification

Focused tests, the benchmark, the full gate, strict Clippy on latest
stable. No live daemon run (a scripted `ReviewModels` covers selection).

## Risks and rollback

- A misconfigured reviewer profile skips every high-risk review; the
  report and the daemon log say why. Revert the branch.

## Approvals needed

A new reserved profile name (config surface, additive). No dependency,
deletion, rename, persisted schema, or migration guide.

## Progress log

- 2026-10-28 — drafted after #82 (AO8a merged). Next: agreement and the
  profile decision.
- 2026-10-28 — agreed ("A": a reserved `reviewer` name). Built on
  `feat/reviewer-profile`. `factory.rs` needed no change: `profiles()` is
  already public. `ReviewModels::model_for` returns a `ReviewModel` (backend
  and label); a failed review keeps its message unchanged, since it is the
  implementer's retry feedback. The benchmark now installs the real factory
  as the reviewer's model source, so its selection is what the daemon does,
  and a new "reviewed by" column shows `the implementer's model (scripted)`.
  Labels carry the model the backend resolved (`mock-backend` for the
  offline `mock` provider). Verified: `reviewer` 6 (2 new: separate
  profile vs fallback; a broken profile errors instead of falling back);
  benchmark 7 rows pass; `agent_profiles` 7; workspace tests all pass; full
  gate (10 steps, strict Clippy on Rust 1.99.1, latest stable).
