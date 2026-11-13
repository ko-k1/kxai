---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-13
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-022
- **Status**: proposed
- **Outcome**: `koteli-cli config show` names the file each setting comes from (`~/.koteli/koteli.toml`, `.koteli/koteli.toml`, or `.koteli/koteli.local.toml`), shows the personal file's values, and marks a setting a project file sets but nothing applies from it, including `allow_destructive = true` from the shared file. What it prints then matches what actually applies.
- **Why now**: no Design or Not Yet Documented gap is actionable. I-017's recheck still stands: only I-021 merged since, and no design page behind those rows changed. [Ordered plan steps (S6)](gaps.md#durable-execution-runtime) still waits on `task stats` numbers, which have only just started surviving restarts. No Partial row outranks reopening this one, the only accepted design with an unbuilt part: [committed project configuration](../docs/architecture/configuration.md#committed-project-configuration-design) says "`koteli-cli config show` marks each key with the file it came from", and I-016 left that open. Today's output misleads on a security boundary:
  - It merges only the home and project files (`load_daemon_file`, `crates/application/src/daemon/config.rs:378`), so it never shows `koteli.local.toml`, where "Allow for this directory" now writes.
  - It prints `allow_destructive = true` from the shared file as if it applied, though the TUI ignores it there (`resolve_allow_destructive_in`, `apps/tui/src/app/config.rs:381`).
  - It prints keys such as `llm_provider` from a project file, though the daemon reads only `~/.koteli` (`load_user_daemon_file`, `:361`).
  - Its single "Configuration file:" line names one path for a merge of two.
- **Source gaps**: [Project chat settings](gaps.md#tui-koteli), which is Done but notes "`koteli-cli config show` does not yet say which file a key came from"; the owning page is [configuration](../docs/architecture/configuration.md#committed-project-configuration-design).
- **Scope**: S1 covers:
  - Text output: one line per file read, then each set key with its source; a key nothing applies from a project gets a note, and so does `allow_destructive = true` from the shared file, which is ignored.
  - JSON output: add `files` and a per-key `sources` map, plus `ignored` entries. `path` and `config` stay as they are.
  - The configuration page, the gaps row, and a CHANGELOG entry.
- **Non-goals**:
  - Making the daemon read project settings.
  - A trust step (option C).
  - Changing which keys a project may set.
  - `config validate` (it keeps its output).
  - The TUI and GUI.
- **Decisions to make** (CLI output, so I'm asking before S1's code). My recommendation:
  - Text output may change its layout. It is for people and nothing parses it.
  - JSON only gains fields: `config` keeps the merged values, with `allow_destructive` resolved the way the TUI resolves it, so existing readers see what applies.
  - The alternative is to keep `config` as the raw merge and report the override only under `ignored`. That leaves `config.allow_destructive` showing a value that doesn't apply.
- **First Vertical Slice**: S1. In a scratch project with a scratch HOME whose `~/.koteli/koteli.toml` sets `llm_provider`, whose `.koteli/koteli.toml` sets `allow_destructive = true` and `workers`, and whose `koteli.local.toml` sets nothing:
  - `config show` names all three files, marks `workers` as from the project and `llm_provider` as from home, and says the shared `allow_destructive = true` is ignored.
  - Adding `allow_destructive = true` to `koteli.local.toml` makes it show as applied from the personal file.
  - `--output json` carries the same.
- **Dependencies**: none.
- **Verification**:
  - Unit tests seen failing first: a source per key; the local file wins; a shared relaxation is reported ignored; a project-only daemon key is marked; JSON keeps `path` and `config`.
  - The live run above, with verbatim output.
  - The full gate, and Clippy on the latest stable.
- **Feedback checkpoint**: after S1, which also meets the exit criteria.
- **Exit criteria**: live `config show` names each key's source and what is ignored; JSON gains the new fields without dropping the old ones; the configuration page, gaps row, and CHANGELOG are updated; feedback is recorded.
- **Deferred**:
  - The TUI and GUI showing setting sources.
  - The TUI and GUI complexity display (I-021).
- **Skipped candidates**:
  - Design and Not Yet Documented: as I-017 recorded them.
  - Partial: the TUI and GUI complexity display (small: `task status` already shows it, and the TUI and GUI already show each task's plan); `AGENTS.md` in subdirectories and the coordinator's planning call (no design yet: that would be a Not Yet Documented row, not this one); I-021's Partial skips, unchanged.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | Live `koteli-cli config show` names each file it read and each key's source, says the shared `allow_destructive = true` is ignored and that a project's daemon-only key does not apply, and shows the personal file's value as applied; JSON carries `files`, `sources`, and `ignored`, and keeps `path` and `config`; unit tests seen failing first. | to create | pending |

## Last closed

I-021 (a task's plan survives a daemon restart) closed 2026-11-13 on the
user's word. S1 (T-124) gave `TaskRecord` an optional `plan` in version 1
records (approved by the user), attached by `PlanKeepingStore` as the
runtime saves a record and restored into the `PlanLog` at start, so
`task status` and `task stats` show and count plans after a restart.
Verified by unit tests seen failing first and live on a scratch daemon
with the stub model: a three-target split showed the same plan,
complexity, and `Modes: 1 small-multi-agent` before and after a `kotelid`
restart, with no `plan not kept`; gate and Clippy on Rust 1.100.0 passed
(#256). Feedback: the user closed it after S1. Deferred: ordered plan
steps (S6), decided from the `task stats` numbers once they build up; the
TUI and GUI complexity display; a live downgrade check (an older daemon
refusing a record with a plan).

## Overrides in force

None
