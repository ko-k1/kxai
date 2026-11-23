---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-20
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-045
- **Status**: approved ("approve I-045", 2026-11-20)
- **Outcome**: a conversation lives in the daemon, as an opencode server's sessions do: a model turn keeps running after the client that started it exits; the TUI, `koteli-cli`, and the GUI can attach to one session at once and see the same stream; and anything the daemon asks a human (a tool permission, the merge gate, a worker's `ask_human` question) reaches every attached client in one typed shape that each can answer, in text where the prompt accepts it. A secure remote session stays a small step away.
- **Why now**: the user asked for it on 2026-11-20 ("keep llm working on daemon even exit client, so this behavior like opencode server and client. session are able to connect multiple client spaces, make this to more easier feature secure remote session"; the web dashboard excluded), to follow I-044 ("Separate Initiatives"): a recorded override by the user. Today the loop already runs in the daemon and a turn's stream outlives its connection ([daemon transports](../docs/architecture/architecture.md#daemon-transports)), but the conversation is the client's: each turn ends with a transcript the client sends back ([ADR-0005](../docs/adr/0005-daemon-owned-agent-loop.md)); quitting the TUI cancels its turns (`QUIT_CANCEL_GRACE`, `apps/tui/src/runtime.rs`); every prompt is a `ConfirmRequest` named by convention, which the GUI cannot answer in text and `koteli-cli ask` answers by itself ([who can answer](../docs/core/adaptive-orchestration.md#asking-the-delegating-human-mid-task-design)). Full proposal: [plan](../.agents/plans/2026-11-20-daemon-owned-sessions.md).
- **Source gaps**: none in [`gaps.md`](gaps.md) (a user request); owning pages: [conversational agent](../docs/agents/conversational-agent.md), [architecture](../docs/architecture/architecture.md#daemon-transports), [security model](../docs/core/security-model.md), ADR-0005 (to be superseded).
- **Scope**:
  - S1 (design, ADR): the daemon's session store (what is persisted, where, schema version, eviction), the session lifecycle (start, detach, re-attach, cancel, end), several attached clients (who sends the next message; a prompt answered once and shown resolved to the others), one typed prompt event (kind, allowed answers, whether text is accepted), compatibility with older clients and daemons, and what a remote session would add (listener, TLS, token scope) without building it; evidence with code citations, options, constraints, unknowns, a migration plan, and S2's acceptance.
  - S2 (code): the daemon keeps the conversation; a client sends only the new message; sessions survive a daemon restart; the transcript form still works for the migration release.
  - S3 (code): quitting a client detaches instead of cancelling (an explicit interrupt still cancels); reopening lists the session and follows its running turn.
  - S4 (code): the TUI, `koteli-cli chat`, and the GUI attach to one session and render the same stream; a prompt reaches all, the first answer wins, the others show it answered.
  - S5 (code): the typed prompt event, answered by the TUI, the GUI, and `koteli-cli` (`chat` and `ask`), in text where accepted.
  - S6 (live): two clients on one session; one quits mid-turn, the other answers a worker's question in text, the task merges.
- **Non-goals**: the web dashboard; remote access itself (a non-loopback listener, TLS, remote tokens are designed, not built); several human users with separate identities.
- **Decisions to make**: the ADR (S1), accepted ("accept change", 2026-11-20) with unattended mode (`wait`, 24 h by default, or `automate`), its additions approved: the `conversation.*` methods, the new events and attach `events` list, the conversation record, and `[conversations]` keys; the wire changes (a session-scoped start, the typed prompt event) and the persisted session store, ask-first ([compatibility](../.agents/rules/compatibility.md)); a `docs/migrations/` guide for the transcript-to-session change.
- **First Vertical Slice**: S1: the ADR names the store, the lifecycle, the multi-client rules, the prompt event, the compatibility plan, and S2's acceptance.
- **Dependencies**: none beyond the current code.
- **Verification**: S1: code citations, check_docs and the link check; S2 to S5: tests seen failing first, real-binary checks (the TUI in a pty, `koteli-cli`), the full gate; S6: the live run's commands and output.
- **Feedback checkpoint**: after S1 (the ADR and the wire and persisted changes need acceptance), after S3 (a turn surviving its client, the first user-visible change), and after S6.
- **Exit criteria**: S1 to S6 done; seen live: a turn finishes after its client quit, two clients share one session, and a worker's question is answered in text from a client other than the TUI; feedback recorded.
- **Deferred**: remote access; the web dashboard.

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | An accepted ADR superseding ADR-0005's client-held transcript, with the store, lifecycle, multi-client rules, typed prompt event, compatibility and migration plan, remote-session notes, and S2's acceptance; `check_docs.py` and the link check pass. | T-196 | done |
| S2 | The daemon keeps the conversation: a client sends only the new message, a session survives a daemon restart, an older client's transcript still works; tests seen failing first; gate passes. | T-197 | done |
| S3a | A TUI that quits mid-turn leaves the turn running and says so once; a new TUI shows the finished turn, from the live stream or the daemon's stored conversation (also after a daemon restart), seen in a pty; an interrupt still stops a turn; migration guide; gate passes. | T-198 | done |
| S3b | Unattended mode: a prompt with no client attached waits up to `[conversations] unattended_wait` in `wait` mode, and is answered by policy and recorded in `automate` mode; `[conversations]` keys; gate passes. | T-199 | done |
| S4a | The daemon owns the conversation's history: `conversation.compact` summarizes and rewrites the stored record, `chat_agent.undo` trims it, and the TUI sends only new messages (`conversation.send`), importing a local-only session once; tests seen failing first; seen in a pty; gate passes. | T-200 | done |
| S4b | The daemon's `UserMessage` and `PromptResolved` events, sent to attachments that name them in the attach `events` list; the TUI renders another client's message and shows a prompt answered elsewhere as answered; gate passes. | to create | pending |
| S4c | `koteli-cli chat --resume <id>` and a conversation list render the same stream and answer prompts; gate passes. | to create | pending |
| S4d | The GUI lists and attaches to conversations and renders the same stream; gate passes. | to create | pending |
| S5 | Every prompt arrives as one typed event; the GUI and `koteli-cli` answer a worker's question in text; gate passes. | to create | pending |
| S6 | Live: two clients on one session, one quits mid-turn, the other answers a worker's question in text, the task merges; recorded in the owning page. | to create | pending |

## Last closed

I-044 (transitive impact analysis) closed 2026-11-20 on its exit criteria.
The user approved it ("yes right"). S1 (T-193, #382) measured this
repository: one changed file reaches 3 files directly (median), 15 within two
hops, and 68 in its closure (max 61% of the files); second-hop files changed
with the commit 11% of the time against 27% at one hop. The user accepted
recommendation C ("accept"). S2 (T-194, #383) built it: a depth-2 walk in two
index scans per commit, a chain told only when the worker did not read the
middle file, at most 5 per notice, worded as weaker, and an optional `via` on
`ReadDependency`. S3 (T-195, #384) saw it live: a held task that read only
`src/c.rs` was told about a commit to `src/a.rs` through `src/b.rs`, in its
stream, its worker's next turn, the daemon log, and `task status`
(`affected: src/c.rs:2 uses src/b.rs → src/a.rs`). Feedback: none
("close"). Deferred: what real models do with a second-hop notice
(UNVERIFIED); impact past two hops, symbol-level impact, and the `invalid`
and `affected plan` branches.

## Overrides in force

- 2026-11-23: S4 split into S4a (the daemon owns history: compaction and undo move to the daemon, a new `conversation.compact` RPC approved by the user), S4b (shared-stream events and the TUI), S4c (`koteli-cli`), S4d (GUI), one task each; the user chose "Move them to daemon" and "Split".

- 2026-11-20: S3 split into S3a (the TUI detaches and reads the stored conversation) and S3b (unattended mode), one task each; scope unchanged.

- The user, 2026-11-20: I-045 (daemon-owned sessions every client can share) after I-044, with no source gap ("Separate Initiatives").
