# Durable journal S2: events survive a daemon restart

Status: complete — 2026-11-10

Initiative I-003 Slice S2 ([now](../../dev/now.md)), task T-084. Design:
[durable journal](../../docs/core/event-system.md#durable-journal-design),
accepted 2026-11-10.

## Goal

Under `kotelid`, the event journal is a set of JSON Lines segments under
`~/.koteli/runtime/<project-hash>/events/`; memory caches the newest 4096
records. After a restart, cursors continue and `koteli-cli trace` shows a
task from before it. Known secret shapes are masked before a record is
stored or broadcast.

## Scope

- In: a record-masking hook on `EventBus`; `FileEventJournal` (open with a
  lock, recover the cursor and drop a torn tail, append, batched flush and
  sync every 200 ms, rotate at 8 MiB or local midnight, prune by age and
  size, read back from cache or segments); `SecretMasker`; chunked replay
  in the subscription stream; `[events] max_age_days` and `max_bytes`; the
  wiring when `kotelid` has a runtime home.
- Out: the `GET /metrics` counter for failed appends (logged and counted in
  the journal only, this slice); indexes for task lookups; chat-turn readers.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/event.rs` | `EventBus::with_record_mask`: a function applied to each record before append and broadcast, so every reader sees the same masked record. |
| `crates/infrastructure/src/event_journal.rs` (new) | `FileEventJournal` and its settings. |
| `crates/infrastructure/src/secret_mask.rs` (new) | `SecretMasker`: exact known values and common key, token, and PEM shapes. |
| `crates/infrastructure/src/lib.rs` | Modules. |
| `crates/application/src/daemon/events.rs` | A stream whose pending replay ran out while it is behind the journal fetches the next chunk instead of waiting for a live event. |
| `crates/application/src/daemon/bootstrap.rs` | With a runtime home, open the file journal (failure stops the daemon) and mask with the configured API keys. |
| `crates/application/src/daemon/config.rs` | `[events]` table, defaults 7 days and 256 MiB. |
| `docs/core/event-system.md`, `docs/architecture/configuration.md`, `CHANGELOG.md` | Current behavior. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice, task, and gap state. |

## Behavior and compatibility

- Persisted schema (accepted with the design): `{"v":1,"cursor":N,"record":EventRecord}`
  per line. A line whose event this daemon cannot decode replays as `Tick`
  with its id and timestamp, so cursors stay contiguous.
- Config: new optional `[events]` table.
- Wire: none. Clients now see masked secrets in events.
- A disk error fails the publish; the cursor is not consumed.

## Tests

| Behavior | Boundary | Check |
|---|---|---|
| Records survive reopening; cursors continue; a torn last line is dropped | infrastructure unit | reopen in a temp dir |
| Replay from the cache and from segments, in chunks, contiguous | unit | cursors |
| Rotation by size; pruning by size and age keeps the newest | unit | segment files |
| A second open of a locked store fails | unit | error |
| Secret shapes and known values are masked in every string | unit | masked text |
| The bus masks before append and broadcast | core unit | both see the mask |
| A stream past its replay chunk keeps reading without a live event | application unit | all records delivered |

## Verification

Focused tests, the full gate, and a live restart: a scratch daemon runs a
task, is stopped with SIGTERM and started again, and `trace` for that task
still prints its events; the segment holds a planted `sk-…` key masked.

## Risks and rollback

Slow disks now slow `publish`; writes are buffered and synced off the
publish path. Revert to fall back to the in-memory journal; old segment
files are then ignored.

## Approvals needed

Covered by the accepted design: the persisted line format and the
`[events]` config keys. No new dependency.

## Progress log

- 2026-11-10 — drafted under I-003's approval and the accepted design.
- 2026-11-10 — implemented. Deviation: `FileEventJournal::close`, called at
  `DaemonRuntime` shutdown and drop, syncs, releases the lock, and refuses
  later appends, because tasks holding the bus outlive an in-process
  shutdown (the restart test found the lock still held). The stream reads
  the next chunk only when nothing live is buffered (the graph test found
  buffered notifications the in-memory journal had already dropped).
  Focused tests green (infrastructure journal 11 and masker 4, core event,
  application 337). Mutants killed: no chunk fetch (stream test times
  out), mask skipped (core test), torn line not truncated (journal test).
  Live: scratch daemon, `TARGETS: src/note.rs` holding a planted `sk-` key:
  `trace --output json` 19 events, 2 `[masked: api key]`, raw key 0; files
  `0600` in a `0700` directory; SIGTERM, restart: `trace` 19 events,
  identical; the next task's segment `events-…41.jsonl` starts at cursor 41
  after 40.
