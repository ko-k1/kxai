---
title: Interaction Model
tags: [cli, tui, api, daemon, protocol]
related: [../architecture/architecture.md, ../core/workflow.md, ../agents/conversational-agent.md]
glossary: [Daemon, DaemonClient, TCP IPC, SSE, Event Frame]
priority: required
reading_order: 8
---

# Interaction Model

Status: **Current — daemon, CLI, TUI, GUI chat and task, TCP, and HTTP
boundaries** as of 2026-12-25. The daemon keeps the GUI's sessions; one with
no message sent yet lives in the GUI's memory only.

## Design Principle

koteli is a **single daemon process** (`kotelid`) serving consumers over TCP plus
a loopback HTTP server started with the daemon. Clients discover a complete
endpoint from the daemon's record under `~/.koteli`, retain that host:port,
and exchange length-prefixed JSON frames.

```
                     ┌──────────────┐
                     │   kotelid      │  ← TCP (:42137) + loopback HTTP (:42138)
                     │  (daemon)    │
                     └──────┬───────┘
                            │ TCP (length-prefixed JSON)
               ┌────────────┼──────────────┐
               ▼            ▼              ▼
         ┌──────────┐ ┌──────────┐ ┌──────────────┐
         │ koteli-cli │ │ koteli │ │ koteli-gui     │
         │ (CLI)    │ │ (TUI)    │ │ (GUI, gpui)  │
         └──────────┘ └──────────┘ └──────────────┘

         HTTP clients → kotelid :42138 → REST API + SSE event stream + SPA dashboard
```

How human input will be routed — answer, new task, task injection, world
mutation — is a separate Future design:
[Interaction Routing](../semantic/interaction-routing.md). This page covers the
client surfaces that exist.

## TCP IPC Protocol

Listens on `127.0.0.1:42137` (configurable). Each frame: 4-byte u32LE length,
then N bytes of UTF-8 JSON decoded as `RequestEnvelope`/`ResponseEnvelope`.

```json
// Request
{ "id": 1, "method": "get_task",
  "params": { "task_id": "task-0193..." },
  "protocol_version": 1 }
// Response
{ "id": 1, "result": { "id": "task-0193...", "state": "Running", ... }, "protocol_version": 1 }
```

A request may carry an `idempotency_key` (1 to 128 characters of
`A-Z a-z 0-9 . _ : -`; another is refused as `InvalidRequest`). For
`session.import` and `session.send` (and their old names `chat_agent.start`
and `conversation.send`), and `peer.run_task`, a repeat of a
key from the same credential (client token label, or the per-start token;
for `peer.run_task`, the verified sending node) gets the first request's
response without running again: a repeat while the first runs waits for
it; a success is kept 24 hours, the newest 2,000, in
`~/.koteli/runtime/<project>/idempotency.jsonl` (0600), so a repeat after a
restart is answered too; a failure is not kept. Other methods ignore the
key. (I-059 S4a)

Errors carry `error` instead of `result` plus an optional stable
`error_code`, preserved by the typed client for presentation adapters. The
client is single-flight per request connection: response ID must equal the
request ID; wrong frame types, unsupported versions, missing/invalid typed
results, malformed/oversized frames, and pre-response disconnects are
rejected. Chat deltas and subscription frames validate their IDs; frames are
never skipped while hunting a later match.

### Endpoint Discovery

1. the records `~/.koteli/runtime/*/daemon.json` whose `project_root` is the
   start directory or a parent of it, the nearest root first (both paths
   compared with links resolved); a record for another project is never a
   candidate;
2. `.koteli/daemon.json` from the start directory through each parent,
   nearest first, as daemons before the runtime records wrote them (read for
   one release; [migration](../migrations/2026-11-state-outside-repository.md));
3. the user-wide endpoint, `~/.koteli/daemon.json` (`%USERPROFILE%\.koteli\daemon.json`
   on Windows), which the newest daemon writes;
4. `127.0.0.1:42137`.

Each daemon writes its record in the directory it keeps for its project and
writes nothing into the project. Malformed records are reported while
discovery continues; duplicate host/port
candidates keep the highest-precedence source. Current records hold `host`,
`port`, `pid`, daemon `version`, `endpoint_version`, optional
`protocol_version`, opaque `instance_id`, `started_at_unix_ms`, diagnostic
`project_root`, and the dashboard's `http_port`, and are replaced atomically.
They never hold the client token. Legacy host-less records still
decode as loopback schema 0.

A candidate that answers but refuses this client (no token in
`~/.koteli/auth/<port>.token` for its port, or one it does not take) is
named as refusing it, not as a daemon not found, unless a later candidate
takes the client: ``a daemon answered at <host:port> but refused this
client: <reason>; run koteli from the home that started it, or pair with it
(`koteli-cli pair` there, then `koteli-cli remote add` here)``, the daemon's
own reason kept (I-101 M3). `koteli-cli` exits `3`.

A daemon has 5 s to answer a new connection: TLS for a remote one, the
token, and a first status request. So one that is held up, as on a busy
machine, is waited for: it is neither reported as not found nor passed over
for the next candidate, which may be another project's daemon. A port of
this machine that takes no connection within 250 ms is passed over. A
program that is no daemon and holds the port of an old record without ever
answering costs each command those 5 s.

A client keeps its connection and sends its requests on it one at a time.
When the last answer is more than 1 s old, it first asks for the daemon's
status: a link can go silent without closing, and a request sent into it
would wait forever. No answer within 5 s, and the client connects again and
sends the request there; that failing too, the request fails as when no
daemon answers. A connection that closed fails the request at once. A link
that goes silent while a request waits for its answer is not noticed.

#### Remote daemons

`--daemon <name>` on `koteli-cli`, `koteli`, and `koteli-gui`, or
`KOTELI_DAEMON=<name>`, skips discovery and connects to a daemon stored with
`koteli-cli remote add <name> <host:port> --token <token>` (`--token -`
reads it from stdin, keeping it out of shell history), authenticating with
that [client token](#client-tokens) on every socket
([ADR-0016](../adr/0016-remote-daemon-clients.md)). Remotes live in
`~/.koteli/remotes.json` (mode 0600, `schema_version: 1`; a newer schema is
refused, never rewritten); `koteli-cli remote list` shows names and addresses,
never tokens, and `remote remove <name>` forgets one (the token stays valid
until `koteli-cli clients revoke` on the daemon's machine). With
`--fingerprint sha256:…` (printed by `koteli-cli pair` when the daemon has a
[`[remote]` listener](../architecture/configuration.md#kotelitoml)), the
remote may be any address: every socket to it uses TLS 1.3 and accepts only
the certificate with that fingerprint, so a changed certificate is refused
before the token is sent, naming both fingerprints. Without a fingerprint
`remote add` takes only a loopback address, reached through a local forward
such as `ssh -N -L 43137:127.0.0.1:42137 <host>`; a client token never
crosses a network in clear. `remote list` shows each remote's transport. A remote
daemon does not share this machine's paths, so a turn's root is relative to
its project: `ask` and `chat --resume` send `--root` as given (default `.`)
and refuse an absolute one, the TUI sends `.`, and plain `koteli-cli chat`,
which runs in this process, is refused with `--daemon`. A refused token or a
full listener reads ``remote daemon `<name>` at <host:port> refused this
client: <reason>; a revoked or expired token needs a new one from
`koteli-cli pair` on its machine, stored again with `koteli-cli remote add```,
and an unreachable daemon says what to check. `@` mentions and the branch label
in the TUI still read this machine's working directory.

Seen live (I-047 S6, 2026-11-24): a client in its own network namespace
(`unshare -rn`, only `lo`; the daemon's LAN address unreachable from it),
reaching the daemon only through a Unix-socket bridge, stored the daemon as
`tls` (`--fingerprint`, the `[remote]` listener) and as `ssh` (a real
`ssh -L` through an `sshd`). Over `tls` it listed a conversation that a local
`koteli-cli ask --unattended wait "TARGETS: src/a.rs"` left `awaiting you:
run_coding_task`, and allowed it with `chat --resume`; the local `ask` then
reported the task `Merged` and the file changed. Over `ssh` it listed the
same conversation as completed. After `koteli-cli clients revoke` on the
daemon's machine, both refused the next command: `refused the connection:
invalid daemon token`. The same run found that a `[remote] listen` naming one
address stops answering when the machine's address changes (the socket keeps
the old one); `0.0.0.0` follows it.

### Supported Methods

Only agents create tasks ([ADR-0012](../adr/0012-sessions-own-orchestration.md)),
so no method creates one: a chat turn delegates work as tasks. The removed
`submit_task` answers `method_not_found` with guidance for one migration
release ([migration guide](../migrations/2026-10-session-owned-tasks.md)).

| Method | Params | Returns |
|--------|--------|---------|
| `authenticate` | `token` (the per-start token or a client token); first request on every connection | `authenticated`; `permission_denied` and the connection closed otherwise, saying so when a client token expired |
| `list_tasks` | — | `Vec<TaskSummary>` |
| `get_task` | `task_id` | `TaskSummary` |
| `cancel_task` | `task_id` | `cancelled` |
| `retry_task` | `task_id` | `retried`, `new_task_id` |
| `approve_task` | `task_id`, `deny?` | `task_id`, `approved`; answers the merge approval a task waits on with no chat turn to ask it ([execution runtime](../core/execution-runtime.md#resuming-at-start)); `NotFound` when none waits |
| `memory.list` | `file?` | `items`: the [project memory](../semantic/semantic-memory.md#what-exists-today) newest first, each `id`, `kind`, `status`, `stale`, `statement`, `provenance`, `files`, `task_id`, `recorded_at`; empty when the daemon keeps no state; and `taught`, what the user taught ([taught memory](conversational-agent.md#taught-memory)): each `number` (from 1, the user's items first, then the project's), `scope` (`user` or `project`), and `text`, absent when both files are empty or from an older daemon |
| `mcp.list` | — | `servers`, in name order: each `name`, `command`, `state` (`running`, `failed`, or `disabled`), its `tools` while running (each `name`, `turn_name`, `description`, `allowed`), and the `reason` it failed; an enabled server not running is started first, as a turn would ([MCP servers](conversational-agent.md#mcp-servers), I-096 S3). Then the project's `.mcp.json` servers, each with `source` `project`, its `args`, `env`, and `cwd`, and a `state` that may also be `pending`, `shadowed`, or `skipped` (with its `reason`), an approved one started first; and `project_error`, why the file or its approvals could not be read, when they could not (I-097 S2) |
| `mcp.approve` | `name` | `name`, `approved` (true), `changed` (false when it was approved already): the project's server is approved for its command line as the file holds it now, and its tools reach the next turn; `NotFound` for a name the file does not hold, `InvalidRequest` for one koteli cannot run, one the user's `[mcp_servers]` holds, or a runtime that keeps no approvals ([MCP servers](conversational-agent.md#mcp-servers), I-097 S2) |
| `mcp.revoke` | `name` | `name`, `approved` (false), `changed` (false when it had no approval): the approval is taken back and the server stopped (I-097 S2) |
| `extension.list` | — | `extensions`, in name order: each `name`, `state` (`enabled`, `disabled`, or `skipped` with its `reason`), `version`, `description`, `source`, git `commit`, its `skills` (`name`, `description`), its `servers` (as `mcp.list`'s, each `state` `running` with its `tools`, `failed` with why, `offered`, `skipped` with why, or `disabled`: one a turn would start is started first, as `mcp.list` starts the user's, and `offered` is a server not started, as `koteli-cli extension add` shows one before it installs, I-097 S5), and `not_loaded`, the plugin parts koteli does not read; and `error`, why `~/.koteli/extensions.toml` could not be read, when it could not ([extensions](conversational-agent.md#extensions), I-097 S3) |
| `skills.list` | — | `skills` (each `name`, `scope`, `folder`, `description`, `model_invocable`), and when any, `skipped` (`path`, `reason`) and `hidden` (`name`, `scope`, `folder`, `by`): the skills a turn would find, the user's first ([skills](conversational-agent.md#skills), I-095 S3) |
| `memory.remove` | `number`, `text` | `scope`, `text` of the taught item removed; refused with `InvalidRequest` when item `number`'s text is no longer `text` (the file changed since it was listed) and `NotFound` when there is no item `number` (I-093 S3) |
| `task.waits` | — | `waits`: each queued task's `task_id`, `waits_on`, and `kind` (`write`, `domain`, `dependency`), sorted ([scheduler](../core/scheduler.md#waits-and-the-deadlock-guard)) |
| `grant.verify` | `token` | `valid`, `reason?`, `node`, `agent`, `task`, `grants`, `expires_at` of a `KOTELI_GRANT` token ([signed grants](../core/security-model.md#signed-grants)) |
| `peer.delegate` | `peer`, `body` (`description`, `targets`, `criteria?`), `idempotency_key?` (fresh when absent; resent once with it when the connection drops) | `task_id?`, `succeeded`, `report`, `node`: asks the paired peer to run a coding task ([peers](../mcp/architecture.md#what-exists-today)) |
| `peer.run_task` | `request` (a signed `PeerRequest`) | the same; taken only on a TCP connection authenticated with a `peer-` client token |
| `peer.task_of` | `peer`, `task_id` | the peer's `TaskSummary` of a task this node asked it for |
| `peer.events_of` | `peer`, `cursor` | `records`, `next_cursor`: the peer's journal about this node's tasks |
| `peer.task` / `peer.events` | `request` (a signed `PeerRequest`, body `task_id` / `cursor`) | the same, answered only on a `peer-` token's connection, for the asker's tasks |
| `world.status` | — | `world_version`, `entities_tracked`, `latest` (newest 10 versions: `world_version`, `at`, `commit`, `session?`, `files`, `entities`) of the [Semantic World](../semantic/semantic-world.md#what-exists-today); version 0 and empty without state |
| `world.entity` | `target` (entity id or path) | `path`, `entities` (`id`, `kind`, `span?`, `version`, `changed`, `renamed_from?`), `evidence?` (newest 20 about them: `id`, `kind`, `outcome`, `statement`, `provenance`, `task_id` (empty for a change no task made), `source?` (`chat:<session>` or `outside`), `attempt`, `world_version`, `about`, `at`), `causal?` (`from`, `kind`, `to`); `NotFound` when the file cannot be read or no world is kept |
| `world.why` | `target` (a definition as `<path>::<name>` or an entity id, a path, or a task id), `depth?` (default 3, at most 5) | `target`, `nodes` in walk order (`id`, `kind`, `label`, `depth`, `via?`), `edges` (`from`, `kind`, `to`), `cut?`; `NotFound` when the target names nothing the world tracked or no world is kept ([causal queries](../semantic/causal-graph.md#built-so-far)) |
| `list_agents` | — | `Vec<AgentId>` |
| `kill_agent` | `agent_id` | `killed` |
| `agent.steer` | `agent_id`, `steer` (`{action: ask, text}`, `interrupt`, `take_control`, `release`, `{action: approve, call_id}`, `{action: deny, call_id, reason?}`) | `agent_id`, `task_id`; `NotFound` when the agent is not running ([steering](#steering-a-worker)) |
| `graph.snapshot` | — | `next_cursor`, `complete`, `sessions`, `nodes`: the daemon's agent graph as cards ([node graph](../operations/node-graph.md#the-daemons-graph)) |
| `graph.node` | `id` (an agent id), `min_cursor?` (wait up to 2 s for the graph to reach it) | `next_cursor`, `card`, `timeline`; `NotFound` when the graph has no such agent |
| `get_agent_profiles` | — | `Map<String, AgentProfileEntry>` |
| `model.list` | `provider?`, `refresh?` (default false) | `providers` sorted by name, each `provider`, `source` (`builtin`, `daemon`, `login`, `environment`), `default`, `models` (sorted ids), `origin` (`provider` when its own list was read, `known` when not), `error?` (why not, with no URL or key); `NotFound` naming `koteli-cli login` for a provider that is not usable ([models](../architecture/configuration.md#listing-models)) |
| `chat_completion` / `chat_completion_stream` | conversation, backend | response / deltas |
| `chat_session.start` | conversation | opaque session ID |
| `chat_session.attach` | session ID, cursor, optional `events` (`user_message`, `message_joined`, `prompt`, `prompt_resolved`, `heartbeat`; unknown names ignored) | replayed + live deltas; an agent turn opens with `UserMessage` (its messages and the sending connection's label, `client-<n>`), a message sent into it with `session.steer` is `MessageJoined` (its `id`, `messages`, and sender's label) where it joined, and a settled prompt is `PromptResolved` (answer, or none when it expired, and who: a label or `automation`); a prompt is the typed `Prompt` (`id`, `kind`: `tool_permission { tool }`, `merge_gate { task_id }`, or `worker_question { task_id }`, `title`, `details`, the `answers` that apply, `accepts_text`) for an attachment that names `prompt`, and the `ConfirmRequest` it always was for others; it is answered with `chat_agent.confirm`, text as `ask_agent`; an attachment that does not name one gets an empty delta at its cursor, so the sequence stays unbroken ([ADR-0015](../adr/0015-daemon-owned-conversations.md)) |
| `chat_session.get` | session ID | retained terminal state |
| `chat_session.resolve` | conversation UUID | newest provider stream |
| `chat_session.cancel` | conversation ID | `cancelled` |
| `chat_agent.start` | conversation, root, history, profile, `model?` (`provider/model`, I-082 S9), `unattended?` | opaque session ID; the daemon runs the agent turn on `model` when named ([choosing a model](../architecture/configuration.md#choosing-a-model)); `history` replaces the stored conversation (an import, kept for one migration release, [ADR-0015](../adr/0015-daemon-owned-conversations.md)); `unattended` sets the conversation's mode from this turn on, as on `conversation.send` (an older daemon ignores it); `skill?` names a skill the user ran with `/<name>`, whose text the turn gets, refused with `NotFound` before any model call when the daemon has no such skill (an older daemon ignores it, I-095 S3) |
| `conversation.create` | `title?`, `unattended?` | `SessionSummary` of a new, empty conversation |
| `conversation.list` | — | `conversations` (most recently updated first: id, title, times, `message_count`, `last_outcome`, `retry_available`, `unattended`, `size_bytes`, `awaiting`, the prompt a running turn waits on, and `destructive_allowed`, set while the session keeps an "allow for this session"), `unreadable` records with why |
| `conversation.get` | `conversation_id`, `offset?`, `limit?` (at most 500) | `summary`, a page of `messages`, `offset`, the stored `failed_turn` |
| `conversation.send` | `conversation_id`, root, this turn's `messages` or `retry: true`, profile choices (absent: the stored ones), `unattended?` (the mode from this turn on) | opaque session ID; the daemon supplies the history; `NotFound` for an unknown conversation, `Conflict` while a turn runs |
| `conversation.compact` | `conversation_id`, optional `target_tokens` (keep about this much after the cut), `context_window` (sizes the summary), `expected_message_count` | the new `summary`, `removed_messages` (from the start; 0 when nothing was compacted), `summary_text`, `method` (`llm` or `local_fallback`), `reason` when nothing was compacted, `token_usage`, `telemetry`; `Conflict` while a turn runs or when the stored count differs |
| `conversation.rename` | `conversation_id`, `title` | `SessionSummary` |
| `conversation.delete` | `conversation_id` | `deleted`; `Conflict` while a turn runs |
| `conversation.permissions` | `conversation_id`, `destructive_allowed` (`false` revokes an "allow for this session") | `SessionSummary`; the session's next turn starts with it; `NotFound` for an unknown session |
| `chat_agent.confirm` | session ID, confirmation ID, action | `delivered` |
| `chat_agent.input` | conversation ID, call ID, one line of `input` for a running interactive `bash` call | `delivered`; false when the call already ended |
| `session.create` | `title?`, `unattended?` | the new session's summary, named by `session_id` |
| `session.list` | — | `sessions` (each summary by `session_id`), `unreadable` (by `session_id`) |
| `session.messages` | `session_id`, `offset?`, `limit?` | a page of the session's conversation: `summary` (by `session_id`), `messages`, `offset`, `failed_turn`, and `turns`, the turns `session.undo` can be asked to take back, oldest first, each its `run_id` and `start`, how many messages the session held when it began (absent from an older daemon) |
| `session.send` | `session_id`, root, this turn's `messages` or `retry: true`, profile choices, `unattended?`, `skill?` (as on `chat_agent.start`); idempotent with a key | `run_id` of the turn, `next_cursor`, `status` |
| `session.compact` | `session_id`, `target_tokens?`, `context_window?`, `expected_message_count` | as `conversation.compact`, its `summary` by `session_id` |
| `session.rename` / `session.delete` / `session.permissions` | `session_id`, and `title` / — / `destructive_allowed` | as `conversation.rename` / `.delete` / `.permissions`, summaries by `session_id` |
| `session.attach` | `run_id`, or `session_id` for the session's newest run; `cursor?`, `events?` | delta frames naming the run `run_id`, then the run's result |
| `session.cancel` | `session_id` | `cancelled` |
| `session.run` | `run_id`, or `session_id` | that run's state (`run_id`, `status`, cursors, `result?`, `failure?`), or the session's newest run (`session_id`, `run_id`, `status`, cursors, `request`, `interrupted`, and `elapsed_ms?`: how long it has run, or ran) |
| `session.confirm` | `run_id` (or `session_id` for the newest run), `confirmation_id`, `action` | `delivered` |
| `session.input` | `session_id`, `call_id`, `input` | `delivered` |
| `session.undo` | `session_id`, `run_id` of the turn to take back | as `chat_agent.undo` |
| `session.import` | as `chat_agent.start`, the session as `session_id`; idempotent with a key | `run_id` of the turn |
| `session.fork` | `session_id`, `title?` (absent or blank: the source's title, marked `(fork)`) | the new session's summary, by `session_id`; `NotFound` for an unknown session. The copy holds the source's conversation as stored (while a turn runs, the conversation before it, the turn going on), the context it was built on, the versions of the files it saw, and its model, profile, and effort; not "allow for this session", the unattended mode, undo marks, or outcome; its record notes `forked_from`. The client sends its first turn with `session.send` (I-094 S2, [ADR-0022](../adr/0022-side-questions-and-forks.md)) |
| `session.steer` | `session_id`, `id` (the sender's name for the message), `messages` (the user's request and its attachments, user messages only) | `joined`: `turn` (it joins the running turn before its next model call, or after its answer, which then goes on to answer it; `message_joined` says when) or `task` (a running task the turn delegated took it first, as it takes a message `session.send` would have started a turn with: `joined_task` names it, or, for a control word, a notice says what happened); `Conflict` when no turn runs or the running one is ending, and no turn starts; `InvalidRequest` for an empty message or one not the user's. A joined message joins the running turn's stored replay, so a daemon stopped mid-turn replays it too |
| `session.side_question` | `session_id`, `question`, `history?` (the same panel's earlier `{question, answer}`, oldest first) | `ChatCompletionDelta` frames naming the request as the answer is made, then `answer` and `token_usage`; `NotFound` for an unknown session. One model call on the session's model with its conversation as stored, a running turn's request and completed tool batches, the history, and the question, tool traffic as bracketed text and no tools offered; nothing is stored, nor bound to the session, so another client sees none of it (I-094 S3) |

A daemon lists `session_methods` in `daemon_status.features` when it answers
the `session.*` methods; a client uses them only then, and the names they
replace otherwise. It lists `session_fork` when it answers `session.fork`,
`side_questions` when it answers `session.side_question`,
`turn_steering` when it answers `session.steer`, and
`project_mcp_servers` when it lists a project's servers and answers
`mcp.approve` and `mcp.revoke`, and `extensions` when it answers
`extension.list`; none has an
older name: a client calls each only then, and otherwise answers as an older
daemon answers an unknown method, sending nothing. Those names (`conversation.*`, `chat_session.attach`,
`.get`, `.resolve`, `.cancel`, `chat_agent.start`, `.confirm`, `.input`,
`.undo`) keep their shapes and are answered for one migration release, each
logged once by the daemon
([migration](../migrations/2026-12-session-namespace.md)).
| `chat_agent.undo` | conversation, the turn's session ID | `reverted` paths, `delegated_kept`, `conversation_trimmed_to` (the stored conversation was cut to that many messages, absent when the daemon does not know where the turn began), `not_taken_back` (what the undo could not take back, each said once: a command's changes made without `git`, a file over the snapshots' 16 MiB cap, what its commands did to files `.gitignore` or the agent policy hides; absent when none, I-098 S7); `Conflict` while a turn runs, when a later turn must be undone first, or when a file changed since |
| `workspace.open` / `workspace.call` / `workspace.commit` / `workspace.rollback` | workspace ops | receipts |
| `daemon_status` | — | scheduler + event bus stats, `default_agent` (`auto`, or the profile new sessions start with), and `coding_tasks` (whether it runs coding tasks, and with them tasks, agents, and the world: `[subagents] run_coding_task`; absent from a daemon before I-101, of which a client then says nothing) |
| `client_token.issue` | `label` (1 to 64 of `A-Z a-z 0-9 . _ -`), `expires_in_secs?` (default 30 days, at most 365) | the whole `token`, shown once, its `summary`, and `remote?` (the TLS listener's `listen` and `tls_fingerprint`, when `[remote]` started one); `Conflict` when the label is taken; per-start token only ([client tokens](#client-tokens)) |
| `client_token.list` | — | `tokens`: each one's `id`, `label`, `created_at_unix_ms`, `expires_at_unix_ms`, `last_used_at_unix_ms?` (to the minute: a use within a minute of the recorded one is not recorded), soonest to expire first; never a secret; per-start token only |
| `client_token.revoke` | `label` | the `revoked` summary; its connections close; `NotFound` for an unknown label; per-start token only |
| `subscribe` | `filter`, optional next `cursor` | `subscription_id`, `start_cursor` |
| `unsubscribe` | `subscription_id` | — |

A daemon lists `heartbeats` in `daemon_status.features` when it sends
heartbeats (I-092 S3b): an attach whose `events` names `heartbeat` then
gets `{"request_id": <id>, "heartbeat": 15}` every 15 s besides its deltas,
a frame with no session, run, or cursor that never enters the turn's replay;
an attach that does not ask gets none, so an older client sees no new
frame. A client asks only of a daemon that lists `heartbeats`, and takes 45
s with no frame as a dropped link; `ask` and `chat --resume` then reconnect,
and the TUI and GUI, which follow turns through the same client, re-attach
as on any lost link.

### Event Streaming

The daemon answers `subscribe` before any stream frame, replays retained
records from `start_cursor`, then continues live:

```json
{ "subscription_id": 1, "cursor": 42,
  "event": { "event": { ... }, "agent_id": null, "timestamp": "..." } }
```

Filters: `{ "kind": "all" }`, `{ "kind": "task", "value": "task_abc" }`,
`{ "kind": "agent", "value": "agent_xyz" }`. Cursors belong to the global
journal, so filtered streams may skip values; replay/live races and lag are
deduplicated or cursor-repaired. An unretained range yields a terminal gap:

```json
{ "subscription_id": 1, "gap": { "reason": "history_unavailable",
  "requested_cursor": 42, "last_delivered_cursor": 41,
  "oldest_available_cursor": 90, "next_cursor": 110, "resync_required": true } }
```

Refresh task/status snapshots first — continuing gap-less would misrepresent
an incomplete history as complete — then resume from exactly
`gap.next_cursor` via `SubscriptionCheckpoint::after_resync(...)` and
`DaemonClient::resume_events(...)`. Ordinary disconnects use
`EventStream::checkpoint()` / `reconnect()` on the same endpoint instead.

## CLI (`koteli-cli`)

Scripted and interactive use:

```
Task Management (tasks come from agents; `task create` was removed):
  koteli-cli task list | koteli-cli task status <task-id>
  koteli-cli task cancel <task-id> | koteli-cli task retry <task-id> [--fresh]
  koteli-cli task approve <task-id> [--deny]  # a merge waiting with no chat turn to ask
  koteli-cli task waits                # who each queued task waits on, and why
  koteli-cli grant check <token|->     # is a KOTELI_GRANT valid, what it grants, why not (exit 5)
  koteli-cli pair --name <n> --peer    # a token for a peer daemon, with this node's id and key
  koteli-cli peer add|list|run         # pair with peers (`add … [--fingerprint sha256:…]` for one off this machine); ask one to run a task (`run <peer> --target … [--idempotency-key k] -- <description>`)
  koteli-cli peer task|events <peer>   # read a task it ran for this node, or its events from `--cursor` (`--follow [--timeout s]` keeps reading every 2 s)
  koteli-cli task cost [<id>] | koteli-cli task stats   # cost over the usage log, or one task's cost

Agent Management:
  koteli-cli agent list | koteli-cli agent kill <agent-id>
  koteli-cli agent inspect <agent-id>  # card and timeline from graph.node; JSON is the detail
  koteli-cli agent steer <agent-id> ask "<text>" | interrupt | take-control | release
  koteli-cli agent steer <agent-id> approve <call-id> | deny <call-id> [--reason "<text>"]

Interactive:
  koteli-cli chat [--provider <name>] [--model <name>] [--yes]
  koteli-cli chat --resume <session-id> [--yes]
                                       # a session the running daemon keeps, shared with other clients
  koteli-cli session [list]            # the daemon's sessions, newest first (--output json: one per line)

Scripted (one turn in the running daemon's chat):
  koteli-cli ask "<prompt>" | - [--yes | --interactive] [--unattended wait|automate] [--agent <name>] [--model <provider/model>] [--root <dir>] [--timeout <secs>]

System:
  koteli-cli status | koteli-cli trace <task-id>
                                       # a task's retained events, then live ones, each with its time, until it ends
  koteli-cli audit [--task <task-id>] [--denied]
                                       # recorded security decisions, oldest first, then exits
  koteli-cli world status | koteli-cli world entity <id|path>
                                       # the Semantic World's version and a file's entities
  koteli-cli world why <definition|path|task-id> [--depth <n>]
                                       # the causes the world keeps behind it, as a tree
  koteli-cli memory list [--file <path>]
                                       # what finished tasks taught (project memory), newest first,
                                       # then what you taught koteli, numbered
  koteli-cli mcp list                  # each MCP server with its state and tools, then the
                                       # project's .mcp.json ones (--output json: a line per server)
  koteli-cli mcp approve <name>        # run a project's server, approving its command line
  koteli-cli mcp revoke <name>         # take the approval back, stopping it
  koteli-cli extension add <path or git URL> [--yes]
                                       # list a Claude Code plugin's skills and each server's
                                       # command line, and install it after a yes
  koteli-cli extension list            # each extension with its state, skills, and servers
  koteli-cli extension remove|enable|disable <name>
                                       # the next turn has it, or none of it
  koteli-cli skills list               # the skills a turn here finds, with scope and folder, and
                                       # the skipped and hidden ones (--output json: a line each)
  koteli-cli dashboard                 # login link for the web dashboard
  koteli-cli pair --name <name> [--expires <n>s|m|h|d]
                                       # a client token for another machine, printed once
  koteli-cli clients [list] | koteli-cli clients revoke <name>
  koteli-cli remote add <name> <host:port> --token <token>|- | koteli-cli remote [list] | koteli-cli remote remove <name>
  koteli-cli --daemon <name> <command>  # any command against a stored remote (or KOTELI_DAEMON=<name>)
  koteli-cli config show | koteli-cli config validate
  koteli-cli login [<provider> [--key <key>|-] [--base-url <url>]] | koteli-cli logout <provider>
  koteli-cli models [--provider <name>] [--refresh]
                                       # every usable provider's models as provider/model
                                       # store or forget a provider's key or base URL (needs no daemon)

Output:
  koteli-cli --output text <command>  # default
  koteli-cli --output json <non-interactive-command>
```

With `--output json`, `task list`, `task status`, `task cost`, `task stats`,
`agent`, and `status` print one JSON document (a list as one array), while
`session list`, `audit`, `clients`, `remote list`, and `peer list` (never a
peer's token) print one object per line (NDJSON), which a script can read
as the list grows; `pair` and `remote add`/`remove` print one object. As
text, a list with nothing in it prints one line, `No <things>.`, with a hint
where one exists (``No client tokens. Issue one with `koteli-cli pair --name
<name>`.``); a listing in parts (`world entity`) keeps `(none)` under an
empty part's header (I-101 M4). Every client words the same events
alike: a prompt settled elsewhere reads `<tool> allowed|answered|denied by
<client or automation>` (or `the <tool> prompt expired unanswered; the call
was denied`), and a daemon that cannot be reached reads ``daemon not
reachable: <why>; start `kotelid` and retry``, or, for a
[remote daemon](#remote-daemons), ``remote daemon `<name>` not reachable:
<why>; check that remote daemon `<name>` runs and that its tunnel, if any,
is open``; while disconnected the TUI and GUI say `Not connected to the
daemon`. A daemon that answered and refused this client is named so
instead ([endpoint discovery](#endpoint-discovery)): by `koteli-cli`, by the
TUI on its disconnected screen and when a message is sent, and by the GUI
under its status.

`koteli-cli ask` runs one chat turn in the daemon, in a new session
(stderr's first line is `conversation <id>`, kept for one migration release, and
its second `session <id>`; that id is the `session` of
every task the turn delegates), and exits when the turn ends; a turn that delegates ends after
the delegated work. The reply goes to stdout and tool steps to stderr,
then one stderr line per task the turn delegated (`task <id> <state>:
<description>`, split children indented); `--output json` prints one
object (`session`, `reply`, `status`, `denied`, `tasks` — the session's
task summaries — and `error` when the turn failed). The turn runs with
`--agent` (default: the daemon's `default_agent`, `auto` unless set;
`--profile` is its older name, still accepted). In auto mode the turn
answers, edits files, and runs commands itself, each write and command
confirmed, or delegates a change (I-087 S1); every message reaches its
model (I-087 S2); a named profile must grant write and bash for the turn to
delegate. The seeded `build` profile names no provider, so it answers on
the daemon's model; with none set up (no `--llm-provider`, nothing picked) a
turn that names no model reaches no model and exits 3 with one line on how
to set one up, or, when providers are logged in to, naming them and how to
pick (I-088 S1; before, `mock` answered). `mock` answers only when named
(`--model mock/mock`). Without `--yes` every
confirmation, delegation included, is denied and listed; a denied delegation or file write
(`write_file`, `edit_file`; since I-087 S1) fails the command
(exit 5, naming `--yes`), since the change asked for was not made, and its reply says so rather
than asking for acceptance criteria (I-082 F20). A routed delegation's failed report, from a daemon before I-087 S2, is
the reply, and the stream shows its first line. With `--interactive` (not with `--yes`, nor a prompt read
from stdin) each prompt is asked on the terminal instead, as the typed
`Prompt`: a tool with y/N or a message for the agent, the merge gate with
y/N, a worker's question with a text answer (Enter alone declines it);
`koteli-cli chat --resume` asks the same way. `--unattended` sets the
session's [unattended mode](conversational-agent.md#current-implementation)
from this turn on: with `wait`, a prompt `ask` would deny is left waiting
instead (`<prompt> waits for an answer from another client (session <id>)`),
for a TUI or another client to answer; with `automate`, the daemon answers
every prompt by policy, so none reaches `ask`. `--timeout` and Ctrl+C stop the turn in the daemon, which keeps the work it completed and is continued with `koteli-cli chat --resume <session>` and "go on" (I-092 S2),
which cancels the task the turn was waiting on (and its split children), as
an interrupt in the TUI does. When the link to the daemon drops while `ask`
or `koteli-cli chat --resume` follows a turn (a daemon's remote link, an
`ssh -L` tunnel), the client reconnects to the same daemon for up to 60 s
from the last update it received, printing one retry line (`the link to the
daemon dropped; reconnecting for up to 60 s`), and follows the turn to its
end; past that it exits 3, as when no daemon answers (I-092 S3). A link
that goes silent without closing, as a dropped network can leave one, is
noticed by the daemon's heartbeats (I-092 S3b,
[ADR-0017](../adr/0017-interrupted-work-resumes.md)): a client that hears
nothing for 45 s on an attach that asked for them takes the link as
dropped and reconnects the same way, and so does one whose attach gets no
answer to its login within 5 s. Heartbeats watch the turn's own
connection only; the one a client sends its requests on is checked when it
is used ([endpoint discovery](#endpoint-discovery)). Exit status: 0 when the turn
completed and none of its tasks failed, 2 for an empty prompt or bad root,
3 when no daemon answers, the timeout passes, or no model is set up, 5 when the turn failed or
one of its tasks did. A turn the daemon stopped (its turn limit, or tool
calls it kept repeating, refused three times in a row) completed: it exits 0, keeps what it wrote,
and its answer, on stdout, says why it stopped
([turn limits](conversational-agent.md#events-and-continuation-limits), I-087 S5);
before I-087 S5 a turn that reached its turn limit failed with exit 1.
Only tasks whose parent is not in the session count,
since a coordinator folds its children's outcomes into its own; a task the
agent re-delegated after a failure still counts as failed.


JSON list/status/config/result commands emit one document; `trace`
and `audit` emit NDJSON. Interactive `chat` rejects JSON. Exits: `0` success,
`1` internal, `2` invalid input, `3` unavailable, `4` unsupported,
`5` operation failed.

The task commands (`task list`, `status`, `cancel`, `retry`, `stats`) talk to the
daemon serving the current directory (`DaemonGateway`) and exit `3` when none
answers. A daemon runs coding tasks, and keeps tasks, agents, and the world,
only with `[subagents] run_coding_task = true`; on one without, `task list`,
`task stats`, `agent list`, and `world status` print ``This daemon runs no
coding tasks, so it keeps no tasks, agents, or world: start it with
`[subagents] run_coding_task = true` in koteli.toml to run them.`` and exit
`0`, their JSON unchanged, and the daemon refuses `world entity` and
`world why` in the same words (I-101 M2). The help of `task`, `agent`,
`trace`, `peer`, `grant`, `world`, and `memory` names the setting (I-101 N10); `task stats` sums what `task list` holds
([statistics over recorded tasks](../core/adaptive-orchestration.md#statistics-over-recorded-tasks-design)):
modes, attempts and why they failed, split tasks and re-plans, parents that
failed after a sub-task passed, time, and cost, as text or JSON. A task's plan
is kept in its task record, so a restart keeps counting it; a task recorded
before plans were (by an earlier version) counts as `plan not kept`; `task cost` reads the project's usage log and needs no daemon. A
daemon restart keeps its tasks: the next start lists an unfinished one as
failed, interrupted, and `task retry` runs it again
([task records](../core/execution-runtime.md#task-records-and-restart)).

Chat runs a tool-capable REPL (`koteli-cli chat [--provider <name>]
[--yes]`); see
[`conversational-agent.md`](conversational-agent.md). Its banner names the
provider and model, or says `no model set up`; with no model, `chat` then
exits 3 with the setup line before its first prompt (I-088 S2), as `ask`
does. It shows a turn one
row per step: a thought folded to its first line (`◆ thinking …`), each
tool call with what it works on and its result in the TUI's words
(`✓ grep_code "fn send" src/**/*.rs   3 matches`, `✗` when it failed), a
question about a call on that call's row (`? bash cargo test   allow?
[y/N]`), then the answer and `● done` with the files the turn's writes and
merged coding tasks changed, its tokens, and, for a turn this terminal sent,
its time. On a terminal the running call is one row whose spinner turns in
place; piped, each row is written once, uncoloured. `/thinking` shows
thinking in full, the last turn's at once, or folds it again; `/details`,
the TUI's name, runs it too. `koteli-cli chat
--resume <id>` instead connects to the running daemon (exit 3 without one, 2
for an unknown id, 4 for a daemon without `conversation.*`), shows the
session's title and last six messages, and sends each turn with
`session.send` and only its new message. It attaches asking for
`user_message` and `prompt_resolved`: while it waits for input it shows a
turn another client sends (`[client-3] > …`, then the answer), and a prompt
someone else settles (`· write_file allowed by client-3`; a late local answer
is reported as not used). The in-process provider options are refused with
`--resume`; `/undo` takes back the session's last turn, whichever client sent
it and also one from before this chat was opened (`turns` of
`session.messages`, T-496); a daemon that names no turns is asked only for
those this terminal sent.

A resumed chat has a new chat's input box at its prompt, so a pasted text of
several lines is one message (T-496). The box steps aside for a turn another
client sends, and what was typed is in it again afterwards. While a turn
runs, what is typed is a line the terminal itself edits, sent at `Enter`; a
paste is one line there too, shown with the terminal's own marks (`^[[200~`),
and a line not yet sent when the turn ends goes on in the box. Piped, and on
Windows, a resumed chat reads `> ` lines, a message each.

In the input box `Enter` sends and `Ctrl+J` or `Alt+Enter` adds a line
(`Shift+Enter` too, where the terminal reports it); the hint under the box
names `ctrl+j`. Ctrl+C while a turn runs stops it, as `ask`'s does and the
TUI's `Esc` twice (I-101 N1), and the chat says what the daemon kept of it
(I-092 D33): a turn stopped after a tool call completed keeps its prompt
and those calls, shows `Stopped. What this turn changed is kept; say "go
on" to continue.`, and the next message goes on from there; one stopped
before any call completed shows `Stopped before a step was finished; say "go
on" to continue.`, and its request goes before the next message
([a stopped turn](conversational-agent.md#a-stopped-or-failed-turn)). What a
command the stop ended had changed
stays on disk all the same ([ADR-0025](../adr/0025-commands-and-writes-in-the-project.md)
Decision 4), so `/undo` after such a turn takes that back, or, when the
turn left nothing, the turn before it, in the same `/undo`.
A chat resumed after a turn that did not finish shows that turn's request
and how to continue: "go on" after a stop, or after a failure that kept
work, and the message sent again after one that kept none.
A prompt the turn waited on is then left unanswered; in an in-process chat,
whose terminal still waits for that answer's line, one Enter
(`Press Enter to go on.`) finishes it before the box opens again. A resumed
chat's Ctrl+C stops whichever turn it follows, another client's too, as the
TUI's stop does. Ctrl+C during a side question stops that question and keeps
nothing of it (in a resumed chat, while a turn runs, the question only). At
an empty box, or at the `> ` prompt of a chat without one, Ctrl+C
leaves. `--yes` (`-y`; `--allow-destructive` is its older name) runs
destructive tools without asking, as `ask --yes` does. `--api-key` puts the
key on the command line, which any process on the machine can read, so chat
says so on stderr and names `koteli-cli login <provider> --key -`;
`--workers` and `--repo-path`, for coding tasks, which run only with
`[subagents] run_coding_task = true`, are left out of its help.
`--provider` and `--model` choose an in-process chat's model in two parts,
where `ask --model` takes one `provider/model`, as `koteli-cli models` prints
it: chat keeps them apart on purpose (I-101), because a model's own name may
hold a slash (LM Studio's `openai/gpt-oss-20b`), and read as `provider/model`
it would turn into another provider.

An in-process and a resumed chat take the same commands, which `/help`
lists and the input box completes as they are typed; a command the TUI or
the GUI also has is described in their words (`koteli_protocol::wording::slash`,
I-101 N7). `check_docs.py` fails while this table misses a command the
chat's `COMMANDS` declares (I-101 D4).

| Command | Does |
|---|---|
| `/help` | Show slash commands |
| `/undo` | Take back the last turn and its file changes; resumed, the session's last turn |
| `/thinking`, `/details` | Show the model's thinking in full, or fold it to one row |
| `/skills` | List the skills; `/<name> <request>` runs one |
| `/mcp` | List the MCP servers; `/mcp approve <name>` runs a project's server |
| `/plugins` | List the extensions (Claude Code plugins) and what each adds |
| `/memory` | List what koteli was taught; `/memory remove <n>` removes one |
| `/btw` *question* | Ask aside; the answer is not added to this conversation |
| `/fork` *[request]* | Go on in a copy of this session: resumed, a new daemon session, naming the `--resume` line of the one left; in process, a new conversation over the same history |
| `/exit`, `/quit` | Leave koteli; resumed, the session stays in the daemon |

The chat has no other command, on purpose: `koteli-cli` stays simple, with
few controls (the user, 2026-12-04), so what the TUI and the GUI do by a
command, the chat does by a key, an option, or another `koteli-cli`
command (I-101 S5):

- stopping a turn (`/stop`) is Ctrl+C, as in `ask`, for the input box
  is closed while a turn runs;
- a new session (`/new`) is a new `koteli-cli chat`, and `/fork` copies
  this one;
- opening an earlier one (`/sessions`) is `koteli-cli session list`, then
  `koteli-cli chat --resume <id>`;
- choosing the model (`/model`, `/models`) is `--provider` and `--model`
  as the chat starts; a resumed chat runs on its session's;
- retrying a stopped turn (`/retry`) is saying "go on", or sending its
  message again, which `Up` recalls in the input box.

The TUI's and the GUI's other commands are left out for the same reason.

`koteli-cli session list` prints each session's id, title, message
count, and state (`awaiting you: <prompt>` while a prompt waits), and
`unattended: wait` or `unattended: automate` when the session chose a
mode; `--output json` names each `session_id`. `koteli-cli conversation`,
its name before 2026-12, still runs it for one release: it prints a notice
on stderr and keeps its JSON's `conversation_id`.

## TUI (`koteli`)

Ratatui dashboard over the auto-discovered daemon endpoint, or the
[remote daemon](#remote-daemons) `koteli --daemon <name>` (or
`KOTELI_DAEMON`) names; it reconnects to the same one.
Disconnected/manual/task/graph/chat input reduces through typed actions
and effects; connection, task, chat, session, overlay, shell, and render
state have separate owners; daemon/shell services are bounded with UI-visible
failures and backpressure.

- **Task List** — ID, session, description, kind, state, verification
  state, created timestamp; children sit under their parent. Kind and
  state are as wide as their longest value, a description that does not
  fit ends in `…`, and below 110 columns `Created` gives its room to the
  description
- **Task Detail** — info pane, wrapped and sized to its lines, and the
  open task's events, newest first: the ones the daemon keeps for it
  (a subscription filtered to the task, from cursor 0, up to the first
  cursor the live stream has not relayed) merged with live ones by cursor,
  at most 500. On a short screen the checks become one line of counts
  (`Checks: 4 passed, 3 skipped`), fields reading `-` drop, and the
  events keep at least five rows
- **Chat Mode** — conversation + input panes + collapsible tool-call sidebar.
  Quitting leaves a turn this TUI started in the daemon running and prints,
  once the terminal is restored, which turns keep running, and that a
  reopened TUI opens them with `/sessions`, where `Esc` twice stops one; an
  in-process turn is interrupted instead. A TUI that connects while turns run
  that no tab of it shows says so on its start screen, and that `/sessions`
  opens them; it opens none by itself, for a turn may be another client's
  (T-508). A tool prompt offers allow once, for this session,
  a message for the agent, and deny. It is titled ` Approval required `,
  names the tool (`Allow bash?`; a `run_coding_task` prompt asks to hand the
  change to a validated worker), and shows what the call does: the command or
  the path first, then its other arguments, a line each, in up to half the
  room of the pane, and in the rows left what the tool is and warns of
  (`About bash: …`); `...` marks what did not fit (T-499). While a
  prompt waits, the call's heading and the composer say `waiting for your
  answer`, and the wait is left out of the call's time. A worker's question (`ask_human`)
  opens as a question instead (` A worker asks `): the question, then an
  answer box; Enter sends the typed answer, and Enter alone or `Esc`
  declines it. `Ctrl+Q` leaves the TUI from the chat whatever is open on it,
  a prompt included, which then stays unanswered in the daemon, for another
  client or the session's unattended wait; only the terminal pane's shell
  gets the key itself. `Ctrl+C` with nothing selected says that a second
  press within two seconds leaves, and what becomes of a running turn; the
  draft stays (T-507). The start screen and `F1` name the keys. A reopened session follows a running turn live; when the daemon
  no longer streams it, the tab reads the stored session once
  (`session.messages`), appends a turn that finished meanwhile to the local
  session, and offers `/retry` for one the daemon could not finish
  ([migration](../migrations/2026-11-turns-outlive-the-tui.md)). The session
  picker (`/sessions`) also lists the daemon's sessions, those another
  client started included (`session.list`, asked each time the picker
  opens; such a row's agent column reads `daemon`), and marks a row
  `awaiting you: <prompt>` while its turn waits and `running` while it runs;
  opening a session only
  the daemon has reads it (`session.messages`) into a new local session under
  the same id and follows a running turn. Rename (F2, or `/rename` for the
  open session) and delete (Ctrl+D)
  change the daemon's record first (`session.rename`,
  `session.delete`); a running turn refuses the delete, and while
  disconnected a row the daemon listed is left as it is. `/unattended` shows the
  session's unattended mode (as the daemon last said it, or the
  daemon's default when it chose none), and `/unattended wait|automate`
  sets it, sent once with the next turn; `/status` shows it too. It is
  refused for a turn run in process, which never outlives the TUI. The TUI
  attaches asking for `prompt_resolved`: a prompt it shows that another
  client, automation, or the expiry settles closes at once, saying who and
  how (`write_file allowed by laptop`, with the connection's label, a
  client token's name for a [remote daemon's](#remote-daemons) client); it
  follows a turn another client sends on the same session, asking for
  `user_message` too and saying who sent it (``Message from `laptop` ``), and
  adopts it, so its own next turn still sends only its new message
- **Node Graph** (`g`) — agent cards on a canvas with ports and wires; drag
  cards and the view with the mouse; an agent pane that steers a running
  worker ([node graph](../operations/node-graph.md#tui-koteli))

The TUI starts on chat; `/tasks` opens the task list. Keys there: `j/k` or
the arrows navigate, `Enter` detail, `Esc` back to chat, `r` refresh
snapshot, `c` or `Delete` cancel, `t` retry, `g` graph, `q` quit; the list
also refreshes every 5 s. Views track
daemon snapshots over the supervised connection (reconnect on drop); chat
sessions persist as versioned transactional index/message/archive records
with startup recovery (see the [0.1.0 compatibility migration
guide](../migrations/phase-12-compatibility-release.md)).

The chat screen splits into the chat panes, a bottom terminal pane, and a
right sidebar, divided by one-cell line separators rather than frames; split
chat panes are divided the same way. `!` in an empty composer opens the
terminal pane under the chat panes and focuses it, starting the focused
tab's shell in the session's directory; the composer stays usable above it.
`Ctrl+X` hides the pane and leaves its shells running; a tab without a shell
shows a hint, and `Enter` in the focused pane starts one or restarts one that
exited. `Ctrl+B` (outside the terminal) shows or hides the sidebar, which
spans the full height right of the chat and is not drawn while the window is
narrower than the chat's 40 columns, a separator, and its 24. Its **Files**
tab is an expandable tree of the directory the TUI was opened in (the one the
status bar shows), filtered like `@` mentions, with a muted `│` rail under
each open folder's icon like an expanded thought's; by default each row draws
a Nerd Font filetype or open/closed folder icon, and `[ui] file_icons` or
`/preferences` switch to `▸`/`▾` arrows with a muted `▫` or `≡` on files for
terminals without a Nerd Font: `Enter` or a click opens a
folder, and `Enter` or a double click on a file inserts it into the composer
as an `@` mention. `@` lists and names files from that directory, where the
turn's tools work, so the model can read an attached file again by its name;
the [ignore rules](../core/security-model.md#agent-ignore-boundary) are those
the turn has there, of the project the daemon serves (I-104 S1, S2). With a
remote daemon the names start at the project's root, as its turns do.
**Changes** lists `git status` below that directory (up to
10 000 paths, agent-ignored paths left out); `Enter` or a click opens the
file's coloured diff against `HEAD` (an untracked file's whole content, cut
at 256 KiB), `Esc` or `←` returns to the list. In the sidebar `j/k` or the
arrows move, `Tab` or `1`/`2` switch tabs, `r` reloads, and `Esc` returns to
the chat; both tabs reload when shown and after a chat turn ends, off the UI
thread. `Ctrl+H/J/K/L` move focus across chat panes, the terminal below
them, and the sidebar to their right, and a click focuses a region. Drag a
separator, or press `Alt+Shift+↑/↓` (terminal) and `Alt+Shift+←/→`
(sidebar), to resize; sizes and what is shown last for the TUI run.

The TUI chat view
renders assistant markdown (headings, lists, code, links, quotes, tables)
with terminal-native styling. Unknown HTML tags such as the `<String>` in
`Vec<String>` stay as text, HTML blocks render their contents as markdown,
and a streaming table header renders as a table before its delimiter row
arrives. At startup the TUI prints `▶️` and reads the cursor position back
to learn whether the terminal sizes a grapheme per cluster (2 cells) or per
code point (1 cell), its Terminal Width Profile; on a per-code-point terminal,
or one that does not answer, layout drops U+FE0F and U+200D from the drawn
grapheme, so `▶️` shows as a one-cell `▶`, while copies and search keep the
original text. A grapheme of several code points (`▶️`, keycaps, ZWJ
sequences) is also drawn with its trailing cells blanked first, the trailing cells
ratatui's diff sends after it dropped, and an explicit cursor move past it, so
terminals that size it differently keep their rows aligned while scrolling.
Every entry lays out as Render Blocks
([ADR-0011](../adr/0011-tui-render-blocks.md)): an answer's left rail takes the
colour of the agent that produced it, while a thought's rail stays muted and
its body keeps its colours but is dimmed; an answer's code blocks and tables
sit 2 columns in from its prose with a blank row above and below; a code
block's background is as wide as its longest line
or label (at least 8 columns, at most the width less a column; longer lines
wrap), and tables keep
their box, header rule, column separators, and striped rows. Inline code,
like a command in a tool call's heading, keeps its own colour but no
background, so a table's stripe shows through it. A tool call's
arguments, diffs, and `read_file` output sit 2 columns in under its heading,
a column short of the edge, set apart by a blank row above and below; the
heading keeps the title and duration on the left and puts the status (such
as `3 matches`) at the right. A call that took under a second shows no
duration. One blank row sets apart unlike neighbours, such as a prompt, a
thought, a run of adjacent tool calls (one response's parallel calls, or
calls with nothing said between them), and an answer; calls in a run,
segments of one answer, and the footer closing a turn sit flush. A run of
two or more calls is indented a column further than a lone call. Each code background carries the language or
path in a dimmed header that ends with a `copy` button, which copies exactly
that block's code (no line numbers) when clicked; a bash call's output block
sits on the code background with a success or error accent bar, other tool
output keeps the tool background, and prompts sit on the user background. A `bash` call (and a
historical `run_command` entry) keeps that block compact: it starts as its
heading alone, grows a four-row block when output arrives (the newest rows
both while it runs and once it settles), and shows
`… +N rows · show more` when rows are hidden. Expanding
shows the whole live tail or result and a `show less` row; clicking the
heading or that row toggles it. `/details` toggles every thought and tool
call already shown, including a running call that has not produced output
yet, and keeps the chosen state for entries added later in the same tab; a
new blank tab created from it starts with the same choice. A `bash` call
started after `/details` stays expanded while it runs and after it settles.
The live tail is display-only and never enters the model's context, while the
finished result remains the tool's complete output. Other tools keep their
heading-only collapse. Panes narrower than 20 columns drop the indents.
A turn moves as it runs, live only (a reopened session draws still): each
new row (a sent prompt, an answer, a thought, a tool call) fades in with its
panel; a tool call that ends lights its heading in its outcome's tint, green, or red
when it failed or was interrupted, which fades while its `✓` or `✗` settles
from the text colour into its own; the footer closing a turn fades in; and
a thought that folds as the answer starts shrinks instead of vanishing, so
the rows below rise. A tab whose turn ended out of sight shows a `●` (green
when it completed, red when it failed or was interrupted) that pops in and
stays until the tab is shown, and a tab whose turn waits for an answer
shows a `?` that breathes instead of blinking. A tool prompt's border fades
in as it opens while one shimmer sweeps its title; its chosen answer sits
on a soft tint of the accent in bold accent, as a list's chosen row does,
and the tint slides to the answer a key chooses. Like the bars' motions,
each plays once, ends within half a second, and draws fast frames only
while it plays.
A notice (a toast) is drawn at the transcript's top right when nothing is
written there, else at its bottom right when that is blank. On a full screen
it covers the oldest rows, at the top, never the end of an answer or an error
(I-105 S5).
The standard surfaces fade too, idle or not. Help, about, the pickers and
session list, the preferences, the slash, `@`, and `Ctrl+R` lists, the
toasts, the `/btw` panel, and the busy row fade in over 120 ms as they open
and out over 90 ms as they close; a tool prompt and the Find and Transcript
bars fade out, their own intros fading them in. Switching screens or tabs,
opening a session, sending the first prompt from the new-session page, and
showing or hiding the sidebar or terminal pane cross-fade the last frame
into the new one over 120 ms, and a new transcript row fades in over
140 ms. A cell's background blends while its old glyph fades into it and
the new one rises out of it, as a cell holds one glyph at a time. Typing in
an open list never fades, and an unfocused terminal or a theme of named
terminal colours shows each surface settled.
A theme that leaves the background to the terminal (`default`) keeps it
transparent while fading. At startup the TUI asks the terminal for its
background colour (OSC 11, fenced by a device attributes request and read
from the tty itself, only from a terminal that answered the width probe)
and fades a transparent cell's text through that colour. A terminal that
does not say gets no colour painted on such a cell: its background switches
at the fade's midpoint and its text fades through the theme's surface.
Lists fade their rows as btop's process list does: in the slash, `@`, and
`Ctrl+R` lists, the session, model, agent, theme, and login pickers, the
Tasks table, and the sidebar's lists while it has focus, each row other than
the chosen one recedes toward its background, by about 8% a row down to half
six rows away. The chosen row keeps its colours, a scroll thumb keeps its
own, and a picker whose lines wrap in a narrow window is left as drawn.
A transcript scrolled back from its end stops following new output and
shows `↓ latest` at the right of its bottom row, in the prompt's colours,
fading in and out as the surfaces do. Clicking it, or `Ctrl+End` (from the
Find bar too), goes back to the end and follows new output again; on an
agent shown from its tab it moves that agent's transcript. It stays away in
transcript mode, where `G` goes to the end, under the `/btw` panel or an
overlay, and from a transcript narrower than 24 columns or shorter than 3
rows.
Each line maps its text columns to the entry's plain text (its Text
Projection). Dragging the mouse over the transcript selects that text, not
screen cells: the selection stays on its text while the transcript scrolls,
streams, or re-wraps, dragging past the top or bottom edge scrolls,
double-click selects a word, triple-click a line, and `Shift`+click extends.
Releasing the button copies the selection, and so does `Ctrl+C` (or
`Ctrl+Shift+C`) while one exists; `Esc` clears it, and `Ctrl+C` then leaves
on a second press. A copy joins soft-wrapped
rows, keeps line breaks, and leaves out padding, headers, markers, and text
hidden in collapsed entries. `/copy` copies the last answer's markdown
source. Locally the text goes to `wl-copy`, `xclip` or `xsel`, `pbcopy`, or
the Windows clipboard; inside tmux also to the tmux buffer (`tmux
load-buffer -w`); over SSH, or when no tool works, to the terminal with
OSC 52. The tools run off the UI thread, and the notice names the path: a
terminal never acknowledges OSC 52, so that notice says the text was sent.
`[mouse] mode` in `tui.toml` (also in `/preferences`) can keep only the
wheel and clicks (`scroll`) or release the mouse to the terminal's own
selection (`off`); see
[Configuration](../architecture/configuration.md#tuitoml).
`Ctrl+F` replaces the composer with a Find bar (the draft stays as it was)
that searches every entry's plain text, including entries not yet laid out
and the bodies of collapsed thoughts and tool calls. Matching is literal and
smart-case: an uppercase letter makes it case-sensitive. An empty bar shows
`type to find` and its keys until the first character. The bar shows
`current/total`; `Enter` or `↓` moves to the next match and `Shift+Enter`
or `↑` to the previous, wrapping at both ends, and the current match is
scrolled a third of the way down the pane, expanding its block if it was
collapsed. Visible matches are highlighted and the current one stands out;
a match a jump or the typed query lands on is lit at first and settles to
its tint. A query that finds nothing turns the warning colour, and its
`no matches` count flashes once as the last match goes.
`PageUp`/`PageDown` and the mouse still scroll; `Esc` closes the bar. A long
session's first search reads its entries over a few frames, 8 ms at a time;
until it is done the count ends in `…` and shimmers.
`/undo` takes back the last turn: the daemon restores the files the turn
changed, by its writes and by its commands (`chat_agent.undo`), but not a
file the agent policy hides, a file over 16 MiB that no snapshot held, or a
command's change made without `git` on the `PATH`
([undo](conversational-agent.md#undo)); then the turn leaves the history and the
transcript and its prompt returns to an empty composer; repeating it walks
further back. The daemon keeps what takes a turn back for the last 20 turns
of a session and 64 MiB in all, on disk as well as in memory (see the
[conversational agent](conversational-agent.md)), so a reopened session's
turns can still be undone after a restart of the daemon or the TUI, which then
asks the daemon which turns answered the prompt (`turns` of `session.messages`,
T-495) and takes back none when the two hold different messages. A turn that
was stopped or failed is taken back like any other, whatever of it was kept,
and its `/retry` goes with it. For a turn the daemon kept
nothing for (evicted, too large, or run by a daemon without a koteli home),
`/undo` removes the turn and warns that its files were left as they are. It is
refused, and changes nothing, while a turn runs, and when a file the turn changed was edited since. A delegated
`run_coding_task` change stays, with a warning. The session file keeps the
dropped messages in a compaction archive with method `undo`.
`koteli-cli chat` has `/undo` too, with the same order: the turn's files are
restored first, and only then does the turn leave the history the next
request sends, so a refusal prints its reason and changes nothing; it says
`Nothing to undo.` once every turn of the session is taken back. Both
clients say what happened in the same words (`koteli_protocol::wording::undo`,
I-101 M1): `Took back the last turn and restored <files>.` (or `; it changed
no files.`), `Not taken back: <what>.`, `The coding task it delegated keeps
its merged change.`, `Undo refused (<reason>); nothing was undone.` (or
`; already restored <files>; the turn stays.`), and, from a daemon that
cannot undo, `This daemon cannot undo file changes; nothing was undone.`
The TUI composer is a filled panel in the colour of a sent prompt, with no
frame or side bar: the agent and model sit on its last row, under the draft,
the agent's name in its colour while the composer has focus and muted
otherwise. The Find bar (`Ctrl+F`) and the Transcript bar (`Ctrl+O`) take its
place on the same panel: their line where the draft goes, its count or state
at the right, and `Find` or `Transcript` where the agent's name goes, in the
accent while the bar has focus. A bar's line fades in as it opens while one
shimmer sweeps its name, and its keys stand in the text colour beside their
muted actions. These motions, like the Find bar's and transcript mode's
flashes, play once after a key, end within half a second, and draw fast
frames only while they play; an unfocused terminal, or a theme of named
terminal colours, shows them at their end. The slash, `@` mention, and `Ctrl+R` lists open right above it on
the same colour, also without a frame: the chosen row sits on a soft tint of
the accent with its name in bold accent (a history entry in the accent, its
match in bold), other names are plain text with muted descriptions, and a thin muted thumb on the right shows the position when the
list is longer than its rows.
The slash list matches fuzzily, as in Claude Code and OpenCode: a prefix of
the name first, then a part of it, then its letters in order (`/ctx` finds
`/context`), then, for three or more letters, a word of its description
(`/spend` finds `/cost`); once a space is typed only a prefix of the name
counts. Commands that take arguments show them (`/rename <title>`,
`/export [file]`), stay listed while they are typed, and `Tab` completes them
with a trailing space. `Up`/`Down` or `Ctrl+N`/`Ctrl+P` move the highlight
(`Ctrl+N` opens a new tab only while no list is open).
`Enter` on a partly typed command runs the command the list highlights
(`/det` runs `/details`); input with arguments, a full command name, or an
unmatched name runs as typed.
The composer edits like a terminal on the keys the workspace leaves free:
`Ctrl+A`/`Ctrl+E` (or `Home`/`End`) go to the line's start and end,
`Alt+B`/`Alt+F` (or `Ctrl+←`/`Ctrl+→`) move a word, `Ctrl+U` deletes back to
the line's start (the whole line with the cursor at its end),
`Alt+Backspace`/`Ctrl+Backspace` and `Alt+D` delete a word back and forward,
`Ctrl+D`/`Delete` the character under the cursor, `Ctrl+Y` pastes the last
deleted text, and `Ctrl+T` swaps the two characters at the cursor. `Enter`
sends and `Alt+Enter` adds a line in any terminal. `Shift+Enter` and
`Ctrl+Enter` add a line, and `Ctrl+Backspace` deletes a word, only where the
terminal speaks the kitty keyboard protocol the TUI asks for (kitty, ghostty,
foot, WezTerm with `enable_kitty_keyboard = true`): elsewhere they arrive as
`Enter` and, in most terminals, `Ctrl+H`, so the TUI asks at startup and, in a terminal that
answers without the protocol, says so once in a notice that names
`Alt+Enter`. `Ctrl+J`, which adds a line in `koteli-cli chat` and the GUI,
moves the focus to the pane below here, as `Ctrl+H/K/L` move it left, up, and
right: the TUI keeps it so on purpose (I-101), since the four keys move the
focus as one set and `Alt+Enter` adds a line in any terminal. A running turn
stops on `/stop` or on `Esc` twice: the first press shows `■ esc to confirm`
with two seconds counting down, and a second within them stops the turn. The
GUI stops on one `Esc` and `koteli-cli chat` on Ctrl+C; the TUI keeps two
presses on purpose (I-101 N2), because its `Esc` first closes what is open
above the chat (the help pane, the mention picker, a slash command, which it
trims to `/` and then clears, the side panel, a line typed for a running
command, which it clears), and a press meant for one of
those that lands after it closed only arms the stop. A terminal that answers neither startup query delays the first
frame by up to two seconds; the background query that follows goes only to a
terminal that answered and ends at its device attributes reply, within a
second. `Ctrl+R`
searches the messages sent from this tab: a list above the composer shows the
matches, the newest nearest it, with the query marked in each and the chosen
one highlighted, while the composer shows the chosen message itself. With
nothing typed the list holds every sent message and the draft stays; typing
narrows it, `Ctrl+R` or `↑` steps to an older match and `↓` to a newer one,
`Esc` restores the draft, and `Enter` or `Tab` keeps the match in the
composer unsent. `Ctrl+W`, `Ctrl+B`,
`Ctrl+F`, and `Ctrl+H/J/K/L` keep their workspace meaning (close tab,
sidebar, find, focus).
`Enter` while the tab's turn runs empties the composer and, on a daemon that
lists `turn_steering`, sends the message, prepared as a turn's, into that
turn with `session.steer`; a slash command still runs at once. It waits in a
muted row between the busy row and the composer (`↳ steering  <message>`)
until `message_joined` says the turn took it in: the row leaves, and the
message shows in the transcript where the turn read it, under its time, as
a reopened session shows it, and the turn's answer follows. Another
client's message joins the same way with a `Message from` notice naming
its sender. A running task the turn delegated takes the message first; its
row leaves with a notice naming the task. A message the turn cannot take,
because the daemon refuses it, does not list `turn_steering`, or the tab
compacts (the compaction holds the next turn), waits as `↳ queued  <message>`,
and so does one the turn took but ended without reading. Rows run oldest on
top, at most three, the middle ones folded into `+N more`. Each completed
turn sends the oldest waiting message as the next turn, one per turn and
through the same path as `Enter`, leaving whatever is being typed in place;
none overtakes an older one still being sent into a turn. The daemon
refuses a second turn while one runs, so waiting messages live in the TUI
tab and are lost on quit. `↑` on an empty composer takes the newest waiting
one back to edit (its row says `↑ edit`), ahead of the history; one sent
into the turn stays, and so does one a compaction holds back, which stands
first. A turn that fails or is interrupted returns every
message not yet in it to the composer, oldest first and ahead of the draft,
joined by blank lines, so nothing runs unasked; one it already read stays
in the transcript and in the turn's retry. A tab out of sight sends its
queue as the shown one does, except that one due an automatic compaction
waits until it is shown, where the compaction runs first.
`/btw <question>` asks about the focused tab's session aside, a running turn
included and not stopped, and shows the answer as it streams in the tab's
side panel, apart from the transcript; Esc closes the panel; so does
`/btw` in `koteli-cli chat`, which prints the answer under a `btw ›` row
([side questions](conversational-agent.md#side-questions), I-094 S3).
`/fork [request]` copies the focused tab's session in the daemon and opens
the copy in a new focused tab, sending the request there; the source's tab,
and a turn running in it, go on; so does `/fork` in `koteli-cli chat`,
which goes on in the copy, in-process and with `--resume`
([forks](conversational-agent.md#forks), I-094 S2).
`/memory` lists what the user taught koteli, numbered, one notice a line,
and `/memory remove <n>` removes item n, sending the text `/memory`
showed so an item edited since is refused rather than another removed
([taught memory](conversational-agent.md#taught-memory), I-093 S3); so do
`/memory` and `/memory remove <n>` in `koteli-cli chat`, in-process and
with `--resume`.
`/skills` lists the skills a turn finds, each with its scope, folder, and
description, one notice a line, and the skipped and hidden ones with why;
`/<name> <request>` runs a skill whose name no command has: the TUI asks
the daemon which skills it has, sends the line as the user's message with
the skill named when it is one, and answers any other name as an unknown
command, as offline ([skills](conversational-agent.md#skills), I-095 S3);
so do `/skills` and `/<name>` in `koteli-cli chat`, in-process and with
`--resume`, where an unknown `/word` is answered the same way.
`/mcp` lists each MCP server in `[mcp_servers]` with its state (running,
failed with why, or disabled), command, and tools, each by the name a turn
calls it and marked when it runs unconfirmed, one notice a line, over
`mcp.list` ([MCP servers](conversational-agent.md#mcp-servers), I-096 S3); so
does `/mcp` in `koteli-cli chat`, in-process and with `--resume`. It then
lists the project's `.mcp.json` servers apart, a pending one with its
command line; `/mcp approve <name>` and `/mcp revoke <name>` approve one
and take the approval back, a daemon that does not list
`project_mcp_servers` answered in the client that it is too old, and a
session's first turn in a project with a pending server shows one line
naming `/mcp` (I-097 S2).
`/plugins` lists each extension with its state, skills, servers, and the
parts not loaded, over `extension.list`, in one notice, each server by name
and state ([extensions](conversational-agent.md#extensions), I-097 S3); so
does `/plugins` in `koteli-cli chat`, in-process and with `--resume`, with
each server's command line. A daemon that does not list `extensions` is
answered in the client that it is too old.
`/login` opens a pane (I-082 S8b): type to filter the provider presets
(each marked when already logged in) or pick another OpenAI-compatible
server, then give its API key (shown only as `•`), a local server's base URL
(its preset's default to edit), or a server's name, base URL, and optional
key; Enter moves to the next field and logs in on the last, Esc goes back.
The pane stays open while the provider's server is asked whether it takes the
key, Esc cancelling that, and shows a refusal with the fields as they were
(I-105 S3).
It keeps the login where `koteli-cli login` does, in this machine's
`~/.koteli/credentials.json`, under the same rules, and says so when the TUI
follows a remote daemon, which reads its own logins. `/logout` lists the
logins to forget one; `/logout <provider>` forgets it at once. `/permissions` (alias `/approvals`) says whether the session
runs destructive tools unasked — an earlier `This session` answer to a
confirmation, kept with the session in the daemon — and `/permissions reset`
revokes it (`session.permissions`), so the next destructive tool asks
again. `/status` shows the
chat's agent, model, project, session, daemon connection, and token spend.
`/models` opens a pane listing, under headings, the agent's own model, the
models chosen in recent sessions, each daemon profile with its model (I-043),
and every model the daemon's usable providers serve, grouped by provider, as
`model.list` reports them (I-082 S8;
[listing models](../architecture/configuration.md#listing-models)). The list
arrives while the pane is open; a provider whose own list could not be read
is named under it with the reason. Typing filters the rows (every word must
appear in the heading or the model, ignoring case) and Backspace edits the
filter; `↑`/`↓` pick the model, `←`/`→` step its level from `default` (the
model's own) through `off`, where the provider can be asked not to think
(LM Studio, Ollama; T-500), and the levels a profile declares, or `low`,
`medium`, and `high` for a provider's model; Enter applies; Esc clears the filter, then closes.
`/model provider/model` chooses a model without the pane. The choice answers
this chat's next turns as `model` (`provider/model`) or `model_profile`,
survives an agent switch, and is saved with the session (`model_id`,
`model_profile`, and `reasoning_effort` in the session index); the input
title and each turn footer show it as `model · level`, or `model · thinking
off`. The agent's tools and
prompt stay the role's
([choosing the model and thinking level](conversational-agent.md#choosing-the-model-and-thinking-level)).
A reopened session whose profile the daemon no longer declares falls back to
the agent's model with a notice. A daemon from before I-082 S7 lists no
providers' models, and the pane says so. On a daemon with no model set up
(I-088 S2) the new-session page shows its setup line in place of the tips,
naming the logins once there are some, until this chat picks a model, and
the input title names no model.
`/export` hands the whole transcript to `$PAGER` (run through the shell, so
`PAGER="less -R"` works; `less` when unset, `more` on Windows): the TUI
releases the terminal, waits for the pager, and takes the terminal back.
`/export <file>` writes it to a new file relative to the session's directory
and never overwrites an existing one. The transcript is Markdown built from
the entries, so it does not depend on the pane width: prompts under
`## You`, answers as their markdown source, thoughts quoted, and each tool
call as a heading with its status and its output in a fence, collapsed parts
included.
`Ctrl+O` opens transcript mode, for reading and copying without a mouse: a
Transcript bar replaces the composer (the draft stays as it was) and a
highlighted cursor row starts at the bottom row shown; the transcript scrolls
to keep it in view. `j`/`k` (or `↓`/`↑`) move it a row, `Ctrl+D`/`Ctrl+U` half
a page, `PageDown`/`PageUp` a page, and `g`/`G` (or `Home`/`End`) to the top
or bottom. `v` starts selecting whole rows from the cursor, moving extends
the selection, and `y` copies it, or the cursor row when nothing is
selected, and closes the mode while the copied text flashes green and
fades. `/` opens the Find bar; `Esc` there returns to
the mode with the matches kept, and `n`/`N` move the cursor to the next or
previous match. `Esc` clears a selection, then closes the mode, as does
`Ctrl+O`.
Code blocks are syntax-highlighted while they stream; highlighted lines are
cached by syntax and preceding lines, and a streaming answer lays out only
the top-level blocks that changed. The transcript renders only the entries in view and
estimates the rest, so a restored session shows its whole history; syntax
highlighting is capped at 8 ms a frame and finishes on later frames.

Slash commands, as `/help` lists them (`/sessions`, `/stop`, and the
rest take no argument unless one is shown):

| Command | Does |
|---|---|
| `/help` | Show slash commands |
| `/agent` | Choose this session's agent profile |
| `/new` | Start a new session |
| `/rename` *title* | Rename this session |
| `/tabs` | Show live tabs |
| `/tab close` | Close the focused tab |
| `/split` | Open a session in a split pane |
| `/unsplit` | Collapse split panes |
| `/tasks` | Show background tasks |
| `/graph` | Show this session's agent graph (also `Ctrl+G`) |
| `/exit`, `/quit` | Leave koteli |
| `/retry` | Retry the failed turn |
| `/stop` | Stop the running turn (also `Esc` twice) |
| `/undo` | Take back the last turn and its file changes |
| `/details` | Toggle thoughts and tool details |
| `/copy` | Copy the last answer's markdown |
| `/export` [*file*] | Open the transcript in `$PAGER`, or write it to a new file |
| `/compact` [`auto on`\|`off`\|*percent*] | Compact the conversation or configure auto mode |
| `/context` | Show context and cache telemetry |
| `/cost` | Show cumulative token spend |
| `/status` | Show agent, model, project, and session |
| `/preferences` (alias `/statusbar`) | Configure rendering and status-bar metrics |
| `/models` | Choose any model your providers serve, and its thinking level |
| `/login` | Log in to a model provider with its key or base URL |
| `/logout [provider]` | Forget a provider's login |
| `/unattended` [`wait`\|`automate`] | Show or set what prompts do while no client answers |
| `/theme` [*name* \| `create` *name*] | List, select, or create a color theme |
| `/sessions` | Open the session picker |
| `/init` | Create the project's `.koteli/` config |

Names other harnesses use run a koteli command when typed in full, without
showing in completion or `/help`: `/q` runs `/exit`; `/resume`, `/continue`,
`/history`, `/session`, and `/conversations` (its name before 2026-12) run `/sessions`; `/project` runs
`/status`; `/model`, `/effort`, and `/variants` run `/models`; `/settings` and
`/config` run `/preferences`; `/usage` runs `/cost`; `/themes` runs `/theme`;
`/mode` and `/agents` run `/agent`; `/compress` runs `/compact`; and
`/thinking` runs `/details`; arguments are kept.

## GUI (`koteli-gui`)

GPUI desktop app for Windows and Linux (Wayland/X11), laid out like a desktop
coding agent: a session sidebar, a transcript, and a composer. It connects to
the discovered daemon, or to the [remote daemon](#remote-daemons)
`koteli-gui --daemon <name>` (or `KOTELI_DAEMON`) names, retrying the same one.
The status names a remote (`Connected · home (<host>:<port>)`). Without a
connection it reads `Not connected · click to retry`, with the reason under it
in the shared wording (``daemon not reachable: …; start `kotelid` and retry``,
the remote's advice, or ``a daemon answered at <host:port> but refused this
client: …``), never as an error banner. The composer's hint then says what to
do: start `kotelid` in the project's folder, or check the remote daemon, and
click the status, since the GUI does not connect again by itself; for a daemon
that answered it only points to the reason. Connected, the row under
it names the model new turns run on (`Model · provider/model`): the
session's `/model` choice, else the daemon's; with neither, the daemon's
setup line, as read at connect (I-088 S2).

- **Sessions.** Each sidebar entry is one daemon session (`session_id`). A
  prompt starts a daemon-run agent turn (`session.import`, root `.`, the
  session's selected agent profile or the daemon default,
  `allow_destructive: false`) and the GUI follows its run
  (`session.attach`), re-attaching up to three times after a lost
  connection. The transcript shows streamed text with fenced code blocks,
  collapsible reasoning, tool-call cards with bounded output (20,000 chars,
  50 progress lines), and approval cards (allow once, allow for this session —
  kept by the daemon for every later turn of the session — deny) answered
  with `session.confirm`. The `Transcript` event's messages
  become the next turn's history; a failed turn the daemon marks safe offers
  Retry. Stop (`Esc`) cancels with `session.cancel`. Turns keep running in
  background sessions; the sidebar marks running, approval-needed, and failed
  sessions. On connecting it also lists the daemon's stored sessions
  (`session.list`), newest first, marked approval-needed while a prompt
  awaits, and lists them again on refresh and whenever a turn starts, waits, or
  ends on a session it is not following, so one another client starts
  appears at the top and a mark clears when its prompt is answered elsewhere; opening one reads it (`session.messages`) into the session,
  tool calls as settled cards, and follows its turn if one is running. A
  session the daemon keeps sends each turn with `session.send` and only
  its new message; a new session's first turn imports as before. The GUI
  attaches asking for `user_message` and `prompt_resolved`: a turn another
  client starts on an open session (announced by `ChatTurnStarted` on the
  event stream) is followed, its prompt shown as `client-3 · …`, and an
  approval card someone else settles closes as `write_file allowed by client-3`.
  It asks for typed prompts too: a card offers the answers the prompt lists,
  and while one that accepts text is open (a worker's question), what the
  composer sends answers it.
  Sessions made here and not yet sent live in memory only.
- **Input.** Fields are focusable, IME-aware GPUI text inputs: `Enter` sends,
  `Shift+Enter`, `Ctrl+J`, or `Alt+Enter` adds a line, as `Ctrl+J` and
  `Alt+Enter` do in `koteli-cli chat`, `Tab` moves between form fields (or completes the
  highlighted slash command), and clipboard and selection keys use the platform
  modifier. `Ctrl+N` opens a new session, `Ctrl+T` the background tasks, `Ctrl+L`
  the composer (from another view, back in the session open last),
  `Ctrl+G` the open session's agent graph (every session's when none
  is open), and `Ctrl+R` refreshes the tasks and the session list;
  `Alt+Up`/`Alt+Down` open the previous or next session in the sidebar,
  and `Alt+1` to `Alt+4` choose a waiting prompt's answers in the order its
  buttons show them (each button names its key). A
  sidebar row shows `awaiting you` while its prompt waits, otherwise when the
  daemon last changed it (`MM-DD HH:MM`, UTC); the background tasks list shows
  each task's description, session, kind, verification, and creation
  time (`11-24 07:59 UTC`).
- **Slash commands.** A single-line composer entry starting with `/` runs a
  command instead of a prompt: `/help`, `/agent` *[name]*, `/model`
  *[provider/model]* (also `/models`), `/new`, `/tasks`, `/graph`, `/retry`,
  `/stop`, and `/unattended` *[wait|automate]*, which shows
  the session's unattended mode or sets it from its next turn (or the next
  session's, when none is open); the composer's hint shows the mode beside the
  agent. `/model` with a `provider/model` sets this session's model, or the
  next session's, and is refused while its turn runs; `/model default` returns
  to the daemon's; alone, it names the current model and loads the models your
  providers serve, which a name typed after it filters. `/agent` lists the daemon's profiles
  (`get_agent_profiles`) and the current choice; `/agent <name>` switches the
  current session, or the next session when none is open, and the choice travels
  as the turn's `profile`. `/agent default` returns a session, or the
  next session, to the daemon default; a declared profile named `default` still
  wins. Switching is refused while that session's turn runs, or for a profile
  the daemon does not report. Matching command and profile names appear above
  the composer while you type; `Up`/`Down` move the highlight, `Tab` completes
  it, and `Esc` first trims the command to `/` and then clears it instead of
  stopping a turn. `check_docs.py` fails while this list misses a command the
  GUI's `SLASH_COMMANDS` declares (I-101 D4). The commands the reset gave the
  TUI and `koteli-cli chat` (`/btw`, `/fork`, `/undo`, `/skills`, `/mcp`,
  `/plugins`, `/memory`, and the TUI's `/compact`) are not here: the reset
  (I-098) left the GUI out of its scope, and I-101 keeps that difference on
  purpose (N9) until one of them is chosen to build.
- **Tasks.** The task list and detail (cancel and retry; no form creates a
  task) and the manual connection dialog; the event log needs `--verbose`.
- **Graph.** `/graph` opens the agent graph, drawn from the daemon's graph as
  an overview, per session, or per task, with an agent pane that steers
  workers ([node graph](../operations/node-graph.md)).

`model.rs` owns pure state and effects, `gateway.rs` the active endpoint and
typed ops, `input.rs` the text field, `graph.rs`/`graph_view.rs` the agent
canvas, and `app.rs`/`views.rs` the GPUI translation. Event forwarding and agent steps are bounded to 256 and event
history to 200 entries; node-graph views use the daemon's bounded graph.

## HTTP API (REST + SSE)

Every run starts Axum on loopback; `--http-port`/`http_port` changes the
default `42138` (not an enable switch).

The API serves only its own origin: a request whose `Host` is not a loopback
address, or whose `Origin` is anything other than `http://<Host>`, is refused
with `403` and `permission_denied`. No CORS headers are sent.

Every route also needs the daemon's client token
([ADR-0009](../adr/0009-authenticated-daemon-clients.md)), as
`Authorization: Bearer <token>` or the `koteli_session_<http-port>` cookie;
without it the answer is `401` and `permission_denied`. `koteli-cli dashboard`
prints a login link, `http://127.0.0.1:<http-port>/?token=…`, which sets that
cookie (`HttpOnly`, `SameSite=Strict`) to a per-start session secret, never
the token itself, and redirects to the dashboard. A session
ends when the daemon restarts; run `koteli-cli dashboard` again.

TCP clients send `authenticate { token }` as the first request on every
connection; `koteli-client` does this itself, reading the token from
`~/.koteli/auth/<tcp-port>.token`.

#### Client tokens

The remote TLS listener (`[remote] listen`) takes client tokens only: the
per-start token is refused there even when right, and a client token past
`[remote] max_clients` distinct tokens is refused with `permission_denied`
naming the cap.

A TCP connection may authenticate with a client token instead
([ADR-0016](../adr/0016-remote-daemon-clients.md)): a named secret
`kt1_<id>_<secret>` that `koteli-cli pair --name <name>` issues for 30 days
by default (`--expires`, at most 365 days) and prints once. Every daemon of
the user reads the same `~/.koteli/auth/clients.json`, which keeps only a
`blake3` hash of each secret, so a token opens each of them and survives
restarts. `koteli-cli clients` lists the tokens and when each was last
used; `koteli-cli clients revoke <name>` refuses it from then on and closes
its connections on that daemon at once, and on the user's other daemons
within 2 s, as an expiring token's are. A turn such a connection started
keeps running. A client-token connection cannot call `client_token.*`, and
its messages and answers are labelled with the token's name instead of
`client-<n>`. HTTP takes only the per-start token. Clients use a client
token through a stored [remote daemon](#remote-daemons).

| Method | Route | Description |
|--------|-------|-------------|
| GET | `/` | SPA dashboard (sessions, task list/detail, agent canvas and pane; REST + SSE push) |
| GET | `/graph.js` | The dashboard's agent graph model |
| GET | `/api/tasks` | List task summaries (`POST` answers 405 with guidance: only agents create tasks) |
| GET | `/api/tasks/{id}` | One task summary |
| POST | `/api/tasks/{id}/cancel`, `/api/tasks/{id}/retry` | Cancel / retry |
| POST | `/api/agents/{id}/steer` | Steer a running worker; the body is the `steer` value of `agent.steer` |
| GET | `/api/graph` | The daemon's agent graph, as `graph.snapshot` returns it |
| GET | `/api/graph/nodes/{id}` | One agent with its timeline, as `graph.node` returns it |
| GET | `/api/status` | Running/queued tasks, event count, uptime |
| GET | `/api/events` | SSE event stream |
| GET | `/api/openapi.json` | This API's OpenAPI 3.1 document |
| GET | `/metrics` | Daemon metrics in the Prometheus text format ([observability](../operations/observability.md#metrics-endpoint)) |
| GET | `/healthz` | Liveness probe; `200 ok`, no token needed |

The OpenAPI document's source is
[`apps/kotelid/web/openapi.json`](../../apps/kotelid/web/openapi.json); a test
keeps it equal to the served routes.

SSE event IDs are global journal cursors: browsers reconnect from
`Last-Event-ID` or `?cursor=<next>`, and a `cursor` query wins over the
header. An uncovered cursor yields a terminal `gap` event. The dashboard
starts its agent graph from `GET /api/graph` and connects at the snapshot's
`next_cursor`; on a gap it refreshes its task list and starts over from a
fresh snapshot. Should the snapshot fail, it connects from cursor 0 to
rebuild the graph from retained history, replays once from
`gap.oldest_available_cursor`, and on later gaps reconnects at
`gap.next_cursor`. It reconnects by itself after the last delivered cursor.

## Event-Driven Control

Subscribe via TCP (`subscribe`) or SSE (`/api/events`); both carry the same
cursor-bearing records. `EventGap` always demands snapshot resynchronization
— never treat a gap as complete history.

### Steering a worker

`agent.steer` (TCP) and `POST /api/agents/{id}/steer` (HTTP) put a steering
action in a running agent's mailbox. A code worker reads it at the tool
loop's boundaries — before a model turn, before a tool call, and after an
answer — never in the middle of a model call or tool:

| Action | Effect |
|--------|--------|
| `ask` | The text becomes a user message before the next model turn; sent while the worker writes its answer, it continues the work instead of finishing |
| `interrupt` | The worker stops at the next boundary and waits; `ask` resumes it with the message, `release` as it was |
| `take_control` | Every tool call waits for `approve` or `deny` (a denied call returns `A human denied this tool call` to the model), and every answer waits for the next `ask` or a `release` |
| `release` | The worker goes on alone; a call waiting for a decision runs |

The worker publishes `AgentNodeMessage` (`role`: `task`, `assistant`,
`human`), `AgentNodeControl` (`mode`: `running`, `interrupting`, `paused`,
`controlled`, `awaiting`), and `AgentNodeApproval` (`state`: `pending`,
`approved`, `denied`). Time spent waiting for a human does not count against
the task deadline; one wait ends the worker after 30 minutes. A coordinator
does not read steering actions: the call succeeds and nothing happens, so
check a card's `steerable` (`koteli-cli agent inspect`) first.

`koteli-cli agent steer <agent-id> <action>` sends one action from a
terminal: `ask "<text>"`, `interrupt`, `take-control`, `release`,
`approve <call-id>`, or `deny <call-id> [--reason "<text>"]`. It prints
what it sent and the agent's task (`--output json`: the `agent.steer`
result) and exits non-zero when the agent is not running. The call ids of
calls waiting for a decision are in `agent inspect`'s timeline
(`[approval pending] <tool> … (<call-id>)`); what the worker does next shows
there too.

---

## Related documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | System topology |
| [Conversational Agent](conversational-agent.md) | CLI/TUI chat mode implementation |
| [Configuration](../architecture/configuration.md) | Config file and CLI flags |
| [Glossary](../glossary.md) | Protocol and client terminology |
