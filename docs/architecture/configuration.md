---
title: Configuration
tags: [config, environment, cli, setup]
related: [../architecture/architecture.md, ../architecture/project-structure.md]
glossary: [Configuration, CLI, Environment Variable]
priority: required
reading_order: 7
---

# Configuration

Status: **Current** as of 2026-12-14.

## Resolution and ownership

Daemon configuration is resolved once by
`koteli_application::daemon::load_daemon_config`. The executable owns only Clap
argument parsing.

```text
explicit CLI options (highest priority)
             |
~/.koteli/koteli.toml
             |
built-in defaults
```

## Configuration levels

Configuration lives in a directory named `.koteli`, in exactly two places: the
user's home directory and the project root. Home holds defaults; the project
overrides them. Nothing else is consulted. This is the layout other agent
harnesses use: `~/.koteli` is always loaded, and a repository has
configuration of its own only after the TUI's `/init` creates it.

The two levels do not both apply to the same process. The daemon is a
user-level process that happens to be launched from some directory, so it reads
`~/.koteli` alone: the directory `kotelid` was started in is the repository it
serves, not a statement about how it should be configured. A project's
`.koteli` is the client's, applied by the TUI to the project it has open —
whether that project came from `/init` or from the directory the TUI started in.

The layout is the same on every platform — `~/.koteli` on Linux and macOS,
`%USERPROFILE%\.koteli` on Windows. `APPDATA`, `LOCALAPPDATA`, and the `XDG_*`
variables are not read, so there is one path to document and one place to look
when a setting does not take effect.

A turn also reads guidance that is not configuration, as no key is read from
it: the project's root `AGENTS.md`
([project instructions](../agents/conversational-agent.md#project-instructions)),
taught memory under `~/.koteli`
([taught memory](../agents/conversational-agent.md#taught-memory)), and skills
in the user's `~/.koteli/skills/` and `~/.agents/skills/` and the project's
`.agents/skills/` and `.claude/skills/`, the folders other agent harnesses
read them from ([skills](../agents/conversational-agent.md#skills)), and the
extensions in `~/.koteli/extensions/`, each a Claude Code plugin folder,
with `~/.koteli/extensions.toml`, which `koteli-cli extension` keeps
([extensions](../agents/conversational-agent.md#extensions)).

Where both levels do apply — the TUI's chat settings, today the one key
`allow_destructive` — the files apply in this order, each over the one
before: `~/.koteli/koteli.toml`, the project's shared `.koteli/koteli.toml`,
and the project's personal `.koteli/koteli.local.toml`. A project states
only its differences. The shared file may tighten but never relax: its
`allow_destructive = false` applies, its `allow_destructive = true` is
ignored, and the TUI says so when a chat starts, naming the file, because a
cloned repository brings that file. Relaxing is the user's own choice, at
the user level or in the personal file
([committed project configuration](#committed-project-configuration-design)).
Files merge by top-level key, so a table such as `[agent_sandbox]` is
replaced whole rather than merged field by field, and a sandbox is never
half one level's and half the other's.

`koteli-cli config show` reports what applies from the files of the
project it runs in; outside any project (before `/init`) it reports
`~/.koteli/koteli.toml` alone, the only file read there, and
`koteli-cli config validate` checks that file, failing an unknown key with
exit 2 (I-082 S2). It lists the three files with any it did not find,
then each setting with the level it came from (`home`, `project`, or
`local`), then under "Set but not applied" each setting a file holds that
nothing applies from it, with the reason. That covers the shared file's
`allow_destructive = true`, any other key in a project file (the daemon reads
only `~/.koteli`), and any key in the personal file but `allow_destructive`.
`--output json` keeps `found`, `path` (the most specific `koteli.toml`), and
`config` (the home and project files merged, with `allow_destructive` resolved
as above), and adds `files` (`level`, `path`, `exists`), `sources` (key to
level), and `ignored` (`key`, `level`, `path`, a stable `reason`, and
`message`). Unlike the TUI, it reports a file that does not parse as invalid
input (exit 2) instead of skipping it (I-022 S1).

Configuration layers; runtime state does not, and it is kept out of the
project. What `kotelid` keeps for a project (the store, the web cache,
events, task records, execution snapshots, checkpoints, undo records, the
validation slot, the code and agent graphs, the usage log) lives under the
home directory. The TUI's own state — `tui.toml`, the theme, and sessions —
belongs to the user and lives in `~/.koteli` too, and so does the daemon's
endpoint record ([endpoint discovery](../agents/interaction-model.md#endpoint-discovery)).
Per-project state lives under
`~/.koteli/runtime/<project-hash>/`
([local state](../operations/self-contained.md#local-state)).

Clap's displayed defaults are not treated as explicit overrides, so a file
value still wins when the user did not type the corresponding option.

The project root is the directory in which `kotelid` is started; it fixes the
repository the daemon serves and nothing else. The loader creates the user's
`~/.koteli/` template files when absent, loads `~/.koteli/.env`, reads
`~/.koteli/koteli.toml`, resolves credentials, validates the complete
configuration, and returns an immutable `ResolvedDaemonConfig`.

Starting a daemon in a directory never creates a `.koteli` in it, and neither
does a chat turn or a task: the store they snapshot into is under the home
directory, or, for a runtime without one such as `koteli-cli chat`, in a
temporary directory. The template files appear only once the project has a
`.koteli` of its own, written by the TUI's `/init`. While a commit installs its files, its staging directory
`.koteli/store/transactions/<id>` exists in the project; it is removed when
the commit ends, with the `.koteli` directories it leaves empty
([repository model](../core/repository-model.md#filesystemrepository)). The
daemon never writes templates into a project, not
even one that already has a `.koteli`; `/init` is the only thing that does.
It writes a `.koteli/koteli.toml` holding, commented out, only the keys a
project file sets, a `.koteli/.gitignore`, the root `.agentignore`, and a
starting root `AGENTS.md`
([project instructions](../agents/conversational-agent.md#project-instructions)),
each only when missing; it writes no `agents.toml`, which the daemon reads
from `~/.koteli` alone (I-016 S4). No answer to a confirmation writes a
project `.koteli`: until 0.2.0-rc.3 the TUI's "Allow on this dir" saved
`allow_destructive = true` into the personal `.koteli/koteli.local.toml`,
which let every later chat there run without asking and said so nowhere
(T-510). Such a file still applies; delete the line to be asked again, or
write it by hand to stop being asked
([committed project configuration](#committed-project-configuration-design)).
Clients find the daemon
through its record in `~/.koteli/runtime/<project-hash>/daemon.json`, which
carries its project root.

Project-root discovery walks up from the working directory and stops at the
home directory: `~/.koteli` is the user level, so it is never a project root.

## Defaults

| Setting | Default |
|---|---|
| `port` | `42137`, or a free one when that is taken |
| `http_port` | `42138`, or a free one when that is taken |
| `workers` | `5` |
| the daemon's model | `--llm-provider`/`--llm-model`, else the model chosen last, else none: a turn that names no model fails with how to set one up, and `koteli-cli ask` exits 3 (I-088 S1). Its status then names no provider and gives that line as it stands at each read, or, once a model is picked, names it (I-088 S2). `mock`, the deterministic offline backend, runs only when named (`--llm-provider mock`, `ask --model mock/mock`) |
| `repository_mode` | `project` |
| `repo_path` | `.` (resolved against the daemon project root) |
| `auto_compact` | `true` |
| `auto_compact_threshold` | `80` |
| `default_agent` | `auto` (auto mode: no agent profile chosen; every client starts a new conversation with it) |
| model/base URL/temperature | provider default or unset |
| context window | what the model's provider says ([the context window](smart-compaction.md#the-context-window)) |

No provider, credential, config file, network service, or environment variable
is required to start the default daemon. The current project is opened as the
repository.

## Configuration files

### `koteli.toml`

Every field is optional:

The model is not chosen here: `koteli-cli login` and `/models` choose it
([logging in](#logging-in-to-a-provider), [choosing a model](#choosing-a-model)).
`llm_provider`, `llm_model`, `llm_api_key`, and `llm_base_url` are refused
with the way to move them (I-082 S10, [migration](../migrations/2026-12-models-leave-koteli-toml.md)).

```toml
# llm_temperature = 0.7
# context_window = 200000   # to use less than the model's own, which its provider is asked for

auto_compact = true
auto_compact_threshold = 80
# default_agent = "auto"    # auto mode, or the agent profile new conversations start with

# port = 42137
# http_port = 42138
# workers = 5

# "project" (default) or explicit volatile "memory"
# repository_mode = "project"
# repo_path = "."

# [sandbox]
# max_blob_size = 1_048_576

# The shell of auto mode and of profiles with bash = true. The image must exist locally.
# [agent_shell]
# mode = "host"               # default: commands run in the project; "oci" runs
#                             # them in a container on a filtered copy and writes
#                             # what they change back when each ends; "disabled"
#                             # offers no bash. "transactional_host", the old name,
#                             # is read as "host" with a warning
#
# [agent_sandbox]
# runtime = "auto" # auto, docker, or podman
# image = "project-selected-local-image"

# Image generation for the create_image chat tool; without it the tool is not
# offered. The key must be an environment reference; each call costs money.
# [image]
# provider = "openai_compat" # or "mock"
# base_url = "https://api.openai.com/v1"
# model = "gpt-image-1"
# api_key = "$env:OPENAI_API_KEY"

# Operator-declared tools, offered to turns whose profile grants bash. The
# model fills in the parameters; the program gets them as argv, with no shell.
# [[command_tool]]
# name = "convert_units"
# description = "Convert a quantity between units."
# program = "python3"                 # a bare program name, no path
# args = ["scripts/convert.py", "{value}", "--to={unit}"]
# timeout_secs = 30                   # default 60, at most 120
# destructive = false                 # default true: each call is confirmed
# [command_tool.parameters]
# value = "The quantity, such as 12kg"
# unit = "The unit to convert to"

# MCP servers the user runs, whose tools go to turns whose profile grants
# bash (ADR-0021). Each call is confirmed unless `allow` names the tool.
# [mcp_servers.release-info]
# command = "python3"                # found on PATH, or an absolute path
# args = ["/home/me/tools/release_info.py"]
# env = { RELEASE_TOKEN = "…" }      # beside PATH, HOME, and the locale
# cwd = "tools"                      # absolute, or under the project root
# timeout = 60                       # seconds a call may take, at most 600
# enabled = true
# allow = ["release_codename"]      # tools that run unconfirmed

# How far implementers may hand files to sub-agents with spawn_subtask.
# [orchestration]
# max_depth = 3               # tasks in one chain, 2..=5
# max_children_per_task = 4   # sub-agents per implementer attempt, 1..=16

# How delegated changes are built and tested.
# Delegated elevated and high-risk changes to a Rust library crate get a
# Tester step that writes integration tests for them (I-052 S2).
# [tester]
# enabled = true              # default; false turns the Tester off

# How a delegated change whose written file moved on is committed (I-056 S4):
# "causal" merges it unless a definition it touched also changed; "strong"
# never merges it (the attempt runs again on the current file); "eventual"
# merges it as text alone. An agent profile's `consistency` overrides it.
# [consistency]
# level = "causal"            # default; or "strong", "eventual"

# How chat turns are routed (I-056 S5): "off" routes nothing; "advise" tells
# the turn's model the route (new_task with targets, answer, control) and
# why, and every message reaches the model, which makes a change itself or
# delegates it (I-087 S2). "decide", which delegated a new_task turn without
# a chat model call (I-066), is read as "advise" with a warning.
# [router]
# mode = "off"                # default since I-098 S2 (was "advise"); or "advise"

# How many tasks of one domain run at once (I-057 S2): a domain is the area
# of a task's first target (a crate's directory, or "root"). 0 is no limit.
# This daemon's rank in a node hierarchy (I-058 S2); its id and signing key
# are kept in ~/.koteli/node.json and node.key, made at a peer's first
# pairing, or at start with [subagents] run_coding_task = true (I-098 S5).
# [node]
# rank = 0                    # default: the root

# [scheduler]
# domain_limit = 0            # default for every domain
# [scheduler.domains]
# "crates/core" = 1

# What a domain may spend over a window before new delegations to it are
# refused (I-073 S2). 0 or absent is no cap; a domain's own caps replace
# every domain's.
# [scheduler.spend]
# max_tokens = 0
# max_usd = 0.0
# window_hours = 24
# [scheduler.spend.domains."crates/auth"]
# max_usd = 2.5

# Domains named by path prefix (I-073 S3): a task whose first target is
# under one belongs to it, the longest prefix winning; the limits above
# then take the name.
# [scheduler.named_domains.auth]
# paths = ["src/auth/", "crates/login/"]

# [validation]
# cache = true                # keep a warm build directory per project
# cold_timeout_secs = 900     # limit per check for that directory's first build
# idle_slot_days = 14         # delete slots unused this long at start; 0 keeps them
# sandbox = "host"            # or "oci": cargo checks in the [agent_sandbox] container;
#                             #    or "firecracker": each check in a microVM (I-058 S3)

# The microVM for sandbox = "firecracker"; the daemon refuses to start without
# the binary, /dev/kvm, the kernel, or the rootfs (whose init contract is in
# the security model).
# [firecracker]
# binary = "firecracker"
# kernel = "/path/to/vmlinux"
# rootfs = "/path/to/rootfs.ext4"
# vcpus = 2
# memory_mib = 2048

# How long the durable event journal keeps events.
# [events]
# max_age_days = 7            # delete event segments older than this
# max_bytes = 268435456       # past this per project (256 MiB), delete the oldest

# What a prompt does while no client can answer it (ADR-0015).
# [sessions]
# unattended = "wait"         # or "automate": answer prompts by policy
# unattended_wait = 86400     # seconds a prompt waits with no client attached
# automate_merge = "refuse"   # or "merge": the merge gate in automate mode

# How the `agent` tool's explorers and change agents run (ADR-0024).
# [subagents]
# local_at_once = 1           # agents at once on lm-studio or ollama (1 to 8)
# run_coding_task = false     # true: chat turns are offered run_coding_task too,
#                             # with world_why and the compiled context of the
#                             # files a message names (I-098 S2); the daemon
#                             # builds its task runtime, keeps the world and
#                             # the project memory, and makes its node key at
#                             # start (I-098 S5)

# Tools a turn is offered beyond the default set (I-098 S2): any of
# "find_symbol", "find_references", "call_graph", "module_graph",
# "data_analyze", "describe_image", under the same grants as before.
# [tools]
# extra = []                  # default; e.g. ["describe_image"]

# What models cost, in USD per million tokens, for task status.
# [prices]
# as_of = "2026-11-03"        # when you took the prices; shown beside every cost
# [prices.models."deepseek-chat"]
# input = 0.27
# cached_input = 0.07         # optional; defaults to input
# cache_write = 0.27          # optional; defaults to input
# output = 1.10               # also reasoning tokens
```

The accepted top-level fields are exactly:

```text
port, http_port, workers, repository_mode, repo_path,
llm_temperature, context_window, auto_compact, auto_compact_threshold, default_agent,
sandbox, agent_shell, agent_sandbox, image, command_tool, mcp_servers, orchestration,
allow_destructive, validation, tester, consistency, router, scheduler, node, firecracker, events, prices, telemetry, sessions, conversations, remote, subagents, tools
```

`conversations` is `sessions` by its name before 2026-12, read for one
migration release.

`[tools] extra` names tools a turn is offered beyond the default set
(I-098 S2): `find_symbol`, `find_references`, `call_graph`, and
`module_graph` under `read` (explorers have them always), `data_analyze`
under `read`, and `describe_image` under `read`. Any other name, `world_why`
included, stops the daemon at startup naming the six it takes; `world_why`
comes with `[subagents] run_coding_task = true`.

`[image]` accepts `provider` (`openai_compat` or `mock`, required),
`base_url` (default `https://api.openai.com/v1`), `model` (required for
`openai_compat`), and `api_key`, which must be a `$env:NAME` reference: a
literal key, an unset variable, or a missing model stops the daemon at
startup with the reason. The endpoint is OpenAI's
`POST {base_url}/images/generations`; an answer by `b64_json` or by URL is
accepted, and anything but a PNG is refused.

Each `[[command_tool]]` entry declares one tool for daemon chat turns whose
profile grants `bash`. `name` (lower-case letters, digits, and `_`, at most 48
characters, not a built-in tool's name), `description`, and `program` (a bare
name found on `PATH`, or in the sandbox image) are required. `args` is the
argument template: each `{parameter}` is replaced by the model's value, also
inside a longer argument. `parameters` maps each name to its description;
every parameter is a required string and must appear in `args`. The daemon
refuses to start, naming the tool, on any mistake: a malformed, repeated, or
built-in name; an empty description; a program with a path; a timeout of 0 or
over 120; a placeholder with no parameter, or a parameter never used; or a
fixed argument that is an absolute or parent path.

Each `[mcp_servers.<name>]` table names a Model Context Protocol server the
daemon runs ([ADR-0021](../adr/0021-extensions-mcp-first.md), I-096 S2). `name`
is letters, digits, `_`, and `-`, at most 48 characters; `command` (a
program found on `PATH`, or an absolute path) is required; `args`, `env`,
`cwd` (absolute, or under the project root, which is the default),
`timeout` (seconds a call may take, default 60, at most 600), `enabled`
(default true), and `allow` (tools, by the server's names, that run
without a confirmation) are optional. The daemon refuses to start, naming
the entry, on a malformed name or command, a timeout of 0 or over 600, a
relative `cwd` leaving the project root, or an empty or malformed `env`
name or `allow` item. A server starts on the first turn that offers its
tools, with `PATH`, `HOME`, the locale, and its `env` and nothing else of
the daemon's environment, and runs for the daemon's life; one that exits is
started again on the next turn, and one that fails to start is logged and
tried again a minute later ([conversational agent](../agents/conversational-agent.md#mcp-servers)).
A project's own servers, in its `.mcp.json`, run only once the user
approves each, and never read `allow`
([conversational agent](../agents/conversational-agent.md#mcp-servers), I-097 S2).
An extension's servers, in `~/.koteli/extensions/<name>/.mcp.json`, run
as these do, each call confirmed; a name `[mcp_servers]` holds stays the
user's ([extensions](../agents/conversational-agent.md#extensions), I-097 S3).

`[orchestration]` bounds sub-agents (Roadmap 4.1). `max_depth` (default 3,
`2..=5`) is the most tasks one chain of parents and children may hold,
counting the task a chat delegated; a coordinator's steps already sit at
depth 2, so 2 keeps them and stops implementers from spawning under one.
`max_children_per_task` (default 4, `1..=16`) is the most sub-agents one
implementer's attempt may start with `spawn_subtask`; a coordinator's plan
steps are not counted. The runtime refuses a child past either limit.

`[agent_shell] mode` says where a chat turn's commands run (ADR-0025
Decision 1): `"host"`, the default, in the project itself; `"oci"` in the
`[agent_sandbox]` container, on a copy of the project without the files the
agent policy hides, what a command changed there written to the project when
it ends; `"disabled"`, nowhere, with no `bash`. Under `[subagents]
run_coding_task = true` a command runs in a copy whose changes are staged
for the turn, in either mode
([security model](../core/security-model.md#process-execution)).
`"transactional_host"`, the name of `"host"` until I-098 S4b, and the older
`"untrusted_host"` are read as `"host"`: the daemon logs a warning and
`koteli-cli config validate` prints it
([migration](../migrations/2026-12-commands-and-writes-in-the-project.md)).

`[validation]` controls the warm validation slot. With `cache` (default
true), `kotelid` validates every delegated change in one persistent checkout
and build directory per project, under
`~/.koteli/runtime/<project-hash>/validation/slot-0/`, instead of a fresh
temporary build each time; it can hold several gigabytes for a large
workspace. `cold_timeout_secs` (default 900, above zero) is the limit per
check until that directory has finished one build; after that the normal
120 s limit applies. `idle_slot_days` (default 14) deletes, when the daemon
starts, every project's slot unused for that many days (`0` keeps them all);
a deleted slot costs its project one cold build. Daemons started by tests
never get a slot. `sandbox` (default `"host"`) chooses where the cargo checks
run: `"oci"` runs them in the `[agent_sandbox]` container with no network,
after fetching dependencies on the host into the slot, and requires
`[agent_sandbox]`, `cache = true`, and an image that can run cargo and
clippy, or the daemon refuses to start
([security model](../core/security-model.md#workspace-validation-and-commit-binding)).
A chat turn's `run_checks` builds in the slot only under `[subagents]
run_coding_task = true`; otherwise it builds where the turn's `bash` runs,
in the project with its own build output or in the `oci` container
(ADR-0025 Decision 5).

`[events]` sets how long the durable event journal keeps events under
`~/.koteli/runtime/<project-hash>/events/`: segments older than
`max_age_days` (default 7) or past `max_bytes` per project (default 256 MiB),
oldest first, are deleted when the daemon starts and when it begins a new
segment. Both must be greater than zero
([event system](../core/event-system.md#durable-journal)).

`[sessions]` sets what a prompt (a tool confirmation, the merge gate, a
worker's question) does while no client can answer it
([conversational agent](../agents/conversational-agent.md#current-implementation)).
`unattended` is the mode of a session that never chose one:
`wait` (the default) keeps a prompt waiting up to `unattended_wait` seconds
(default 86400, 24 h; greater than zero) while no client is attached, and an
attached client has 300 s from when it attached; `automate` answers each
prompt at once by policy: a tool confirmation is allowed (the turn has only
the tools its profile grants), the merge gate follows `automate_merge`
(`refuse`, the default, or `merge`), and a worker's question is told no human
is available. Each automated answer is recorded as decided by `policy`.
`[conversations]`, the table's name before 2026-12, is read the same for one
migration release, with a warning in the daemon's log and from `koteli-cli
config validate`; when both are set, `[sessions]` applies
([session namespace migration](../migrations/2026-12-session-namespace.md)).

`[subagents]` sets how the `agent` tool's agents run
([explorers](../agents/conversational-agent.md#explorers),
[change agents](../agents/conversational-agent.md#change-agents),
[ADR-0024](../adr/0024-subagents.md)). `local_at_once` (default 1, from 1 to
8) is how many of a turn's agents, explorers and change agents together,
run at once when the turn's model runs on this machine
(`lm-studio`, `ollama`), which answers one request at a time; on any other
provider at most 3 run at once. `run_coding_task` (default `false`) offers
chat turns `run_coding_task` again, beside `agent`, where the turn may write
and run commands ([run_coding_task off the default turn](../migrations/2026-12-change-agents.md)).
Only with it does the daemon build the pipeline those tasks run on (I-098
S5): the task runtime and its scheduler, the validation and review pipelines
(the warm slot, a Firecracker or OCI `[validation] sandbox`), checkpoints and
the resume at start, the usage log, the project memory, and the
[Semantic World](../semantic/semantic-world.md#what-exists-today); and it
makes the node key at start. Without it `task list` lists no task, the
`world` commands answer that no world is kept, `memory list` shows only what
the user taught, a peer's task is refused, and what an earlier daemon kept
under `~/.koteli/runtime/` is left as it was, unread.

`[telemetry]` sets `otlp_endpoint`, the OTLP/HTTP base URL (`http://` or
`https://`, for example `http://127.0.0.1:4318`) that `kotelid` exports each
delegated task's trace to, posting to `<otlp_endpoint>/v1/traces`. Without
it the daemon takes the standard `OTEL_EXPORTER_OTLP_ENDPOINT` from its
environment; with neither, nothing is exported and no exporter runs. Any
other value refuses to start the daemon. Like every daemon setting it is
read from `~/.koteli/koteli.toml` only, so a project cannot send its user's
traces elsewhere ([trace export](../operations/observability.md#trace-export)).

`default_agent` names what every client starts a new conversation with:
`auto`, the default, or an agent profile (a section of `agents.toml`, such
as `build` or `planner`). It applies to `koteli-cli ask` without `--agent`,
a new GUI conversation until `/agent` chooses, a blank TUI tab (whose agent
is the one whose profile it names; a profile the TUI has no agent for
leaves its own default), and a turn that names no profile. In auto mode no
role profile is used: the daemon routes each turn by `[router] mode`,
and the turn reads, writes, and runs commands itself, each write and
command confirmed, or delegates a change (I-087 S1, S2;
[interaction routing](../semantic/interaction-routing.md#what-exists-today)).
The daemon reports it in `daemon_status`; an empty value refuses to start
the daemon, and so does a profile named `auto` in `agents.toml`
([migration](../migrations/2026-11-auto-mode-default.md)).

`[remote]` starts the opt-in TLS listener for clients on other machines
([ADR-0016](../adr/0016-remote-daemon-clients.md)): `listen` is the
`<ip>:<port>` it binds (for example `"0.0.0.0:42139"`; a host name is
refused), and `max_clients` (1 to 64, default 8) is how many distinct client
tokens may be connected at once, each with as many connections as its
client opens. Without `listen` nothing binds beyond loopback, and
`max_clients` alone is refused. The listener serves the TCP API over TLS 1.3
only, accepts client tokens only, and uses a self-signed certificate created
on first start in `~/.koteli/auth/remote-key.pem` (mode 0600) and kept, so a
pinned fingerprint survives restarts; a listener that cannot start stops the
daemon. A listener bound to one address keeps it, so on a machine whose
address changes (a laptop moving between networks) bind `0.0.0.0` instead:
only TLS and a client token get past it. Like every daemon setting it is read from `~/.koteli/koteli.toml`
only, so a project can never open its user's daemon to the network
([remote daemons](../agents/interaction-model.md#remote-daemons)).

```toml
[remote]
listen = "0.0.0.0:42139"
max_clients = 8
```

`[prices]` costs each task attempt's recorded model usage in `task status`
and `get_task`. Each `[prices.models."<model>"]` table is keyed by the model
name `task status` shows and needs `input` and `output` (USD per million
tokens, finite, at least zero); `cached_input` and `cache_write` default to
`input`, so set both for a Claude model, whose turns are mostly cached input
([prompt caching](../agents/conversational-agent.md#prompt-caching)).
Reasoning tokens cost `output`. Costs are worked out when a task
is read, never stored, so a corrected price re-costs every task the daemon
still knows. The policy gateway's question and the independent review are
priced at the model they went to (the task's profile, or the `reviewer`
profile). Tokens of a model with no price, and of a gateway or review call
whose provider reported no usage, are shown as unpriced tokens, never as
free. No prices ship with koteli: copy them from your provider's price page
and set `as_of` to that date. Like every daemon setting, `[prices]` is read
from `~/.koteli/koteli.toml` only; a project's file does not change it.

`kotelid` also appends one line per finished task to
`~/.koteli/runtime/<project-hash>/usage.jsonl`: its parent, session, final
state, and each attempt's outcome and usage, never money. The file only grows;
delete it to start measuring afresh. `koteli-cli task cost` reports over it at
the current prices.

Unknown fields and malformed TOML are startup errors. The daemon no longer
logs a warning and silently falls back to defaults, because that can run with a
different repository, provider, or listener than the operator requested.

### `.env`

The daemon reads `~/.koteli/.env` before credential resolution. A malformed
file is a startup error. It is intended for provider credentials, for example:

```dotenv
ANTHROPIC_API_KEY=...
```

Do not commit `.koteli/.env`. Configuration debug output redacts API-key values,
and daemon status/profile/event DTOs have no credential fields.

### `agents.toml` and prompts

The daemon's roster is `~/.koteli/agents.toml` and nothing else, on the same
rule as `koteli.toml`: a `.koteli` in the working directory — or beside the
`kotelid` binary — never configures the daemon. Levels are not merged either,
because half a project agent grafted onto half a user agent would be nobody's
intent. A `prompt.file` resolves inside the `.koteli` directory that supplied
the roster and cannot read its way out of it.

Agents therefore run under the user's profiles wherever the daemon serves. A
project states its differences through the settings a client applies to the
project it has open — `koteli.toml`'s chat keys and `.koteli/.agentignore` —
not by redefining the daemon's roster. When neither ignore file exists, the
built-in default policy still hides secrets, keys, build output, and agent tool
state.

Agent profiles may select a provider/model, context window, prompt, and tool
permissions. A profile that names no provider, itself or in `[default]`, runs
on the daemon's own model: `--llm-provider`, else the model chosen last
(I-082 S10), with its key, and that model, base URL, and temperature for
whichever of them the profile leaves unset. The seeded `agents.toml` declares
its roles (`build`, `planner`, `architect`, `code-reviewer`: prompts and
tools) that way, with providers only as commented examples, so they run on
whatever model the user picks. On a daemon with no model a profile that
names no provider has none either, and its turn fails with the setup line;
the policy gateway then asks the task's own model, as it does when the
`planner` profile is on `mock` (I-088 S1). Before I-088 a fresh install
answered on `mock` (I-082 S2). Profile resolution and backend health are
application-owned.
Private profile credentials and prompt text are not returned by daemon status
or profile RPCs.

A profile may name `fallback = ["other", ...]`: other declared profiles whose
models answer, in order, a call its provider could not serve: rate limit,
quota, network, timeout, server error, or not ready. A profile with a later
profile in its chain retries a failed call once, within 5 s and without
waiting out a longer `Retry-After`, before handing it on; the chain's last
profile, and a profile with no fallback, keep the full retries (6 attempts
within 2 minutes). A credential, request, or context-size error is not handed on. A
streamed call announces each fallback as a retry notice; when part of the
failed answer already streamed, the notice tells the reader to discard it
(`reset_partial`), as a provider's own retry does. A profile whose provider
failed that way is passed over for a minute while a later one
in the chain is not; when all are, each is tried again in order. Only the
named profiles' provider, model, and credentials are used, never their own
`fallback`. A name that no profile declares, the profile's own, or a repeat is
dropped with a warning, and a fallback whose backend cannot be built is left
out of the chain. A call a fallback answered is priced and counted under the
fallback's model: in the task's usage (`task status` shows e.g. `3 by
backup-model`), in `task cost`, and in the task and chat series by model of
`GET /metrics`.

Eight optional profile names have a system role, and examples are commented
out in the seeded `agents.toml`: `compactor` summarizes chat history for
[smart compaction](smart-compaction.md) in place of the session's own model, and `reviewer` runs the independent
review of high-risk changes ([adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today)).
The review uses only `reviewer`'s provider and model, never its prompt or
tools; without it the review runs on the implementer's model, and a
`reviewer` profile that fails to resolve skips the review rather than fall
back. The report names which model reviewed.

`low-risk`, `elevated-risk`, and `high-risk` route delegated tasks by the
risk assessed when they are delegated: a task of that risk runs its worker
and its coupling question on the profile's provider and model (with its
`fallback` chain) and its context window, while the prompt and tools stay
the task's own profile's. A split task's sub-tasks share its risk and so its
model, and a review without a `reviewer` profile runs on the routed model.
Without the profile for a task's risk the task runs on its own profile, as
before. A risk profile that cannot be built (unknown provider, missing key)
fails the attempt rather than run the task on another model. When a rejected
change wrote files that raised the task's risk (a `src/` task that wrote
`src/auth/session.rs`), the task keeps the raised risk, so its retry runs on
that risk's profile. The model that ran is in the task's usage (`task
status`, `task cost`, the metrics by model), and a review on a routed model
is reported as `reviewed by profile high-risk (<model>)`.

`fast`, `balanced`, and `powerful` route delegated tasks by the tier of
their complexity score ([model router](../operations/model-router.md#what-exists-today)):
below 0.30 `fast`, below 0.60 `balanced`, else `powerful`. As with the risk
profiles, only the provider, model, `fallback` chain, and context window are
used. A declared risk profile for the task's risk wins over its tier, so a
high-risk change keeps its safety routing; without the profile for its tier
a task runs on its own profile. Each attempt is scored when its plan is
compiled, and each sub-task of a split task has its own plan and so its own
tier. The first attempt's coupling question is asked before its plan is
scored, so it runs on the risk profile or the task's own; a retry's uses the
last attempt's tier. A tier profile that cannot be built fails the attempt.
The daemon logs the tier with `task model routed`.

A profile may name `escalate = "<profile>"`: after an attempt on its model
was rejected (failed checks or review), the task's retry runs on the
named profile's provider, model, and context window, again with the task
profile's prompt and tools. Each rejected attempt follows one more link, from
the profile the task started on (its risk profile when declared, else its
tier profile when declared, else its own); the last profile in the chain keeps the remaining retries, and a chain
that loops stops before it would repeat a profile. A name that no profile
declares, or the profile's own, is dropped with a warning. A `task retry`
starts a new task from the start of the chain. The daemon logs `task model
routed` with the profile and the number of rejected attempts.

With a `budget-usd` and `[prices]`, spend moves a retry too (I-053 S4): when
the rejected attempt cost at least half of what the task's budgets had left
before it, its retry follows one more link of the chain (the daemon logs
`the rejected attempt spent half of what was left; escalating its retry`);
and when what is left cannot pay for another attempt on the model that gives,
estimated as the rejected attempt's own tokens at that model's price, the
attempt is refused before any model call as `failed (budget)`, saying what
was left and what it would cost.

A profile may set `consistency = "strong" | "causal" | "eventual"`: the
level its tasks are committed at, over the project's `[consistency] level`
(another value is ignored with a warning naming the profile, which then uses
the project's;
[consistency model](../core/consistency-model.md#definition-level-consistency-design-i-056)).

A profile may set `capabilities = ["vision", "long-context", "python", …]`:
what its model can do beyond plain code (`vision`, `long-context`, or a
language: `rust`, `python`, `typescript`, `javascript`, `go`, `java`,
`kotlin`, `ruby`, `c`, `cpp`, `csharp`, `swift`; another name is ignored with
a warning). A delegated task needs `vision` when one of its files is an
image, a language when one of its targets is in a language some profile
declares, and `long-context` when its targets' estimated tokens exceed half
the routed model's window; when the profile it is routed to lacks one, its
attempt runs on the cheapest declared profile that has them all (by its
model's dearest token price, unpriced ones last by name), and `task status`
shows `Routed: <profile>, routed from <profile>: needs …`. No profile with
them all routes it as before (I-053 S3).

A profile may set `budget-usd = <dollars>`: the most everything the system
spends on one task of that profile and the sub-tasks under it may cost
across their attempts (workers' calls, fallback answers, policy-gateway
questions, and reviews), at the `[prices]` in `koteli.toml`. Before each
attempt the daemon prices what was spent under each budget that covers the
task: its own profile's and that of every task above it whose profile has
one, counting attempts that ended and what attempts still running have
spent so far. When any of them is spent, the attempt is refused before any
model call and the task fails, saying whose budget it was and what was
spent of what; `task status` shows the attempt `failed (budget)`. Otherwise the attempt's token limit is lowered to what the
least of the rests buys at its model's dearest token price, so it stops
like any attempt over its token budget (`failed (budget)` in `task
status`). The limit is checked after each answer, so a task can end over
its budget by the one call that crossed it, and a tree of tasks by one
call per agent running at once. A model `[prices]` leaves out gets no
token cap, and the check between attempts counts only what is priced. A
value that is not an amount above zero is dropped with a warning.

When a budget lowers a worker attempt's token limit, the attempt runs instead
on a cheaper declared `fast`, `balanced`, or `powerful` profile, or the task's
own, when its model is priced below the routed one and the budget buys it
more tokens: the dearest of those that gets the full limit, else the one that
gets the most. A task its risk profile routed, a resumed attempt, and a
profile earlier in the task's `escalate` chain are never routed down this
way ([routing by cost](../operations/model-router.md#routing-by-cost-design)).

A profile may set `reasoning = ["low", "medium", "high"]`: the thinking
levels its model accepts. A chat turn may then answer on that profile's model
at one of those levels, or `off`, which every profile accepts
([choosing the model and thinking level](../agents/conversational-agent.md#choosing-the-model-and-thinking-level)).
Levels are listed lowest first whatever their order in the file; `off` and
repeats are dropped, and a name outside `low`, `medium`, and `high` is
dropped with a warning. `get_agent_profiles` reports the list on each
profile, empty when none is declared. Declare only levels the model accepts:
the daemon sends a declared level to the provider as it is, and a model that
does not reason, or does not know that level, refuses the call.

### `tui.toml`

`~/.koteli/tui.toml` holds the TUI's own settings, edited from
`/preferences` or by hand. Every table and key is optional:

```toml
[render]
fps = 60                      # 10..=240
synchronized_output = "auto"  # "auto" | "on" | "off"

[mouse]
mode = "full"                 # "full" | "scroll" | "off"

[copy]
on_select = true              # copy when a mouse selection is released
clipboard = "auto"            # "auto" | "native" | "osc52"

[ui]
developer_mode = false        # show the daemon status and key-hint row
file_icons = "nerd"           # "nerd" | "plain" | "text": sidebar Files icons
```

`mouse.mode = "scroll"` keeps the wheel and clicks but drags select nothing;
`"off"` releases the mouse so the terminal's own selection works.
`copy.clipboard = "native"` uses only the platform's clipboard tools and tmux,
`"osc52"` only the terminal. The status bar is one row, with the directory
and git branch at the left and the context meter at the right;
`ui.developer_mode = true` adds a row below it with the daemon connection,
task counts, and the current view's key hints, on every screen.
`ui.file_icons` picks the glyph left of each name in the sidebar's Files tree:
`"nerd"` (the default) draws per-filetype Nerd Font glyphs in Neovim devicon
colours with open or closed folders, and needs a Nerd Font in the terminal, or
the glyphs draw as boxes; without one, `"plain"` draws `▸`/`▾` on folders and
`▫` on files, and `"text"` a `≡` page on files. Each table
loads on its own: a missing table takes its defaults, and an invalid one
takes its defaults with a logged warning while the others still apply.
Saving from `/preferences` rewrites only these four tables and keeps any
other table or key; a file that does not parse is left unchanged and the
save reports an error.

## Daemon CLI

```text
Usage: kotelid [OPTIONS]

      --port <PORT>
      --workers <WORKERS>
      --repo-path <REPO_PATH>
      --repository-mode <REPOSITORY_MODE>
      --llm-provider <LLM_PROVIDER>
      --llm-api-key <LLM_API_KEY>
      --llm-model <LLM_MODEL>
      --llm-base-url <LLM_BASE_URL>
      --llm-temperature <TEMPERATURE>
      --context-window <TOKENS>
      --http-port <HTTP_PORT>
      --daemonize
```

The TCP and HTTP listeners are both always started on `127.0.0.1`. A daemon
serves one project, so a second project has a `kotelid` of its own: it finds
the default ports taken and takes free ones, and clients started in each
project find its daemon by the endpoint record
([discovery](../operations/self-contained.md#local-state)). A port chosen by an
option or in `koteli.toml` never gives way: when it is taken, `kotelid` names it
and stops. A second `kotelid` for the same project stops too, naming the first
one's pid (I-105 S1). The
`--http-port` option changes the always-on HTTP/REST/SSE listener; it is not an
enable switch. `--repository-mode` takes `project` (the default) or `memory`,
as the `repository_mode` key does.

Its log, on standard output, has colours only on a terminal.

`--daemonize` starts the daemon in the background with the same options: it
detaches from the terminal, appends its output to `~/.koteli/kotelid.log`, and
the command returns once the daemon answers `GET /healthz`, printing its pid,
ports, log, and how to stop it. A daemon stops gracefully on Ctrl+C, and on
Unix also on `SIGTERM` (`kill <pid>`), first stopping each running chat turn so it keeps its work, within 10 s (I-092 S3), then removing its endpoint and token files;
each shutdown step has a deadline. The running daemon's pid is recorded in
`daemon.json` (`pid`), which serves as its PID file.

## Credential resolution

For the selected provider, credentials are resolved in this order:

1. explicit `--llm-api-key`;
2. provider-specific environment names such as `ANTHROPIC_API_KEY`;
3. `KOTELI_LLM_API_KEY`;
4. the provider's login in `~/.koteli/credentials.json` (below).

Empty values are ignored. A base URL resolves the same way: `--llm-base-url`,
then the login's base URL, then the provider preset's. With no
`--llm-provider`, the daemon starts on the model chosen last
(`~/.koteli/runtime/model.json`, [choosing a model](#choosing-a-model)), its
key and base URL resolved the same way. `mock` needs no key. If a configured real provider
is missing a key or has invalid startup settings, the daemon remains available
for status and reports a typed provider readiness error; provider-backed work
fails explicitly rather than silently using another backend.

A configured key may name an environment variable instead of holding the
secret, so no credential is written to disk:

```toml
api-key = "$env:ANTHROPIC_API_KEY"
```

An unset referenced variable is reported and treated as no key, never as the
literal string. Provider-specific names are derived from the provider
(`{PROVIDER}_API_KEY`, e.g. `anthropic` → `ANTHROPIC_API_KEY`); `lm-studio`
additionally falls back to `LM_API_TOKEN`.

### Logging in to a provider

`koteli-cli login` stores a provider's key or base URL once, as pi and
opencode do, so no key is written into `koteli.toml` or the shell's
environment (I-082 S6):

```text
koteli-cli login openai                 # asks for the key
printf %s "$KEY" | koteli-cli login groq --key -
koteli-cli login lm-studio --base-url http://192.168.0.200:1234/v1
koteli-cli login kilo --key - --base-url https://api.kilo.ai/api/gateway
koteli-cli login                        # lists logins, never their keys
koteli-cli logout openai
```

On a terminal, `login` shows nothing of the key as it is typed or pasted
(T-518); Backspace and `Ctrl+U` correct it, and `Ctrl+C` ends the login with
nothing saved. Otherwise it reads the key as a line from stdin.

The TUI's `/login` and `/logout` keep logins in the same file under the same
rules (I-082 S8b, [interaction model](../agents/interaction-model.md)).

A preset that needs a key refuses a login without one; any other name needs
`--base-url` and is called as an OpenAI-compatible server, with its key if
one was given and with no `Authorization` header otherwise (I-083 R6: Kilo's
gateway serves its free models with no key; a server that needs one answers
401). A `--base-url` that names only a server (`http://host:1234`) is stored
with `/v1`, where OpenAI-compatible servers serve their API, and `login` says
so (I-083 R7); Anthropic and Gemini URLs are stored as given. `mock` needs no
login.

Before a login is kept, its server is asked for its models (I-105 S3). A key it
refuses (HTTP 401) is not kept, so it replaces no working one, and `login` exits
2 saying so. Any other answer keeps the login, with a note on stderr of what to
look at: a server that did not answer within 10 s, or one that lists no models
there. A server that asks for a key when none was given makes `login` say
`Saved <provider> without a key.`, not "Logged in", and name the command that
asks for the key; `/login` in the TUI says the same (T-516).

The file is `~/.koteli/credentials.json`, version 1, owner-only (mode
0600 on Unix) and replaced atomically; a file of another version or one that
does not parse stops the daemon with the reason rather than being read as
empty. `kotelid` reads it when it starts, so a running daemon is restarted to
use a new login. A profile in `agents.toml` that names a provider but no key
or base URL takes them from the login too, after the provider's environment
variables. Keys are masked in the event journal like any configured key.

### Listing models

`koteli-cli models` (the `model.list` request) lists every model the usable
providers serve as `provider/model`, the daemon's own provider marked `*`
(I-082 S7). A provider is usable when it is the offline `mock`, the daemon's
provider, one you logged in to, or a preset whose key is in the daemon's
environment. The daemon asks each provider's own list at once
(`GET {base}/models` for OpenAI-compatible servers, `/v1/models` for
Anthropic, `/v1beta/models` for Gemini), each within 10 s, and reuses an
answer for 10 minutes unless `--refresh` asks again. A provider that cannot
be asked still lists the models koteli knows for it (the daemon's configured
model, the preset's default) with the reason, which never holds a URL or a
key. Logins are read at each request, so a new login is listed without a
restart. A model whose id names an embedding, speech, image, moderation, or
reranking model (`embed`, `whisper`, `tts`, `dall-e`, `moderation`,
`rerank`, `transcribe`) is left out, since no chat turn runs on it (I-082
F24); `ask --model` still takes any id.

### Choosing a model

A turn names the model that answers as `provider/model`
(`koteli-cli ask --model groq/llama-3.3-70b`, the `model` field of
`chat_agent.start` and `conversation.send`), any model `koteli-cli models`
lists (I-082 S9). The daemon finds the provider's key and endpoint as
`model.list` does, at the turn, so a new login answers without a restart;
the prompt and tools stay the agent's, and any thinking level is passed on.
A provider that is not usable is refused, naming `koteli-cli login`.

The conversation keeps its model, so the next turn of it runs there too.
Naming a model replaces a stored model profile (`model_profile`) and the
other way round. A client's explicit choice is also kept as the default in
`~/.koteli/runtime/model.json` (version 1); a turn in auto mode that names no
model and no model profile runs on it, while a named agent keeps its own
model. An unreadable default is logged and the daemon's model answers.

A coding task the turn delegates runs on the turn's model too, kept on the
task as `model` (I-082 F21): its workers, its split steps, and its retries
call that provider at each attempt, again with the key found then. A
declared risk, tier, escalation, or cost profile that routes the task still
wins. A task whose model no usable provider serves fails its attempt with
that reason instead of running on another model.

A turn that answered on an `agents.toml` profile picked as the model (a
`model_profile`, as the TUI's profile pick sends, with no `model` named)
delegates the same way: the task keeps that profile as `model_profile`
(I-083 R1), and its workers, split steps, and retries run on the profile's
backend and model while their prompt and tools stay the worker's role's. A
declared routing profile still wins, and a named `model` wins over it.

## Validation

Configuration resolution rejects:

- TCP or HTTP port zero;
- identical TCP and HTTP ports;
- zero workers;
- an empty provider selector;
- a zero context window;
- a non-finite temperature;
- `auto_compact_threshold` outside `51..=95`;
- `orchestration.max_depth` outside `2..=5` or
  `orchestration.max_children_per_task` outside `1..=16`;
- `repo_path` in `memory` repository mode.

Repository-relative task targets are validated separately by `TaskService`.
Project mode uses `FilesystemRepository` and the optional `[sandbox]` storage
limits. These limits remain unrelated to process isolation. `[agent_sandbox]`
selects Docker or Podman for profile shell execution; koteli inspects the image
locally and never pulls it implicitly.

## Other executables

`koteli-cli chat` builds a runtime of its own: it converts its flags to
`DaemonConfigOverrides` and calls the same application resolver/bootstrap. No other `koteli-cli` command takes a daemon setting:
they talk to the running daemon or, like `config` and `task cost`, read
local files. The TUI and GUI discover a running daemon and do not parse the
daemon config file as a second source of truth.

## State outside the repository (design)

**Accepted by the user 2026-11-12 (I-016 S1) for slices S2 to S5; S6 is
designed later and needs its own acceptance. S2 to S5 are built: the store,
the web cache, and the endpoint record are out of the repository, `/init`
writes only project settings, and turns receive the project's `AGENTS.md`
([configuration levels](#configuration-levels)); the evidence below is the
state before it, kept as the design record.** The goal: working in a
repository leaves no koteli state in it, and a repository's `.koteli/` holds
only configuration.

### Evidence

What happens today, read from the code and seen on a scratch project and a
scratch home on 2026-11-12:

- **The store sits beside the files.** `FilesystemRepository::try_create`
  (`crates/infrastructure/src/repository/filesystem/mod.rs`) derives its data
  directory as `<base>/.koteli/store`. The daemon's task repository is built
  that way at the project root (`bootstrap_daemon_runtime`,
  `crates/application/src/daemon/bootstrap.rs`), and every daemon chat turn
  builds one at its turn root (`ChatWorkspaceStore::Project` in
  `crates/application/src/daemon/chat.rs`, `turn_workspace` in
  `crates/application/src/chat_tools/mod.rs`), so a turn rooted in a
  subdirectory puts a store in that subdirectory.
- **One turn is enough.** `koteli-cli ask --yes "say hello"` against a
  scratch daemon created `.koteli/store/trees` and `.koteli/store/blobs` in a
  project that never ran `/init`; the turn changed no file. `koteli-cli chat`
  did the same in a second directory. The snapshot a write-permitted turn
  takes stores the content of every file the agent may see.
- **The web cache sits in the store** (`DAEMON_CACHE_DIR` in
  `crates/infrastructure/src/tools/web/cache.rs`).
- **The endpoint record sits in the project** when it has a `.koteli`
  (`apps/kotelid/src/endpoint.rs`); otherwise the one user-wide record is
  the only way to find the daemon, and the newest daemon overwrites it.
- **`/init` writes more than a project can set.**
  `generate_project_config_template`
  (`crates/infrastructure/src/agent_profiles.rs`) writes the daemon's whole
  `koteli.toml` template and an `agents.toml`. The daemon reads neither from
  a project, and the TUI applies one key of the first, `allow_destructive`
  (`ChatCfg` in `apps/tui/src/app/config.rs`).
- **Nothing reads an instruction file.** No code loads `AGENTS.md` or an
  equivalent into a turn.
- **`.koteli/` is ignored by git as a whole**, because it mixes
  configuration with state, so a team cannot share project settings.
- **A home for per-project state already exists.**
  `project_runtime_dir` (`crates/infrastructure/src/execution_store.rs`)
  gives `~/.koteli/runtime/<project-hash>/`, where events, task records,
  checkpoints, undo records, the validation slot, and the graphs live. It is
  used only when `ResolvedDaemonConfig::execution_home` is set, which the
  daemon binary alone does.

What other harnesses do (their documentation, read 2026-11-12):

| Harness | In the repository | What `/init` writes | State |
|---|---|---|---|
| Claude Code | `.claude/settings.json`, `CLAUDE.md`, agents and skills, committed; a personal `settings.local.json` kept out of git | `CLAUDE.md` | `~/.claude/projects/<project>/` and `~/.claude/file-history/`, swept after 30 days |
| opencode | `opencode.json` or `.opencode/`, `AGENTS.md`, committed, merged over the global file | `AGENTS.md` | `~/.local/share/opencode/`; undo snapshots in a separate git object database there |
| Codex CLI | `.codex/config.toml`, read only for a trusted project | not checked | `~/.codex/` |
| Gemini CLI | not checked | not checked | a shadow git repository at `~/.gemini/history/<project_hash>` |
| Aider | `.aider.conf.yml`, `.aiderignore`, and its history and cache files | none | in the repository, with `.aider*` added to `.gitignore` |

Four of the five keep state under the home directory, keyed by project, and
put only shareable configuration in the repository.

### Options

| Option | For | Against |
|---|---|---|
| A. Keep the store in the repository and hide it (an ignore file inside `.koteli/`) | Smallest change | The repository still gains a directory and a copy of its files; configuration and state stay mixed, so `.koteli/` stays uncommittable |
| B. Durable state under `~/.koteli/runtime/<project-hash>/`; commit staging stays in the project while a commit runs | The repository is left alone between commits; uses a directory that already exists; atomic installs keep working | Two places to look after a crash; state does not travel with a copied checkout |
| C. Everything under the home directory, staging included | Nothing ever appears in the repository | A commit installs files by `rename`, which is atomic only within one filesystem; a home on another filesystem needs a copy fallback and a new recovery design |
| D. Chat turns use the working tree directly (`WorkingTreeOnly`), no store | No state at all | Loses the failure-atomic multi-file commit and the recovery of an interrupted one |

### Recommended shape (option B)

- **S2, the store and the web cache.** With a home
  (`execution_home`), a repository rooted at `<root>` keeps blobs, trees,
  snapshots, and `commits.jsonl` in
  `~/.koteli/runtime/<hash of root>/store/`, and the daemon's web cache is
  `~/.koteli/runtime/<project-hash>/web-cache/`. A runtime without a home
  (`koteli-cli chat`, tests) keeps both in a temporary
  directory for the life of the process, as it keeps undo records in memory.
  The staging directory stays at `<root>/.koteli/store/transactions/<id>`:
  it is created when a commit or rollback starts and removed when it ends,
  together with the `.koteli` directories that are then empty. Recovery at
  daemon start reads that directory as before, and takes `commits.jsonl`
  from the new location, then from the old one.
- **S3, the endpoint record.** The daemon writes
  `~/.koteli/runtime/<project-hash>/daemon.json` and no file in the project.
  A client reads the records there and takes those whose project root is its
  start directory or a parent of it, the nearest first. (Built so: the design
  first had the client hash its directories, which would have given the
  client crate a hashing dependency; matching the record's own project root
  needs none and also survives a link in the path.) The project's
  `.koteli/daemon.json` is still read for one release; the user-wide record
  is still written and read, after the project's records.
- **S4, `/init`.** The project template holds only the keys the project
  level applies, and no `agents.toml`.
- **S5, an instruction file.** A daemon turn receives the `AGENTS.md` at the
  project root, at most 32 KiB, as project guidance that grants nothing:
  permissions stay with the profile and the confirmation policy. `/init`
  writes a starting file when the project has none.
- **S6, a committed `.koteli/`, design only.** Once S2 and S3 leave only
  configuration there, the directory can be shared through git. That needs a
  rule for which keys a repository file may set and a trust step, because
  `allow_destructive` skips the confirmation of edits and shell commands and
  must not be accepted from a cloned repository.

### Constraints

- A commit stages new bytes and backs up originals, then installs by
  `rename` (`filesystem/implementation.rs`); staging therefore stays on the
  project's filesystem.
- The project path policy reserves `.koteli/store`
  (`validate_workspace_path`, `crates/core/src/repository.rs`); the staging
  directory keeps that path, so the reservation, the validation copy's
  exclusion, and the recovery code keep holding.
- No new production dependency: `tempfile` is one already.
- Persisted locations change, so each of S2 and S3 reads the old location
  for one release and ships a migration guide
  ([compatibility rules](../../.agents/rules/compatibility.md)).
- koteli never deletes an old `.koteli/store/`: it holds earlier contents of
  project files, and removing it is the user's decision.

### Unknowns

- The store is never cleaned up; after the move it grows under the home
  directory instead of in the repository. A retention rule is not designed.
- The first snapshot of a large repository copies every visible file. Its
  cost is not measured.
- A project directory that is moved or renamed gets a new hash, as its
  events and task records already do.

### Decisions (accepted 2026-11-12)

1. Option B.
2. A runtime without a home uses a temporary directory, not the project.
3. Old stores are left in place and read only for recovery.
4. `/init` gains an instruction file (S5); a committed `.koteli/` waits for
   S6's design.

## Committed project configuration (design)

**Accepted by the user 2026-11-13 with the recommended shape, and built
(I-016 S7); `koteli-cli config show` names each key's source since I-022
S1 ([configuration levels](#configuration-levels)). The evidence below is the
state before it, kept as the design record.** With the
store, the web cache, and the endpoint record out of the project, a
repository's `.koteli/` holds only configuration, so a team could share it
through git. This section designs what that takes.

### Evidence

- **What `.koteli/` can hold now.** `/init` writes `koteli.toml` with one
  key, `allow_destructive`, commented out (S4), and the root `AGENTS.md` and
  `.agentignore` sit beside it, outside `.koteli/`. A commit's staging
  directory `.koteli/store/transactions/<id>` exists only while it runs. A
  `.koteli/store/` or `.koteli/daemon.json` an older koteli left may remain
  ([migration](../migrations/2026-11-state-outside-repository.md)).
- **Who reads a project file.** The daemon never does
  (`load_user_daemon_file`, `crates/application/src/daemon/config.rs`). The
  TUI reads `allow_destructive` (`ChatCfg`, `apps/tui/src/app/config.rs`),
  and `koteli-cli config show` prints the home and project files merged
  (`load_daemon_file`), including keys nothing applies from a project.
- **A personal choice is written into the shared file.** "Allow for this
  directory" in a TUI confirmation calls `persist_allow_destructive`
  (`apps/tui/src/update/chat/confirmation.rs`), which sets
  `allow_destructive = true` in `.koteli/koteli.toml`. Committed, that one
  click would skip the confirmation of edits and shell commands for everyone
  who clones the repository.
- **The repository's own ignore rule.** This repository ignores `.koteli/`
  as a whole (`.gitignore`), which was right while it held state.
- **Other harnesses.** Claude Code commits `.claude/settings.json`, writes
  standing approvals to `.claude/settings.local.json`, adds that file to the
  user's global git excludes, applies a committed file's allow rules only
  after the user trusts the folder, and refuses some keys (such as bypassing
  permissions) from project files altogether. Codex reads a project's
  `.codex/config.toml` only for a project the user trusted, recorded in the
  user's config.

### Options

| Option | For | Against |
|---|---|---|
| A. `.koteli/` stays personal and ignored | Nothing to build | No shared project settings; the shareable files are only `AGENTS.md` and `.agentignore` at the root |
| B. Commit `.koteli/koteli.toml`; a relaxing value (`allow_destructive = true`) counts only from the user level or a personal file; personal choices go to the personal file | Safe without any new prompt; a cloned repository can only tighten | A team cannot share a relaxation, even deliberately |
| C. B, plus a trust step: the committed file's relaxing values apply after the user trusts the folder once, recorded under `~/.koteli` | Teams can share relaxations with consent | A prompt in the TUI, the GUI, and `ask`, and a trust record to keep; more surface |
| D. Trust the whole committed file after one prompt, as Codex does | One rule | Every key, present and future, becomes a consent question |

### Recommended shape (option B)

- **The shared file.** `.koteli/koteli.toml` may be committed. A key that
  only tightens (`allow_destructive = false`) applies from it; one that
  relaxes is ignored from it with a one-time notice naming the file.
- **The personal file.** `.koteli/koteli.local.toml` holds a user's own
  choices for the project and wins over the shared file. "Allow for this
  directory" writes there, not into the shared file.
- **Ignored by itself.** `/init` writes `.koteli/.gitignore` holding
  `koteli.local.toml` and `store/`, so the directory is safe to commit as
  it stands, and koteli never edits the user's global git configuration.
- **`koteli-cli config show`** marks each key with the file it came from and
  says when a project file sets a key nothing applies from a project.
- A trust step (option C) waits for a relaxing key a team asks to share.

### Constraints

- Tightening must stay possible from every level, relaxing never from a
  file a clone brings: this is the security boundary the design protects.
- A project that already committed `.koteli/koteli.toml` with
  `allow_destructive = true` loses that relaxation; the change needs a
  migration note and a notice, not a silent drop.
- The daemon keeps reading only `~/.koteli`; making it read project
  settings is a separate decision.

### Unknowns

- Which other keys a team would want to share, and whether any of them
  relaxes a boundary.
- Whether "allow for this directory" should instead live under
  `~/.koteli/runtime/<project-hash>/`, leaving the project with no personal
  file at all. Settled since: no answer saves anything (T-510).

### Decisions to make

1. Option B, C, A, or D.
2. Whether `/init` writes `.koteli/.gitignore`.
3. Where "allow for this directory" is saved: `.koteli/koteli.local.toml`
   or under `~/.koteli/runtime/<project-hash>/`.

## Related documents

| Document | Relationship |
|---|---|
| [Architecture](architecture.md) | Runtime and daemon ownership |
| [Project Structure](project-structure.md) | Package boundaries |
| [Interaction Model](../agents/interaction-model.md) | TCP, HTTP, and event contracts |
| [0.1.0 Compatibility Migration](../migrations/phase-12-compatibility-release.md) | Consolidated daemon/config/CLI migration |
