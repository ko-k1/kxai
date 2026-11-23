---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-24
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-046
- **Status**: approved ("approve I-046", 2026-11-24)
- **Outcome**: every client does its whole part of [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md) (Decision 8): the TUI lists the daemon's conversations, those started in `koteli-cli` or the GUI included, marking which await you; a conversation's unattended mode is shown and switched in the TUI and GUI and set by `koteli-cli ask --unattended`; the TUI shows a worker's question as a question and quits while a prompt is open (the turn keeps running); and an automated merge-gate or worker-question answer is published as `PromptResolved` like an automated tool answer.
- **Why now**: the accepted ADR's remaining parts, found unbuilt when I-045 closed; the [Daemon-owned conversations](gaps.md#sessions-and-task-ownership) row is Partial and in pre-release scope (it is not deferred), and every other Design, Not Yet Documented, and Partial part is deferred past the release by the user (2026-11-19).
- **Source gaps**: [Daemon-owned conversations every client shares](gaps.md#sessions-and-task-ownership) (Partial); owning pages: [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md), [conversational agent](../docs/agents/conversational-agent.md), [interaction model](../docs/agents/interaction-model.md).
- **Scope**:
  - S1 (TUI): the session picker lists the daemon's conversations beside local sessions, marked `awaiting you` while a prompt waits; opening one the TUI never had loads it from the daemon (`conversation.get`) into a new local session and follows a running turn.
  - S2 (all clients): unattended mode shown per conversation and switched for its next turn (`conversation.send`'s `unattended`; no new method): a TUI command, a GUI control, and `koteli-cli ask --unattended wait|automate`.
  - S3 (TUI): a worker's question shown as a question with a text box first (typed `Prompt`), and quitting while a prompt is open detaches as quitting mid-turn does.
  - S4 (daemon): an automated merge-gate or worker-question answer published as `PromptResolved` with `by_client: "automation"`.
  - S5 (live): a conversation started by `koteli-cli ask --unattended wait` waits on a worker question, a TUI lists it as awaiting, opens it, and answers; recorded in the owning page.
- **Non-goals**: remote access; the web dashboard; a method to switch the mode without a turn (ADR-0015 sets it on create or send).
- **Decisions to make**: none expected; S1 may show that listing every daemon conversation in the TUI's user-wide picker needs a project filter, which would be asked then.
- **First Vertical Slice**: S1: a TUI lists a conversation `koteli-cli` started, marked `awaiting you` while its prompt waits, and opens it, seen in a pty.
- **Dependencies**: none beyond the current code.
- **Verification**: tests seen failing first; the TUI in a pty and `koteli-cli` against a real daemon; the GUI by reducer tests (on screen UNVERIFIED unless the user's display is used with their approval); gate.
- **Feedback checkpoint**: after S1 (the first visible change), and after S5.
- **Exit criteria**: S1 to S5 done; seen live: a TUI opens a conversation another client started and answers its waiting question.
- **Deferred**: remote access; the web dashboard; GUI text answers to a typed prompt in its own box (the composer answers today).

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | A TUI lists the daemon's conversations, one `koteli-cli` started included, marked `awaiting you` while a prompt waits, and opens one it never had (loaded from the daemon, a running turn followed), seen in a pty; tests seen failing first; gate passes. | T-206 | done |
| S2 | A conversation's unattended mode is shown and switched for its next turn in the TUI and the GUI, and `koteli-cli ask --unattended automate` runs a turn whose prompts are answered by policy; gate passes. | to create | pending |
| S3 | The TUI shows a worker's question as a question with a text box, and quitting while any prompt is open detaches with the usual notice, seen in a pty; gate passes. | to create | pending |
| S4 | An automated merge-gate or worker-question answer is published as `PromptResolved` by `automation`, and a client attaching later sees it; gate passes. | to create | pending |
| S5 | Live: `koteli-cli ask --unattended wait` leaves a worker question waiting; a TUI lists the conversation as awaiting, opens it, answers in text, and the task merges; recorded in the owning page. | to create | pending |

## Last closed

I-045 (daemon-owned sessions every client can share) closed 2026-11-24 on
its exit criteria; the user moved to the next work without other feedback
("next work"). S1 (T-196) wrote [ADR-0015](../docs/adr/0015-daemon-owned-conversations.md),
accepted with unattended mode. S2 (T-197) stored conversations in the daemon;
S3a (T-198) made a TUI quit detach and catch up; S3b (T-199) added unattended
`wait` and `automate`; S4a (T-200) moved compaction and undo into the daemon
(`conversation.compact`, approved); S4b (T-201) added `UserMessage` and
`PromptResolved`; S4c (T-202) `koteli-cli chat --resume` and `conversation
list`; S4d (T-203) the GUI's conversations (on screen UNVERIFIED); S5 (T-204)
the typed `Prompt` and text answers in the GUI and `koteli-cli`; S6 (T-205)
saw it live (a TUI quit mid-turn, `koteli-cli` answered a worker's question
in text, the task merged) and fixed a replay re-asking settled prompts.
Deferred into I-046: the TUI's conversation list and question display, quit
while a prompt is open, unattended mode in the clients, and `PromptResolved`
for automated gate and question answers.

## Overrides in force

None.
