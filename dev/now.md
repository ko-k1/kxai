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

I-016 (state outside the repository) closed 2026-11-13 on the user's
word. S1 (T-108) designed it. S2 (T-109) moved the store and the web
cache to `~/.koteli/runtime/<project-hash>/`; S3 (T-110) moved the
daemon's endpoint record there, with an older `.koteli/daemon.json` still
read; S4 (T-111) made `/init` write only `allow_destructive`, the
`.agentignore`, and no `agents.toml`; S5 (T-112) made `/init` write an
`AGENTS.md` that a daemon turn sends as bounded, untrusted context; S6
(T-113) designed a committed `.koteli/`, and S7 (T-114) built the
accepted shape: the shared `.koteli/koteli.toml` may only tighten, "allow
for this directory" writes `koteli.local.toml`, and `/init` writes
`.koteli/.gitignore`. Verified by unit tests seen failing first and live
on scratch daemons and homes per slice (two daemons for S3, the TUI
through a pseudo-terminal for S4 and S7). Not run live: a web fetch after
the cache move. Feedback: "approve" after S2 (#233) and after S3 to S6
(#234); the user closed it. Deferred: `koteli-cli config show` naming
each key's source (an output change), in the project chat settings row;
the GUI's manual-connect field still suggests `.koteli/daemon.json`; a
chat turn rooted in a subdirectory stages there, which daemon-start
recovery does not look at; task workers do not receive `AGENTS.md`.

## Overrides in force

None
