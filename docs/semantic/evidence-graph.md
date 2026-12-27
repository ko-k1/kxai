---
title: Evidence Graph
tags: [semantic-world, evidence, verification, epistemics]
related: [verification-model.md, semantic-block.md, causal-graph.md, ../core/workflow.md]
glossary: [Evidence Graph]
priority: recommended
reading_order: 12
---

# Evidence Graph

Status: **Partial — design, proposed; a persisted evidence store of checks, reviews, and commits linked to entities is built ([what exists today](#what-exists-today), I-055 S3), and so are a claim per acceptance criterion and a falsifier of what only a model found met ([adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today), I-070); [evidence from every change](#evidence-from-every-change-design-i-081): chat turns' and outside edits' commits and a chat turn's runs of the project's validation commands are built ([built so far](#built-so-far-i-081), I-081 S2 and S3); required evidence is Future** as of 2026-11-29.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Evidence Graph represents how claims are supported, challenged, verified, or left unresolved.

## Model

```text
Claim
  ↓
Required Evidence
  ↓
Observation
  ↓
Evidence
  ↓
Verification
  ↓
Semantic State
```

## Evidence Types

Evidence may originate from:

- repository content
- tests
- tool output
- runtime state
- logs
- external sources
- independent agent observations
- deterministic validators

## Verification

A claim should not become `VERIFIED` merely because multiple agents repeat it.

Independent verification should acquire or reference evidence.

## Adversarial Verification

A useful verification pattern is:

```text
Prover
  ↓
Claim

Falsifier
  ↓
Counter-evidence search

Deterministic Judge
  ↓
Evidence aggregation
```

The falsifier's role is to seek evidence against a claim, not merely disagree rhetorically.

## Unknown

If required evidence cannot be obtained:

```text
UNKNOWN / UNVERIFIED
```

is preferable to fabricated certainty.

## Summary

The Evidence Graph gives `koteli` a structured epistemic layer for deciding what is known, what is supported, and what remains uncertain.

## Evidence from every change (design, I-081)

**Accepted by the user 2026-11-29 (I-081 S1), with every recommendation below. Decisions 1 to 4 are built ([built so far](#built-so-far-i-081), S2 and S3).** It designs evidence from changes
no task made: chat turns' commits and checks, and edits observed outside
koteli.

### Evidence

- **Only tasks leave evidence.** `evidence_from(record, …)`
  (`crates/core/src/world/mod.rs`) derives check, review, and commit items
  from a finished task's record when the record store saves it
  (`EvidenceKeepingStore`); every `Evidence` names its `task` and
  `attempt`.
- **Other changes advance the world only.** A chat turn's commit reaches the
  world through the same `WorldObserver::committed(commit, files, session)`
  a task's does (`crates/core/src/snapshot_pins.rs`), and an outside edit
  through `WorldService::observe` (commit `outside`); both record a version
  and its entities, nothing more.
- **What readers then show.** The Semantic World section
  (`crates/application/src/world_facts.rs`) names who made a block's last
  change (`block changed at v9 by chat chat-1`) and then reads the latest
  evidence about it: a task's, now `STALE`, or `UNKNOWN: no evidence
  recorded`. `world why` reaches a chat turn or outside edit as a maker with
  nothing under it.
- **What a chat turn runs.** A turn's `bash` and `[[command_tool]]` run in
  the turn's materialized workspace; each returns `exit code: N`, or
  what killed it, and its output (`crates/infrastructure/src/tools/workspace_bash.rs`). The command
  is the model's choice. The project's own checks are the commands its
  validation runs (`ValidationConfig`: build, lint, tests).
- **Formats.** `Evidence` denies unknown fields and requires `task`; an
  older daemon skips a line it cannot read, with a warning
  (`crates/infrastructure/src/world_store.rs`).
- **Memory.** Project memory is derived from task records (`items_from`);
  a conversation's own continuity is its ledger (I-069).

### Options

| What a chat turn's check is | For | Against |
|---|---|---|
| C1. A `bash` or `[[command_tool]]` run whose command is exactly one of the project's validation commands, kept when no file it ran on changed before the turn committed | The outcome is the exit code of the project's own check; a check the turn's later edits made out of date is not kept | A test run with other flags (`cargo test -p x`) is not a check |
| C2. Every `bash` run with exit 0 | Catches every test run | `ls` passes too; the model chooses what "passed" means |
| C3. None; only the commit | Smallest | A chat-made change still reads unchecked when it was checked |

| How an item without a task is kept | For | Against |
|---|---|---|
| F1. `task` optional and a `source` (`chat:<session>` or `outside`), on the same line format | One store, one reader; an older daemon skips the new lines | The new lines are invisible to an older daemon |
| F2. A separate store per source | Older daemons untouched | Every reader joins two stores |

### Decisions

1. **Sources.** A chat turn's commit and an observed outside edit each leave
   a commit item about the entities their version changed: `committed
   src/util.rs (chat <session>)`, provenance `system`; `changed outside
   koteli; no check koteli ran covers it`, provenance `system`, outcome
   skipped. Human approvals are already a task's `gate` check and stay so.
2. **A chat turn's checks (C1).** A `bash` or `[[command_tool]]` run whose
   command, trimmed, equals one of the project's validation commands is kept
   with its exit code and the hashes of the turn's staged files then. At
   commit, each kept run whose files still hold those hashes becomes a check
   item about the version's entities, `Tests passed (chat <session>)` or
   `failed`, provenance `system` for the outcome and the run's command in
   the statement; one whose files changed later is dropped, as it checked
   other code. A run before any edit checks the files as they were and is
   kept only for unchanged files.
3. **Format (F1).** `Evidence` gains an optional `source` (`chat:<session>`
   or `outside`), and `task` becomes optional when it is set; world format
   1 stays. An older daemon skips these lines.
4. **Readers.** The Semantic World section reads them as it reads a task's
   (`commit (chat <session>): passed`, `… unchecked`), so a chat-made change
   no longer reads `UNKNOWN`; `world why` lists a version's own items under
   its chat or outside maker; `world entity` shows them with their source.
5. **Not built here.** Memory from chat turns (their continuity is the
   ledger, and a decision item rests on the file it changed, so it would go
   stale at the next edit); checks other than the project's commands (C2);
   evidence from peers; a chat commit gated on its checks (non-goal).

### Changes for the user to decide

- A persisted change, additive in kind: `Evidence` with an optional `source`
  and an optional `task` (world format 1 stays; an older daemon skips those
  lines).
- A wire change, additive: an optional `source` on an evidence summary in
  `world.entity`.
- The queue's S3 acceptance, changed by decision 5: S3 records a chat turn's
  checks; memory from chat turns is not built.

### Decided

Decisions 1 to 5, accepted 2026-11-29: commit items from chat turns and
outside edits, a chat turn's run of the project's own validation commands
as a check (C1), the optional `source` on `Evidence` (F1), the readers, and
no memory from chat turns; S3 records a chat turn's checks.

### Built so far (I-081)

Since I-081 S2 a world version no task made leaves a commit item
(`koteli_core::world::change_evidence`), recorded when the world advances: a
chat turn's commit (`committed src/util.rs (chat <session>)`, passed) and an
edit observed outside koteli (`changed src/util.rs outside koteli; no check
koteli ran covers it`, skipped), each about the version's entities, with id
`v<n>-change`, no `task`, and a `source` (`chat:<session>` or `outside`). A
task's own commit item still comes from its record. The Semantic World
section names the source where it names a task (`commit passed — committed
… (chat:<session>, v1)`), `world entity` shows it (`[commit passed · v1 ·
chat:<session>]`, `source` in its JSON, `task_id` empty), and `world why`
lists a version's items under its chat or outside maker (`recorded_as`).

Seen live with the stub (T-334): a chat turn wrote `src/util.rs` itself;
`world entity` listed its commit item, the next task's worker on
`src/util.rs` read `commit passed — committed src/util.rs (chat …)` in its
Semantic World section where it read `UNKNOWN` before, and `world why
src/util.rs::helper` showed `made_by a turn of chat …` with the item under
it.

Since I-081 S3 a chat turn's run of one of the project's validation
commands is a check of what it commits. The commands are the ones
validation runs, from the same constants (`ValidationConfig::commands`:
`cargo check --workspace --quiet`, `cargo clippy --workspace --quiet
--no-deps -- -D warnings`, `cargo test --workspace --quiet --no-fail-fast`, each while its
check is enabled; without `--workspace` until I-085 S1, and `Tests` without
`--no-fail-fast` until S2), offered only in the
`project` repository mode. A `bash` or `[[command_tool]]` run whose command
line, trimmed, equals one of them, with no `workdir`, is kept in the turn's
log (`koteli_core::turn_checks::TurnChecks`) with its exit code and the
hash of every file it ran on. At the commit the turn's repository keeps
each run for the committed files that hold the bytes it ran on, and drops
a run that covers none (a run before the edit, or one the turn's later
edits made out of date). The world records a check item per kept run
(`koteli_core::world::chat_check_evidence`): id `v<n>-check-<i>`, `Tests
passed (chat <session>): cargo test --workspace --quiet --no-fail-fast` or `… failed (exit
code N) …`,
provenance `system`, `source` `chat:<session>`, about the version's
entities in those files. The Semantic World section, `world entity`, and
`world why` (`verified_by`) read it as they read S2's commit item.

Seen live with the stub (T-335): a chat turn wrote `src/util.rs` and ran
`cargo test --quiet`; `world entity` listed `[check passed · v1 · chat:…]
Tests passed (chat …): cargo test --quiet`, `world why
src/util.rs::helper` showed it as `verified_by` under `made_by a turn of
chat …`, and the next worker on `src/util.rs` read `check passed — Tests
passed (chat …)` in its Semantic World section. A later turn that ran the
tests and then edited `helper` left only its commit item; the daemon
logged `a chat turn's check ran on other bytes than it committed; not
kept`.

### Unknowns

- How often a chat turn runs the project's exact validation command: a
  model often runs a narrower one. On the stub every scripted run was the
  exact command; on LM Studio (I-082 F14) the model ran
  `cargo test --lib util::tests`. The user kept C1 (exact command only);
  from I-082 S5 a narrower run (same program and subcommand, other
  arguments) was told in its output that it is not kept, and since I-098
  S2 (A3) it is not: the note asked the model to change its command for
  koteli's bookkeeping, and no reference harness adds one.
- A run of a project whose checks are not Cargo's: validation runs only
  Cargo commands, so such a project's chat turns keep no checks.

## What exists today

Two current mechanisms are evidence in this sense without a graph around
them: the [validation pipeline](../core/workflow.md) is a deterministic judge
for code changes (build, lint, tests), and every code-graph edge records how
it was derived (`qualified`, `self method`, `import`, `by name`, `macro`), so an answer
says how far to trust it. Since I-055 S3 each finished task's check outcomes,
review verdicts, and commit are kept as evidence linked to entities
([Semantic World](semantic-world.md#what-exists-today)).

## Related documents

- [Verification Model](verification-model.md)
- [Semantic Block](semantic-block.md)
- [Causal Graph](causal-graph.md)
- [Workflow](../core/workflow.md)
