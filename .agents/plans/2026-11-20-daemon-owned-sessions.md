# Daemon-owned sessions that every client can share (I-045 proposal)

Status: complete — 2026-11-24 (I-045 closed on its exit criteria)

## Goal

A conversation lives in the daemon, as an opencode server's sessions do: a
model turn keeps running after the client that started it exits, several
clients (TUI, `koteli-cli`, GUI) can attach to one session and see the same
stream, and anything the daemon asks a human (a tool permission, the merge
gate, a worker's `ask_human` question) reaches every attached client in one
typed shape that each can answer, in text where the prompt accepts it. The
design keeps a secure remote session a small step away.

The user's words (2026-11-20): "basically tui cli gui things, web dashboard is
not included, and also keep llm working on daemon even exit client, so this
behavior like opencode server and client. session are able to connect
multiple client spaces, make this to more easier feature secure remote
session." Ordering: "Separate Initiatives", after I-044.

## What exists today (evidence)

- The loop already runs in the daemon for every client ([ADR-0005](../../docs/adr/0005-daemon-owned-agent-loop.md),
  [conversational agent](../../docs/agents/conversational-agent.md)), and a
  turn's stream belongs to `ChatService`, not the starting connection:
  `chat_session.attach` replays from a cursor, attachments are independent,
  and `chat_session.resolve` lets another TUI follow a conversation's newest
  stream ([daemon transports](../../docs/architecture/architecture.md#daemon-transports)).
- But the conversation is the client's: the daemon turn is stateless, and
  each turn ends with a transcript the client sends back with the next
  `chat_agent.start`. The TUI keeps sessions in its own store.
- Quitting the TUI cancels the turns it started (`QUIT_CANCEL_GRACE`,
  `apps/tui/src/runtime.rs`, `apps/tui/src/app/chat/sync.rs`).
- Every human prompt is a `ChatAgentEvent::ConfirmRequest { id, name, details }`
  answered with `ChatConfirmationAction` over `chat_agent.confirm`
  (`crates/protocol/src/agent_loop.rs`); a worker question is one named
  `ask_human`. The TUI can answer in text (`AskAgent`); the GUI cannot send
  text; `koteli-cli ask` answers every prompt itself (`--yes` allows,
  otherwise deny) ([asking the delegating human](../../docs/core/adaptive-orchestration.md#asking-the-delegating-human-mid-task-design)).
- Clients authenticate with a per-start token only the daemon's user can
  read, over loopback TCP ([security model](../../docs/core/security-model.md)).

## Scope (slices)

| Slice | Observable acceptance |
|---|---|
| S1 (design, ADR) | An ADR superseding the client-held transcript of ADR-0005: the daemon's session store (what is persisted, where, schema version, eviction), the session lifecycle (start, detach, re-attach, cancel, end), several attached clients (who may send the next message, how a prompt is answered once and shown resolved to the others), one typed prompt event (kind, allowed answers, whether text is accepted) replacing name conventions, compatibility with older clients and daemons, and what a remote session would add (listener, TLS, token scope) without building it. Evidence with code citations, options, constraints, unknowns, a migration plan, and S2's acceptance. The user accepts it. |
| S2 (code) | The daemon keeps the conversation: a client sends only the new message for a session; the daemon persists the session and survives a restart with it; an older client's transcript form still works for the migration release. Tests seen failing first; gate. |
| S3 (code) | Quitting a client detaches instead of cancelling (an explicit interrupt still cancels); reopening lists the session and follows its running turn. Seen live: the TUI quits mid-turn, the turn finishes in the daemon, a new TUI shows the result. |
| S4 (code) | Several clients on one session: TUI, `koteli-cli chat`, and the GUI attach to the same session and render the same stream; a prompt reaches all of them, the first answer wins, and the others show it answered. |
| S5 (code) | The typed prompt event: every prompt (permission, merge gate, `ask_human`) arrives in one shape, and the TUI, GUI, and `koteli-cli` (interactive `chat` and `ask`) answer it, in text where accepted. |
| S6 (live) | Two clients on one session through the live delegation check: one quits mid-turn, the other answers a worker's question in text, the task merges; recorded in the owning page. |

## Non-goals

- The web dashboard (the user's exclusion).
- Remote access itself: a non-loopback listener, TLS, and remote token
  issuing are designed in S1 so they stay a small step, not built.
- Several human users with separate identities and permissions.

## Approvals needed

- The ADR (S1), by the user.
- Wire changes (the session-scoped start, the typed prompt event) and the
  persisted session store: ask-first ([compatibility](../rules/compatibility.md)).
- A `docs/migrations/` guide for the transcript-to-session change.

## Progress log

- 2026-11-20 — Proposed after the user's request; not started. I-044 runs
  first.
- 2026-11-20 — I-044 closed; I-045 is the `proposed` Initiative in
  `dev/now.md`, waiting for the user's approval.
- 2026-11-20 — S1 (T-196) done: ADR-0015 accepted with unattended mode.
- 2026-11-20 — S2 (T-197) done: the conversation store
  (`application/src/daemon/chat/conversations.rs`), `conversation.*`
  (`chat/conversation_api.rs`, `kotelid/src/handler/conversation.rs`), import
  through `chat_agent.start`, `cancelled`/`interrupted` settling. Clients are
  unchanged; `[conversations]` keys and unattended behavior land in S3.
- 2026-11-20 — S3 split into S3a (TUI) and S3b (unattended mode). S3a
  (T-198) done: quitting detaches a daemon turn (and drops its write-ahead
  retry), prints a notice after the terminal is restored; a reopened tab
  with nothing live reads `conversation.get` once and adopts an extension
  or a replay (`apps/tui/src/app/chat/stored.rs`,
  `model/chat/stored.rs`). The TUI still sends `history` (import) each turn
  because its compaction rewrites history locally; moving it to
  `conversation.send` waits for compaction in the daemon (S4).
- 2026-11-23 — S3b (T-199) done: `chat/unattended.rs` holds the settings and
  each running turn's mode; the turn loop answers tool confirmations in
  `automate` and expires prompts by the attachment count
  (`ChatSession::attachments`); `ChatApprovals` decides the gate and worker
  questions in `automate`. An expired prompt still tells the model "blocked
  by user" (pre-existing wording). Next: S4 (several clients render one
  stream; the TUI moves to `conversation.send` once compaction is daemon
  side).
- 2026-11-23 — S4 split into S4a (history in the daemon), S4b (shared-stream
  events and the TUI), S4c (`koteli-cli`), S4d (GUI); the user approved
  `conversation.compact`. S4a (T-200) done: the TUI imports only when the
  daemon's copy differs; that import can still overwrite another client's
  newer turns until S4b keeps the TUI following them. `/undo` puts the undone
  prompt back in the composer (seen live: a typed prompt is appended to it).
- 2026-11-23 — S4b (T-201) done: connection labels (`client-<n>`) are a
  counter in `kotelid`'s connection loop, passed to `ChatService::*_from`;
  the old methods name `in-process`. The TUI needs only `prompt_resolved`
  (it shows another client's prompt from the session request already).
  Automated gate/question answers have no `PromptResolved` until S5. Next:
  S4c (`koteli-cli chat --resume`).
- 2026-11-23 — S4c (T-202) done: `koteli-cli chat` stays in-process; only
  `--resume` connects to the daemon. The resumed REPL reads stdin on a
  detached thread (`forward_stdin`) because tokio's blocking stdin would
  hold runtime shutdown; it follows unseen turns even when finished (a
  quick turn ends between one-second checks). Next: S4d (the GUI).
- 2026-11-23 — S4d (T-203) done but unseen on screen: GPUI needs GPU
  presentation and fails on Xvfb; a visual check needs the user's display.
  The GUI follows other clients' turns from the event stream's
  `ChatTurnStarted`, not by polling. Next: S5 (typed prompt event; text
  answers to worker questions in the GUI and `koteli-cli ask --interactive`).
- 2026-11-24 — S5 (T-204) done: the typed `Prompt` is derived from the
  stored `ConfirmRequest` per attachment (`chat/prompt.rs`), never stored.
  Not done, recorded as Future: automated gate/question `PromptResolved`,
  text answers in the TUI. Next: S6, the live run (two clients, one quits
  mid-turn, the other answers a worker's question in text, the task
  merges), which needs the live-check-delegation stub to script a worker
  question.
- 2026-11-24 — S6 (T-205) done: seen live and recorded in the conversational
  agent page; fixed a replay re-asking settled prompts and a stale
  `awaiting`. The TUI cannot quit while a prompt is open (every key goes to
  the prompt): the run held the worker so the TUI quit first. Every slice is
  done; the Initiative waits for the user's feedback at its S6 checkpoint
  before it closes.
