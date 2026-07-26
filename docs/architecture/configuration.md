---
title: Configuration
tags: [config, environment, cli, setup]
related: [../architecture/architecture.md, ../architecture/project-structure.md]
glossary: [Configuration, CLI, Environment Variable]
priority: required
reading_order: 7
---

# Configuration

Status: **Current** as of 2026-07-26.

## Resolution and ownership

Daemon configuration is resolved once by
`kxai_application::daemon::load_daemon_config`. The executable owns only Clap
argument parsing.

```text
explicit CLI options (highest priority)
             |
strict .kxai/kxai.toml
             |
built-in defaults
```

Clap's displayed defaults are not treated as explicit overrides, so a file
value still wins when the user did not type the corresponding option.

The project root is the directory in which `kxaid` is started. The loader
creates the `.kxai/` template files when absent, loads `.kxai/.env` when
present, parses `.kxai/kxai.toml`, resolves credentials, validates the complete
configuration, and returns an immutable `ResolvedDaemonConfig`.

## Defaults

| Setting | Default |
|---|---|
| `port` | `42137` |
| `http_port` | `42138` |
| `workers` | `5` |
| `llm_provider` | `mock` (deterministic offline backend) |
| `repo_path` | absent (volatile in-memory repository) |
| `auto_compact` | `true` |
| `auto_compact_threshold` | `80` |
| model/base URL/temperature/context window | provider default or unset |

No provider, credential, config file, repository directory, network service,
or environment variable is required to start the default daemon.

## Project files

### `.kxai/kxai.toml`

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

# Omit for the in-memory repository.
# repo_path = "."

# [sandbox]
# max_blob_size = 1_048_576
```

The accepted top-level fields are exactly:

```text
port, http_port, workers, repo_path,
llm_provider, llm_api_key, llm_model, llm_base_url,
llm_temperature, context_window,
auto_compact, auto_compact_threshold, sandbox
```

Unknown fields and malformed TOML are startup errors. The daemon no longer
logs a warning and silently falls back to defaults, because that can run with a
different repository, provider, or listener than the operator requested.

### `.kxai/.env`

This optional file is loaded before credential resolution. A malformed file is
a startup error. It is intended for provider credentials, for example:

```dotenv
ANTHROPIC_API_KEY=...
```

Do not commit `.kxai/.env`. Configuration debug output redacts API-key values,
and daemon status/profile/event DTOs have no credential fields.

### `.kxai/agents.toml` and prompts

Agent profiles may select a provider/model, context window, prompt, and tool
permissions. Profile resolution and backend health are application-owned.
Private profile credentials and prompt text are not returned by daemon status
or profile RPCs.

## Daemon CLI

```text
Usage: kxaid [OPTIONS]

      --port <PORT>
      --workers <WORKERS>
      --repo-path <REPO_PATH>
      --llm-provider <LLM_PROVIDER>
      --llm-api-key <LLM_API_KEY>
      --llm-model <LLM_MODEL>
      --llm-base-url <LLM_BASE_URL>
      --llm-temperature <TEMPERATURE>
      --context-window <TOKENS>
      --http-port <HTTP_PORT>
```

The TCP and HTTP listeners are both always started on `127.0.0.1`. The
`--http-port` option changes the always-on HTTP/REST/SSE listener; it is not an
enable switch.

## Credential resolution

For the selected provider, credentials are resolved in this order:

1. explicit `--llm-api-key`;
2. `llm_api_key` in `.kxai/kxai.toml`;
3. provider-specific environment names such as `ANTHROPIC_API_KEY`;
4. `KXAI_LLM_API_KEY`.

Empty values are ignored. `mock` needs no key. If a configured real provider
is missing a key or has invalid startup settings, the daemon remains available
for status and reports a typed provider readiness error; provider-backed work
fails explicitly rather than silently using another backend.

## Validation

Configuration resolution rejects:

- TCP or HTTP port zero;
- identical TCP and HTTP ports;
- zero workers;
- an empty provider selector;
- a zero context window;
- a non-finite temperature;
- `auto_compact_threshold` outside `51..=95`.

Repository-relative task targets are validated separately by `TaskService`.
When `repo_path` is configured, `FilesystemRepository` uses the optional
`[sandbox]` storage limits. These storage limits are not an OS process or
network sandbox.

## Other executables

The CLI converts command-specific self-contained flags to
`DaemonConfigOverrides` and calls the same application resolver/bootstrap.
Connected task commands do not reinterpret daemon startup configuration:
combining `--connect` with local worker/repository/provider overrides is an
explicit unsupported error. The TUI and GUI discover a running daemon and do
not parse the daemon config file as a second source of truth.

## Related documents

| Document | Relationship |
|---|---|
| [Architecture](architecture.md) | Runtime and daemon ownership |
| [Project Structure](project-structure.md) | Package boundaries |
| [Interaction Model](../agents/interaction-model.md) | TCP, HTTP, and event contracts |
| [Phase 7 Migration](../migrations/phase-7-daemon-application.md) | Breaking daemon/config changes |
| [Phase 9 CLI Migration](../migrations/phase-9-cli-adapters.md) | Shared CLI bootstrap and connected-mode behavior |
