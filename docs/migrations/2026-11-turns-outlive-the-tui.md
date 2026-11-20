---
title: Turns outlive the TUI migration
tags: [migration, compatibility, tui, daemon, conversations, behavior]
related: [../adr/0015-daemon-owned-conversations.md, ../agents/conversational-agent.md, ../agents/interaction-model.md]
priority: required
reading_order: 12
---

# Turns outlive the TUI migration

Status: **Current — migration for the release in which quitting the TUI no
longer stops its turns** as of 2026-11-20.

The daemon keeps every conversation and runs every turn
([ADR-0015](../adr/0015-daemon-owned-conversations.md), I-045 S2 and S3a).
Until this release, quitting `koteli` cancelled the turns it had started.
Now a turn keeps running in `kotelid` after the TUI that started it exits,
and finishes on its own: its answer, tool calls, and file changes land as
they would have with the TUI open.

## What changed

| Before | Now |
|---|---|
| `/exit`, `/quit`, or closing the terminal mid-turn cancelled the turn in the daemon and showed it interrupted | The turn keeps running; after the terminal is restored the TUI prints `A turn keeps running in kotelid: "<title>". Reopen koteli to follow it; press Esc twice there to stop it.` |
| Reopening the session offered `/retry` for the prompt | Reopening follows the turn while it runs, shows its answer once it finished, and offers `/retry` only when the daemon could not finish it (it stopped mid-turn, or the turn was interrupted) |
| A conversation lived only in the TUI's `~/.koteli/session/` | The daemon also stores it, per project, under `~/.koteli/runtime/<project-hash>/conversations/` ([conversational agent](../agents/conversational-agent.md#current-implementation)) |

Unchanged: `Esc` twice on a running turn still stops it in the daemon. A
turn run in the TUI's own process (no daemon) still stops when the TUI exits,
and is offered as `/retry` on reopen. A turn another TUI started, which this
one only watched, is left running, as before.

## What you need to do

Nothing for existing sessions: `~/.koteli/session/` is read as before and
never rewritten. A session the daemon has never seen is stored there the next
time it runs a turn, as an import of the TUI's copy.

Stop a turn you no longer want before you quit (`Esc` twice), or reopen
`koteli` and stop it there: a forgotten turn keeps spending tokens until it
ends.

## Mixed versions

A TUI from this release with an older `kotelid` (one without
`conversation.get`) still leaves its turns running, and a reopened TUI
follows a turn the daemon still streams (for 15 minutes after it ends). It
cannot show a turn that ended before that, or before the daemon restarted:
upgrade `kotelid` with the TUI. An older TUI with this `kotelid` behaves as
it did, cancelling on quit.

## Related documents

- [ADR-0015: The Daemon Owns Conversations](../adr/0015-daemon-owned-conversations.md)
- [Conversational agent](../agents/conversational-agent.md)
- [Interaction model](../agents/interaction-model.md#tui-koteli)
