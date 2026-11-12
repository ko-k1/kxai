---
title: Configuration
tags: [config, environment, cli, setup]
related: [../architecture/architecture.md, ../architecture/project-structure.md]
glossary: [Configuration, CLI, Environment Variable]
priority: required
reading_order: 7
---

# Configuration

Status: **Current** as of 2026-11-12.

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

Where both levels do apply — the TUI's chat settings — `koteli.toml` merges by
top-level key: a key the project sets wins, a key it omits keeps the user's
value, and a project states only its differences. A table such as
`[agent_sandbox]` is replaced whole rather than merged field by field, so a
sandbox is never half one level's and half the other's.

Configuration layers; runtime state does not. `store/` and `daemon.json` stay
in the project's `.koteli`, because they describe that checkout; the daemon's
web cache sits in that store too ([web tools](../core/web-tools.md#cache)).
The TUI's own state — `tui.toml`, the theme, and sessions — belongs to the
user and lives in `~/.koteli`, which is why chatting in a directory with no
daemon never creates a project `.koteli`. What `kotelid` keeps between runs
for a project (events, task records, execution snapshots, checkpoints, undo
records, the validation slot, the code and agent graphs, the usage log)
lives under
`~/.koteli/runtime/<project-hash>/`
([local state](../operations/self-contained.md#local-state)).

Clap's displayed defaults are not treated as explicit overrides, so a file
value still wins when the user did not type the corresponding option.

The project root is the directory in which `kotelid` is started; it fixes the
repository the daemon serves and nothing else. The loader creates the user's
`~/.koteli/` template files when absent, loads `~/.koteli/.env`, reads
`~/.koteli/koteli.toml`, resolves credentials, validates the complete
configuration, and returns an immutable `ResolvedDaemonConfig`.

Starting a daemon in a directory never creates a `.koteli` in it. The template
files, the store, and the project `daemon.json` appear only once the project
has a `.koteli` of its own — written by the TUI's `/init` — or once real
state has to be stored. State is stored early: the first chat turn in a
directory that may write files, through `kotelid` or `koteli-cli chat`,
writes its snapshot to `.koteli/store/`, even when it changes no file. A repository can
therefore hold a `.koteli` with a store and no configuration; only `/init`
adds configuration. The daemon never writes templates into a project, not
even one that already has a `.koteli`; `/init` is the only thing that does,
and it writes the same files the user level gets. A daemon in a project without one is
still discoverable through `~/.koteli/daemon.json`, which carries its project
root.

Project-root discovery walks up from the working directory and stops at the
home directory: `~/.koteli` is the user level, so it is never a project root.

## Defaults

| Setting | Default |
|---|---|
| `port` | `42137` |
| `http_port` | `42138` |
| `workers` | `5` |
| `llm_provider` | `mock` (deterministic offline backend) |
| `repository_mode` | `project` |
| `repo_path` | `.` (resolved against the daemon project root) |
| `auto_compact` | `true` |
| `auto_compact_threshold` | `80` |
| model/base URL/temperature/context window | provider default or unset |

No provider, credential, config file, network service, or environment variable
is required to start the default daemon. The current project is opened as the
repository.

## Configuration files

### `koteli.toml`

Every field is optional:

```toml
# llm_provider = "mock"
# llm_api_key = "sk-..."
# llm_model = "provider-model"
# llm_base_url = "https://provider.example/v1"
# llm_temperature = 0.7
# context_window = 200000

auto_compact = true
auto_compact_threshold = 80

# port = 42137
# http_port = 42138
# workers = 5

# "project" (default) or explicit volatile "memory"
# repository_mode = "project"
# repo_path = "."

# [sandbox]
# max_blob_size = 1_048_576

# Required only by profiles with bash = true. The image must exist locally.
# [agent_shell]
# mode = "transactional_host" # default; disabled or oci are also available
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

# How far implementers may hand files to sub-agents with spawn_subtask.
# [orchestration]
# max_depth = 3               # tasks in one chain, 2..=5
# max_children_per_task = 4   # sub-agents per implementer attempt, 1..=16

# How delegated changes are built and tested.
# [validation]
# cache = true                # keep a warm build directory per project
# cold_timeout_secs = 900     # limit per check for that directory's first build
# idle_slot_days = 14         # delete slots unused this long at start; 0 keeps them

# How long the durable event journal keeps events.
# [events]
# max_age_days = 7            # delete event segments older than this
# max_bytes = 268435456       # past this per project (256 MiB), delete the oldest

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
llm_provider, llm_api_key, llm_model, llm_base_url,
llm_temperature, context_window, auto_compact, auto_compact_threshold,
sandbox, agent_shell, agent_sandbox, image, command_tool, orchestration,
allow_destructive, validation, events, prices
```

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

`[orchestration]` bounds sub-agents (Roadmap 4.1). `max_depth` (default 3,
`2..=5`) is the most tasks one chain of parents and children may hold,
counting the task a chat delegated; a coordinator's steps already sit at
depth 2, so 2 keeps them and stops implementers from spawning under one.
`max_children_per_task` (default 4, `1..=16`) is the most sub-agents one
implementer's attempt may start with `spawn_subtask`; a coordinator's plan
steps are not counted. The runtime refuses a child past either limit.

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
never get a slot.

`[events]` sets how long the durable event journal keeps events under
`~/.koteli/runtime/<project-hash>/events/`: segments older than
`max_age_days` (default 7) or past `max_bytes` per project (default 256 MiB),
oldest first, are deleted when the daemon starts and when it begins a new
segment. Both must be greater than zero
([event system](../core/event-system.md#durable-journal)).

`[prices]` costs each task attempt's recorded model usage in `task status`
and `get_task`. Each `[prices.models."<model>"]` table is keyed by the model
name `task status` shows and needs `input` and `output` (USD per million
tokens, finite, at least zero); `cached_input` and `cache_write` default to
`input`, and reasoning tokens cost `output`. Costs are worked out when a task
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
permissions. Profile resolution and backend health are application-owned.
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
[smart compaction](smart-compaction.md), and `reviewer` runs the independent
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
```

`mouse.mode = "scroll"` keeps the wheel and clicks but drags select nothing;
`"off"` releases the mouse so the terminal's own selection works.
`copy.clipboard = "native"` uses only the platform's clipboard tools and tmux,
`"osc52"` only the terminal. The status bar is one row, with the directory
and git branch at the left and the context meter at the right;
`ui.developer_mode = true` adds a row below it with the daemon connection,
task counts, and the current view's key hints, on every screen. Each table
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

The TCP and HTTP listeners are both always started on `127.0.0.1`. The
`--http-port` option changes the always-on HTTP/REST/SSE listener; it is not an
enable switch. `--repository-mode` takes `project` (the default) or `memory`,
as the `repository_mode` key does.

`--daemonize` starts the daemon in the background with the same options: it
detaches from the terminal, appends its output to `~/.koteli/kotelid.log`, and
the command returns once the daemon answers `GET /healthz`, printing its pid,
ports, log, and how to stop it. A daemon stops gracefully on Ctrl+C, and on
Unix also on `SIGTERM` (`kill <pid>`), removing its endpoint and token files;
each shutdown step has a deadline. The running daemon's pid is recorded in
`daemon.json` (`pid`), which serves as its PID file.

## Credential resolution

For the selected provider, credentials are resolved in this order:

1. explicit `--llm-api-key`;
2. `llm_api_key` in `~/.koteli/koteli.toml`;
3. provider-specific environment names such as `ANTHROPIC_API_KEY`;
4. `KOTELI_LLM_API_KEY`.

Empty values are ignored. `mock` needs no key. If a configured real provider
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

`koteli-cli chat` and `koteli-cli start` build a runtime of their own: they
convert their flags to `DaemonConfigOverrides` and call the same application
resolver/bootstrap. No other `koteli-cli` command takes a daemon setting:
they talk to the running daemon or, like `config` and `task cost`, read
local files. The TUI and GUI discover a running daemon and do not parse the
daemon config file as a second source of truth.

## Related documents

| Document | Relationship |
|---|---|
| [Architecture](architecture.md) | Runtime and daemon ownership |
| [Project Structure](project-structure.md) | Package boundaries |
| [Interaction Model](../agents/interaction-model.md) | TCP, HTTP, and event contracts |
| [0.1.0 Compatibility Migration](../migrations/phase-12-compatibility-release.md) | Consolidated daemon/config/CLI migration |
