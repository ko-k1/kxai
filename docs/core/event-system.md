---
title: Event system
tags: [events, communication, journal, subscriptions, errors]
related: [../architecture/architecture.md, ../agents/agent-model.md, scheduler.md, ../operations/observability.md, ../quality/error-handling.md]
glossary: [Event, Event Bus, Event Journal, Subscription, Reasoning Log, SystemError]
priority: required
reading_order: 4
---

# Event system

Status: **Current — single-process observation behavior with a durable file
journal under `kotelid` ([durable journal](#durable-journal)); distributed
streams are Future** as of 2026-11-12.

## Contract

`EventBus` is an observation boundary. Runtime correctness uses its bounded
command and worker-outcome channels plus `RuntimeHandle` snapshots; a slow or
disconnected event consumer cannot determine a task transition.

Publishing performs these steps in order:

1. create an `EventRecord`;
2. apply the bus's record mask, if one is set (`kotelid` masks known secret
   shapes, [durable journal](#durable-journal));
3. append it to the configured `EventJournal`;
4. broadcast the plain `Event` to filtered in-process observers;
5. broadcast the cursor-bearing `EventNotification` used by daemon
   subscriptions.

A journal append error makes `publish` fail. Having no live receivers is not
an error. Tokio broadcast lag is expected and is repaired from retained
history when possible.

## Owned types

Cross-package event values live in `koteli-shared`:

```rust
pub struct EventRecord {
    pub id: EventId,
    pub timestamp: DateTime<Utc>,
    pub agent_id: Option<AgentId>,
    pub event: Event,
    pub reasoning: Option<String>,
    pub parent_id: Option<EventId>,
}
```

The current `Event` enum declares these groups:

- task lifecycle: `TaskCreated`, `TaskStarted`, `TaskCompleted`, `TaskFailed`,
  and `TaskBlocked`; `TaskStale` when another task's commit changed files a
  running task's worker read, or files that files it read depend on
  (`affected`), and `TaskStaleByChat` when a chat turn's commit did
  ([consistency model](consistency-model.md)); `TaskAssumptionInvalidated`
  when a change to the world made an assumption a running task's worker
  stated out of date ([cognitive state](../semantic/cognitive-state.md#what-exists-today));
- agent lifecycle: `AgentSpawned`, `AgentReady`, `AgentCompleted`, and
  `AgentFailed`; `AgentLifecycleChanged` for each move of the durable
  lifecycle ([execution runtime](execution-runtime.md#lifecycle));
- graph presentation: `AgentNodeSpawned`, `AgentNodeThinking`,
  `AgentNodeToolCall`, and `AgentNodeOutput`; `AgentNodeMessage`,
  `AgentNodeControl`, and `AgentNodeApproval` for a worker's conversation
  and a human steering it ([node graph](../operations/node-graph.md));
- chat turns: `ChatTurnStarted`, `ChatTurnAwaiting` (the turn waits for a
  human's approval), and `ChatTurnEnded`, published by daemon-run turns;
  `ConversationNoticeAdded` when the daemon adds a notice to a conversation
  outside any turn (a task it resumed at start ended,
  [execution runtime](execution-runtime.md#resuming-at-start)), so clients
  showing it reload it;
- security: `SecurityDecision`, one per recorded denial or human-mediated
  allow ([audit trail](security-model.md#audit-trail));
- model observation: `AIThinkStarted`, `AIThinkCompleted`, `AIThinkToken`, and
  `LLMCallCompleted`;
- repository observation: `SnapshotCreated`, `ChangeProposed`,
  `CommitAccepted`, `CommitRejected`, and `RollbackInitiated`;
- declared build/test observation: `BuildStarted`, `BuildFailed`,
  `BuildPassed`, `TestPassed`, and `TestFailed`;
- declared semantic/resource observation: `SchemaChanged`,
  `InterfaceChanged`, `OwnershipChanged`, `LockAcquired`, `LockReleased`,
  `ConflictDetected`, and `ResourceWarning`;
- `Tick`.

An enum variant is a serialization contract, not proof of a producer. The
current production tree does not construct the declared build/test or
semantic/lock/resource variants, nor `ChangeProposed`, `CommitRejected`, or
`RollbackInitiated`: of the repository group only `SnapshotCreated` and
`CommitAccepted` are published. Semantic locking, a build-event pipeline, and
resource-domain scheduling must not be inferred from their presence.

`Event::task_id()` and `Event::agent_id()` provide the current relationship
lookup used by filters. Repository/build/semantic variants without those
explicit relationships do not become task- or agent-related automatically.

Events may contain the shared `SystemError` hierarchy. Its authoritative
definition is `crates/shared/src/error.rs`; the
[error-handling guide](../quality/error-handling.md) describes the current
categories. This page intentionally does not copy the enum.

## Bounded journal and live channels

The default `EventBus` uses:

| Resource | Current bound |
|---|---:|
| Plain-event broadcast channel | 256 |
| Cursor-notification broadcast channel | 256 |
| `InMemoryEventJournal` retention | 4096 records |

`EventCursor` is a `u64`. Cursor zero is the first record and
`next_cursor` is the cursor that will be assigned to the next append. With
the in-memory journal a cursor means nothing after the process ends; the
[durable journal](#durable-journal) continues its cursors across a restart.
`EventJournal` exposes append, replay, oldest cursor, total event count, and
retained task/agent lookups.

The in-memory implementation removes the oldest record after reaching its
configured retention. Replay returns:

- retained records plus the next cursor;
- `HistoryGap` when the requested cursor predates retained history;
- `CursorAhead` when the request is beyond the next cursor.

`InMemoryEventJournal` is volatile; tests and an embedded daemon without a
runtime home use it. `kotelid` uses the durable journal below. Neither is
event sourcing for state reconstruction, an audit log, a rollback log, a
durable queue, or an exactly/at-least-once delivery guarantee.

## Durable journal

**Current** since 2026-11-10 (I-003 S2). `kotelid` journals events with
`koteli_infrastructure::event_journal::FileEventJournal` under
`~/.koteli/runtime/<project-hash>/events/`; memory caches the newest 4096
records.

- **Format.** One line per record, `{"v":1,"cursor":<u64>,"record":<EventRecord>}`,
  in `events-<first cursor, 20 digits>.jsonl`. A new segment starts when the
  daemon starts, past 8 MiB, and at local midnight. Writes are buffered, then
  flushed and synced at most every 200 ms, so a crash loses at most that
  window.
- **Restart.** At open the journal drops a torn last line, continues from the
  cursor after the last record, and deletes segments past retention. A
  client's cursor from before the restart still replays, and `koteli-cli
  trace` and `log` show a task from before the restart.
- **Reading back.** Replay and the task and agent lookups read the cache
  first and the segments for older cursors. The journal remembers the
  cursor of each `TaskCreated` and `AgentSpawned` it appended, until
  retention deletes that segment; a lookup whose creation left the cache
  reads only the segments from that cursor on, on a blocking thread, so no
  async worker waits for the read (I-039 S2: 148 ms against 1.24 s for a
  task created three segments before the newest, at the 256 MiB cap,
  [design](#task-lookups-without-a-scan-design)). Replay from the segments returns
  at most 4096 records at a time; a subscription still behind the journal,
  with nothing live buffered, reads the next chunk. A line whose event this
  daemon cannot decode replays as `Tick` with its id and timestamp, so
  cursors stay contiguous. A cursor older than the oldest kept segment is a
  `HistoryGap`.
- **Failures.** A failed write fails the publish without consuming the
  cursor, so the event is neither stored nor broadcast. It is logged and
  counted, and `GET /metrics` serves the count as
  `koteli_journal_failed_appends_total` (I-038 S1). The next append tries
  again, in a new segment when the failed write broke the old one. A
  journal that cannot be opened, or that another daemon holds (its
  `journal.lock` names the PID), stops `kotelid` from starting. Shutdown
  closes the journal: it syncs, releases the lock, and refuses later appends.
  A lock whose file names this same process (a child it forked still holds
  the inherited descriptor until its `exec`) is retried for up to 2 s before
  starting fails; another process's lock fails at once (I-067 S1).
- **Retention.** `[events] max_age_days` (7) and `max_bytes` (256 MiB per
  project) ([configuration](../architecture/configuration.md)).
- **Content and hardening.** Events keep full content: conversation text,
  tool arguments and results, reasoning, and streamed reasoning deltas.
  Before a record is journaled or broadcast, `SecretMasker` replaces the
  configured provider API keys (the daemon's and every agent profile's, by
  exact value, 8 characters or longer) and common shapes (`sk-`, `ghp_` and
  its siblings, `github_pat_`, Slack `xox?-`, `AKIA…`, bearer tokens, PEM
  private keys) with `[masked: <kind>]`, so live clients, replay, and the
  file see the same record. On Unix the directory is 0700 and its files
  0600; on Windows they inherit the user profile's permissions.

Limits: masking misses secrets in shapes it does not know, and personal
data, so the files are as private as the checkpoints and must not be shared;
a task or agent created before the daemon started, once its records left
the cache, is looked up by reading every segment, and any lookup reads the
other tasks' records written since its creation; replay, and so `trace`
and `log`, still read on the async worker; a failed periodic sync is logged but not counted, so lines
already broadcast that it could not write are missing from the file without
showing in `koteli_journal_failed_appends_total`; a slow disk slows
`publish`.

## In-process filters

`EventFilter` supports:

- `All`;
- nested `Any`;
- an exact enum discriminant;
- `TaskRelated(TaskId)`;
- `AgentRelated(AgentId)`;
- `FailureEvents`.

`EventSubscription::recv` skips non-matching live events. It still exposes
Tokio broadcast errors, including lag and closure; it does not replay by
itself.

## Daemon subscription protocol

TCP clients subscribe on a dedicated connection using a validated
`SubscribeFilter`:

- `all`;
- `task` with a typed `TaskId`;
- `agent` with a typed `AgentId`.

`SubscribeParams.cursor` is the next cursor the client requires. The
application subscription service:

1. replays retained matching records;
2. consumes cursor-bearing live notifications;
3. de-duplicates the replay/live race;
4. retries from the next required cursor after recoverable broadcast lag;
5. emits a terminal `EventGap` if history cannot repair the stream.

`EventFrame.cursor` and HTTP SSE `id` identify the delivered record.
`EventGap` reports its reason, requested and last-delivered cursors, oldest
available and next cursors, and `resync_required`. After a terminal gap, a
client refreshes authoritative task/status snapshots before opening another
subscription.

For the current compatibility window, decoding also accepts an event frame
without `cursor` (defaulting to zero) and both object and bare-number
unsubscribe parameters. Current writers emit the canonical current shapes.

HTTP SSE exposes the all-events stream. Task/agent filtering is currently a
TCP subscription feature.

## Versioning

RPC request and response envelopes carry the protocol version. Individual
`Event` variants and the volatile journal do not carry a separate schema
version. Compatible wire changes use Serde defaults and golden fixtures;
incompatible protocol versions fail with a coded unsupported-version error.

A daemon adds `Event` variants over time. The typed client skips an event
frame whose envelope decodes (subscription id, cursor, record id and
timestamp) but whose event does not: it advances its cursor, counts the frame
(`EventStream::skipped_events`), and logs a warning. Everything around the
event stays strict: a frame for another subscription, or one that is not an
event record at all, is still a protocol violation. The dashboard ignores
event names it does not handle.

## Future work

Not implemented:

- a durable journal shared by several processes or hosts;
- consumer groups or distributed stream ownership;
- exactly-once or at-least-once durable delivery;
- using the event journal to reconstruct runtime state or repository history;
- a separate version on every event variant.

## Durable journal design

**Accepted by the user 2026-11-10 (I-003 S1) and built in S2 as the
[durable journal](#durable-journal); kept as the design record.** It keeps events across a daemon restart behind the existing
`EventJournal` port, so `koteli-cli trace`, `koteli-cli log`, and a
reconnecting client's replay still reach a task's story after a restart.

### Evidence

- `kotelid` builds its bus with `EventBus::new()`
  (`crates/application/src/daemon/bootstrap.rs`), an `InMemoryEventJournal`
  of 4096 records; nothing reads events from disk.
- Consumers of history: daemon subscriptions replay by cursor; `trace` and
  `log` subscribe from the start and print the retained records of one task;
  `EventService::task_history` reads `events_for_task` after a delegation
  ends. All of them lose everything at a restart; task records, checkpoints,
  and the usage log already survive one under
  `~/.koteli/runtime/<project-hash>/`.
- Volume, measured 2026-11-10 against the stub model through a scratch
  daemon: a one-file task published 19 task-related events (13 KB as JSON
  records), an eight-file task 33 (24 KB). About 0.7 KB per event; the
  largest were `LLMCallCompleted` (its context manifest: labels, roles,
  trust, hashes, token counts, no message text) and `AgentNodeMessage`.
  At 4096 records the in-memory journal holds roughly 120–200 such tasks.
- Content: `AgentNodeMessage.content` is a worker's conversation (task
  prompt, model turns, human messages); `AgentNodeToolCall` carries tool
  arguments and results; `AIThinkToken` carries reasoning deltas, one event
  per streamed chunk; `EventRecord.reasoning` is free text. Any of these can
  hold file contents a worker read, which may include secrets or personal
  data. Checkpoints already store a conversation on disk, but only until the
  task ends; a journal would keep it for the retention period.
- `publish` fails when the journal append fails ([contract](#contract)), and
  `EventCursor` is a process-local counter starting at zero.
- Nothing masks secrets in events today; `SecretString` hides provider keys
  only from `Debug` and `Display` in the provider code.

### Options

| Option | For | Against |
|---|---|---|
| A. Append-only JSON Lines segments under `~/.koteli/runtime/<project-hash>/events/` | No new dependency; matches `usage.jsonl` and the task records; readable with standard tools; a torn last line is easy to drop | Per-task lookup scans segments; retention deletes whole segments |
| B. An embedded database (SQLite or redb) | Indexed task and agent lookups; transactions | A new production dependency (ask-first); a binary file; more failure modes on Windows and network drives |
| C. Write the in-memory journal out at shutdown | Smallest change | Lost on a crash, which is when history matters most |

### Recommended shape (option A)

Direction set by the user on 2026-11-10: storage replaces the in-memory
journal, and it keeps full content, hardened.

1. **The file is the journal.** A `FileEventJournal` in
   `koteli-infrastructure` implements `EventJournal` and is what `kotelid`
   gives `EventBus::with_journal`. `append` writes the record to the
   current segment and assigns its cursor; memory holds only a read cache of
   the newest records (4096, today's bound) for live replay. Because
   `publish` fails when the append fails ([contract](#contract)), a disk
   error now means the event is neither stored nor broadcast: the writer
   logs it, counts it on `GET /metrics`, and retries on the next append.
2. **Format.** One line per record: `{"v":1,"cursor":<u64>,"record":<EventRecord>}`.
   Files are `events-<first cursor>.jsonl`, rotated at 8 MiB or at local
   midnight. Appends go to a buffered writer that is flushed and synced in
   batches, at most every 200 ms, so a crash loses at most that window.
3. **Cursor continuity.** At start the journal reads the newest segment's
   last cursor and continues from the next one, so a client's cursor from
   before the restart still replays. A store that cannot be opened stops
   `kotelid` from starting, with the path and the reason.
4. **Reading back.** `replay`, `events_for_task`, and `events_for_agent`
   read the cache first and the segments for older cursors, so a gap
   happens only past retention. A line that does not parse (a torn last
   line, or a variant from a newer daemon) is skipped and counted, as the
   typed client does ([versioning](#versioning)).
5. **Retention.** Whole segments are deleted at start and at each rotation
   when older than `max_age_days` or past `max_bytes` per project, oldest
   first. Proposed defaults: 7 days and 256 MiB, under a new `[events]`
   table in `koteli.toml` (a config key, so compatibility rules apply).
6. **Full content, hardened.** Every event is kept as memory holds it,
   `AIThinkToken` deltas, message text, tool arguments and results, and
   `reasoning` included. Hardening:
   - before a record is appended, known secret shapes are masked in every
     string field: the configured provider API keys by exact value, common
     key prefixes (`sk-`, `ghp_`, `github_pat_`, `xox`, `AKIA`), bearer
     tokens, and PEM private-key blocks, each replaced by
     `[masked: <kind>]`. Masking happens in `append`, so the cache, the file,
     and every client see the same record;
   - the events directory is created owner-only (0700, files 0600) on Unix;
     on Windows it inherits the user profile's ACL, which is owner-only by
     default;
   - retention bounds how long content stays on disk.
7. **One writer per project.** The journal takes an exclusive lock file in
   the events directory; a second daemon on the same project fails to start
   with the lock holder's PID.

### Constraints

- The on-disk line is a persisted schema: versioned (`v`), additive changes
  only, and an older daemon skips what it cannot read
  ([compatibility](../../.agents/rules/compatibility.md)).
- Masking reduces, not removes, exposure: a secret in a shape the patterns do
  not know, and personal data, reach the file. The file must be treated
  like the checkpoints: private to the user, never committed or shared.
- `kotelid` runs on Linux and Windows: rotation and deletion must not depend
  on deleting an open file.
- A slow or failing disk now affects event delivery, not only history.

### Unknowns

- Volume with real models: reasoning streams (one `AIThinkToken` per chunk),
  long conversations, and tool output make events larger and more numerous
  than the stub's; the size defaults should be checked against a real day's
  run.
- Append latency on the publish path with batched syncs, and whether the
  read cache needs to be larger than 4096 once the file holds history.
- Whether chat-turn events (session-level, no task) need their own reader.
- Encryption at rest was not chosen: it needs key management, and an
  attacker who can read the user's files can usually read the key too.

### Decisions (accepted 2026-11-10)

1. Option A (JSON Lines segments, no new dependency), with the file as the
   journal and memory as a read cache.
2. Retention by both age and size, at 7 days and 256 MiB.
3. Full content kept, with masking of known secret shapes, owner-only files,
   and retention as the hardening.
4. Batched syncs, at most 200 ms of events lost to a crash; a disk error
   fails the publish, as the contract already says.
5. A store that cannot be opened, or is locked by another daemon, stops
   `kotelid` from starting.

## Task lookups without a scan design

**Accepted by the user 2026-11-19 (I-039 S1: "accept the S1 design") and
built in S2 as described in the [durable journal](#durable-journal); kept
as the design record.** It removes the durable journal's limit that a task
or agent whose first event left the cache was looked up by scanning every
segment.

### Evidence

- `FileEventJournal::events_for_task` answers from the cache when the cache
  still holds the task's `TaskCreated` (found by walking all 4096 cached
  records) or holds everything the segments keep; otherwise `scan` parses
  every line of every segment, oldest first
  (`crates/infrastructure/src/event_journal.rs`, `events_for_task`, `scan`).
  `events_for_agent` does the same with `AgentSpawned`. `scan` holds no
  lock while reading, so appends do not wait, but it reads files with
  blocking calls inside the async method, so it occupies a Tokio worker
  for the whole read.
- Production callers: one. `EventService::task_history`
  (`crates/application/src/daemon/events.rs`) is called when a delegated
  coding task ends: once by `final_reading` and once by `story`, plus once
  per sub-task in `story` (`crates/application/src/daemon/chat/coding_task.rs`).
  The delegation's report waits for those reads. `events_for_agent` has no
  production caller; the runtime's, handoff's, audit's, approval's, and
  repository tools' calls are all in `#[cfg(test)]` modules. `koteli-cli
  trace` and `log` read through cursor replay, not these lookups.
- When the cache misses: the cache is the newest 4096 records, and with a
  real model every streamed reasoning chunk is one `AIThinkToken` record,
  so a long task, or tasks running beside it, can push its `TaskCreated`
  out of the cache before it ends. The root task, created first, is the
  likeliest to miss.
- Measured 2026-11-19 (release build, btrfs, warm page cache, 8 cores): a
  synthetic journal filled through `append` with, per task, `TaskCreated`,
  `AgentSpawned`, `TaskStarted`, then 40 rounds of two `AIThinkToken`
  (23-byte chunk) and one 1.5 KB `AgentNodeMessage`, until the segments
  held 250 MiB. `cargo test -p koteli-infrastructure --release --lib
  measure_lookup_on_a_full_journal -- --ignored --nocapture` (a temporary
  test, not committed; S2 commits it) printed:

  ```text
  filled 316356 records, 250 MiB, 32 segments, in 1.867997222s
  round 0: events_for_task (creation left the cache): 122 records in 1.236480189s
  round 1: events_for_task (creation left the cache): 122 records in 1.255418488s
  round 2: events_for_task (creation left the cache): 122 records in 1.233539346s
  events_for_agent (spawn left the cache): 121 records in 1.233519567s
  events_for_task (creation in the cache): 122 records in 108.28µs
  an append during a scan took 46.51µs
  ```

  At the retention cap a missed lookup costs about 1.24 s, about 39 ms per
  8 MiB segment, against 0.1 ms from the cache; a delegation with four
  sub-tasks that all missed would wait about 7 s for its report.

### Options

| Option | For | Against |
|---|---|---|
| A. Run the scan on a blocking thread (`spawn_blocking`) | Frees the Tokio worker; a few lines | The report still waits the full scan |
| B. Remember each task's and agent's first cursor in memory, set on append from `TaskCreated` and `AgentSpawned` and dropped with the segments retention deletes; a lookup reads only the segments from the one holding that cursor | Reads what was written during the task's life, the least a reader of its records needs; also replaces the walk of the cache; no persisted change | A task from before a restart is not in the map and still scans; reads the other tasks' records written meanwhile |
| C. B, plus the set of segments each task wrote to | Skips segments the task has no record in | More state for little gain: a running task writes to every segment of its life |
| D. A per-segment index file written beside each segment | Old tasks after a restart are fast too | A new persisted format (ask first); no production caller reads a task from before a restart |
| E. The delegation keeps the records its live follower already reads, instead of asking the journal | Removes the production lookup | The follower learns a sub-task only from a runtime snapshot, so it misses the sub-task's first records; the stream can lag or stop, so it still needs the journal as a fallback |
| F. A larger cache | No new code path | Memory grows with it (about 0.8 KB a record) and only moves the point where lookups miss |

### Recommended shape (B with A)

1. `FileEventJournal` keeps, under its state lock, a map from task id to the
   cursor of its `TaskCreated` and from agent id to the cursor of its
   `AgentSpawned`, filled in `append`. When a rotation's retention deletes
   segments, entries older than the oldest kept cursor are dropped, so the
   maps are bounded by retention.
2. A lookup whose id is in the map and whose cursor the cache holds answers
   from the cache, as now, without walking it to find the creation record.
   One whose cursor the cache no longer holds reads only the segments from
   the one containing that cursor through the newest, which, flushed first
   as now, hold every later record.
3. A lookup whose id is not in the map (created before this daemon started,
   or never created) reads every segment, as now.
4. Every segment read runs on a blocking thread, so no lookup holds a
   Tokio worker.
5. The `EventJournal` port, the on-disk line, and the results stay the
   same: no wire, persisted, or public change.

S2's acceptance: the measurement above, committed as an ignored test, shows
a task created three segments before the newest looked up in under 200 ms
(today 1.24 s) on the same 250 MiB journal, with the same records returned;
a task not in the map still returns its records by a full scan; unit tests
for the map's retention pruning and for a task whose creation left the
cache, each seen failing first; the limit in [durable journal](#durable-journal)
updated.

### Constraints

- No change to the `EventJournal` trait, the line format, or `[events]`
  settings ([compatibility](../../.agents/rules/compatibility.md)).
- The map is updated under the same lock as the cursor, so a lookup never
  sees a cursor without its record in a segment or the cache.
- Segments are deleted by rotation while a lookup may read them; a missing
  file is already logged and skipped (`for_each_line`), and the result can
  only lose records retention removed anyway.

### Unknowns

- How many records a real-model task publishes, so how often a delegation
  ends with its creation out of the cache; the recorded runs did not keep
  their journals. UNVERIFIED.
- A cold page cache, a slower disk, or Windows make each segment read
  slower than measured here.
- Whether `trace` and `log`, which replay from cursor 0 and filter, need the
  same map later; they are user-invoked and not on a report's path.

## Related documents

- [Architecture](../architecture/architecture.md)
- [Scheduler](scheduler.md)
- [Observability](../operations/observability.md)
- [Error handling](../quality/error-handling.md)
- [Glossary](../glossary.md)
- [ADR-0001](../adr/0001-event-driven-runtime.md)
