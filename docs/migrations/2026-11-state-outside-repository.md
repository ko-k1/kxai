---
title: State outside the repository migration
tags: [migration, compatibility, repository, store, cache, persisted-state]
related: [../architecture/configuration.md, ../core/repository-model.md, ../core/web-tools.md, ../operations/self-contained.md]
priority: required
reading_order: 11
---

# State outside the repository migration

Status: **Current — migration for the release that moves the store, the
web cache, and the endpoint record out of the project** as of 2026-11-12.

koteli no longer keeps state in the repository it works in
([design](../architecture/configuration.md#state-outside-the-repository-design),
I-016 S2 and S3). Before this release the first chat turn or task in a
directory created `.koteli/store/` there, holding a copy of the files the
agent could see, the daemon's web cache sat inside it, and a daemon wrote its
endpoint record into a project that had a `.koteli`.

## What moved

| Before | Now |
|---|---|
| `<root>/.koteli/store/blobs`, `trees`, `snapshots`, `commits.jsonl` | `~/.koteli/runtime/<hash of root>/store/` under `kotelid`; a temporary directory, removed at exit, for a runtime without a home (`koteli-cli chat`, `koteli-cli start`) |
| `<project>/.koteli/store/web-cache/` | `~/.koteli/runtime/<project-hash>/web-cache/` under `kotelid`; a temporary directory otherwise |
| `<root>/.koteli/store/transactions/<id>` | unchanged; it exists only while a commit, rollback, or snapshot apply runs, and the `.koteli` directories it leaves empty are removed with it |
| `<project>/.koteli/daemon.json`, written when the project had a `.koteli` | `~/.koteli/runtime/<project-hash>/daemon.json`, always, when the daemon has a home; nothing in the project. `~/.koteli/daemon.json` is still written |

`<root>` is the directory a repository serves: the project root for tasks,
and a chat turn's root for that turn. The new store directory is created for
the user alone (mode 0700 on Unix): it holds copies of project files, which
beside the files had the files' own protection.

## What you need to do

Nothing. An existing `.koteli/store/` is left exactly as it is:

- koteli no longer writes blobs, trees, snapshots, or commits into it, and no
  longer reads them: a snapshot id was already unusable after a restart, so
  nothing is carried over.
- koteli never deletes it. It holds earlier contents of your files. Once the
  daemon has started once on this release and
  `.koteli/store/transactions/` is empty or absent, the rest of
  `.koteli/store/` can be deleted by hand.
- A commit a crash interrupted before the upgrade is still recovered at the
  next `kotelid` start: recovery reads the staging directory where it always
  was, and looks for the commit in the new store's `commits.jsonl`, then in
  `.koteli/store/commits.jsonl`.
- Cached pages are fetched again once; the old cache is not read.
- Clients of this release find a new daemon through its runtime record, by
  the project root the record carries, so a client started in a project or
  below it reaches that project's daemon even when another daemon started
  later. They still read a `.koteli/daemon.json` an older daemon wrote, after
  the runtime records, for one release. A client of an older release does
  not read the runtime records: run it outside a project with a record of its
  own and it reaches the newest daemon through `~/.koteli/daemon.json`, as
  before.
- A `.koteli/daemon.json` an older daemon left is no longer removed by a new
  one; delete it once no older daemon runs.
- **`allow_destructive = true` in a project's `.koteli/koteli.toml` no longer
  skips confirmations** (I-016 S7). That file may be committed now, and a
  cloned repository must not switch confirmations off, so the TUI ignores
  the value there and says so when a chat starts, naming the file. To keep
  it for yourself, move the line to `.koteli/koteli.local.toml` (personal,
  ignored by git) or to `~/.koteli/koteli.toml`. "Allow for this directory"
  now writes the personal file. `allow_destructive = false` in the shared
  file still applies.
- A project's `.koteli/` can be committed: `/init` writes a `.koteli/.gitignore`
  that keeps `koteli.local.toml` and `store/` out. A project initialized
  before has none; `/init` again, or the next "allow for this directory",
  writes it.

## Rust API

| Item | Change |
|---|---|
| `FilesystemRepository::try_create_with_store(base_path, data_dir, store)` | new: a repository whose store lives in `data_dir` |
| `FilesystemRepository::try_create`, `create` | unchanged: the store beside the files, for tools and tests that own their directory |
| `FilesystemRepository::recover_interrupted_with_store(base_path, data_dir)` | new: recovery for such a repository; `recover_interrupted` is unchanged |
| `koteli_infrastructure::tools::daemon_web_cache_dir(project_root)` | removed, so a caller that still passes a project root fails to compile; use `project_web_cache_dir(dir)`, where `dir` is the directory a runtime keeps for the project, which returns `<dir>/web-cache` |
| `koteli_infrastructure::execution_store::TemporaryRuntimeHome`, `create_private_dir` | new: a koteli home that lasts as long as its holder; a directory for the user alone |
| `koteli_application::daemon::StateRoot` | new: where a runtime keeps per-project state |
| `koteli_application::daemon::AgentWorkspaceSettings` | gains the field `state: StateRoot` |
| `koteli_application::daemon::ResolvedDaemonConfig::project_state_dir()` | new: the directory the daemon keeps for its project, or `None` without a home |
| `koteli_client::discovery::DiscoverySource::Runtime(path)` | new variant, ahead of `Project` in precedence; an exhaustive `match` on `DiscoverySource` needs an arm for it |
| `koteli_client::discovery::DaemonDiscovery::with_runtime_dir(dir)` | new: the directory of runtime records; `DaemonDiscovery::new` reads none, `system()` reads `~/.koteli/runtime` |
| `koteli_shared::config_dir::RUNTIME_DIR`, `runtime()` | new: the runtime directory's name and `~/.koteli/runtime` |
| `koteli_shared::config_dir::LOCAL_CONFIG_FILE` | new: `koteli.local.toml`, a user's own settings for a project |
| `koteli_application::daemon::write_project_gitignore`, `koteli_infrastructure::agent_profiles::{PROJECT_GITIGNORE, write_project_gitignore}` | new: the `.koteli/.gitignore` `/init` writes |

No wire format, RPC method, configuration key, or CLI option changes.

## Related documents

- [Configuration](../architecture/configuration.md)
- [Repository model](../core/repository-model.md)
- [Web tools](../core/web-tools.md)
- [Self-contained operation](../operations/self-contained.md)
