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

None

## Last closed

I-022 (`config show` names each setting's source) closed 2026-11-13 on
the user's word. S1 (T-125) added `load_layered_daemon_file`, which reads
the home, shared project, and personal `koteli.toml` files level by level.
`koteli-cli config show` now lists the files, each key's source, and
under "Set but not applied" what nothing applies: a shared
`allow_destructive = true`, a project file's daemon keys, and personal-file
keys other than `allow_destructive`. JSON keeps `found`, `path`, and
`config` (with the resolved `allow_destructive`, the user's choice) and
adds `files`, `sources`, and `ignored`. Verified by unit tests seen failing
first and live with the real `koteli-cli` in a scratch home and project;
gate and Clippy on Rust 1.100.0 passed (#258). Feedback: the user closed it
after S1. Deferred: one shared `allow_destructive` resolution for the TUI
and the CLI (today the rule is in both); `config` JSON fields for tables
such as `[validation]`; the TUI and GUI showing setting sources; the TUI
and GUI complexity display (I-021).

## Overrides in force

None
