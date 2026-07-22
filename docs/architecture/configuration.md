---
title: Configuration
tags: [config, environment, cli, setup]
related: [../architecture/architecture.md, ../architecture/project-structure.md]
glossary: [Configuration, CLI, Environment Variable]
priority: required
reading_order: 7
---

# Configuration

## Design Principle

Configuration follows a **layered override** pattern: defaults → config file → CLI flags. Each layer overrides the previous one. All fields are optional.

```
CLI flags (highest priority)
    ↑
Config file (.kxai/kxai.toml)
    ↑
Built-in defaults
```

No environment variables are read for config values directly. The daemon reads `KXAI_LLM_API_KEY` as an alternative API key source, but all other configuration comes from defaults + file + CLI.

## Config File (.kxai/kxai.toml)

Located at project root in `.kxai/`. A commented-out template is auto-generated on first daemon start. The file is optional — all settings have defaults.

```toml
# LLM provider: mock, openai, anthropic, gemini, deepseek, groq,
#   lm-studio, ollama, openrouter, z-ai, 302-ai, opencode-proxy, opencode-zen
# llm_provider = "mock"

# API key — can also be set via {PROVIDER}_API_KEY or KXAI_LLM_API_KEY env var.
# llm_api_key = "sk-..."

# Model name (required except deepseek-chat, OpenRouter auto, and Zen big-pickle)
# llm_model = "claude-sonnet-4-20250514"

# Base URL override (provider-dependent default)
# llm_base_url = "https://api.anthropic.com"

# Optional temperature (omitted unless configured)
# llm_temperature = 0.7

# TCP port (default 42137)
# port = 42137

# Worker threads (default 5)
# workers = 5

# HTTP dashboard port (default 42138)
# http_port = 42138

# Repository path (default: in-memory mock)
# repo_path = "."

# Sandbox limits
# [sandbox]
# max_blob_size = 1_048_576
```

All fields are `Option<T>` in the `DaemonConfig` struct — any subset of settings can be present.

## Configuration Struct

```rust
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DaemonConfig {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<SandboxConfig>,
}
```

Config loading is lazy — `DaemonConfig::load(project_root)` reads `.kxai/kxai.toml` if it exists and parses it with `toml::from_str`. Parse errors produce a warning and fall back to defaults.

## CLI Flags

### Daemon (`kxaid`)

```
Usage: kxaid [OPTIONS]

Options:
      --port <PORT>                  TCP port [default: 42137]
      --workers <WORKERS>            Worker threads [default: 5]
      --repo-path <REPO_PATH>        Repository path (default: in-memory mock)
      --llm-provider <LLM_PROVIDER>  LLM provider: mock, openai, anthropic,
                                     gemini, deepseek, groq, lm-studio, ollama,
                                     openrouter, z-ai, 302-ai,
                                     opencode-proxy, opencode-zen
      --llm-api-key <LLM_API_KEY>    LLM API key (env: KXAI_LLM_API_KEY)
      --llm-model <LLM_MODEL>        Model name override
      --llm-base-url <LLM_BASE_URL>  Base URL override
      --llm-temperature <LLM_TEMPERATURE>  Temperature [default: 0.7]
      --http-port <HTTP_PORT>        HTTP dashboard port [default: 42138]
  -h, --help                         Print help
  -V, --version                      Print version
```

### CLI (`kxai`)

```
Usage: kxai <COMMAND>

Commands:
  task    Manage tasks (create, list, status, cancel, retry)
  agent   Manage agents (list, inspect, kill)
  chat    Interactive chat with conversational agent
  start   Run runtime in daemon mode
  status  Show system status
  trace   Show trace for a task
  log     Show log for a task
  metrics Show metrics
  config  Manage configuration (show, validate)
  help    Print this message or the help of the given subcommand
```

### TUI (`kxai-tui`)

No CLI flags. Connects to a running daemon via auto-discovered port.

### Task Create Options (`kxai task create`)

```
Usage: kxai task create <DESCRIPTION> [OPTIONS]

Options:
  -t, --targets <TARGETS>      Repository-relative target file paths
      --kind <KIND>            Task kind: implement, fix, refactor, review, test
                                 [default: implement]
      --workers <WORKERS>      Worker thread count
      --retry-limit <RETRY_LIMIT>  [default: 3]
      --timeout <TIMEOUT>      Timeout in seconds
      --llm-provider <PROVIDER>
      --llm-api-key <KEY>      env: KXAI_LLM_API_KEY
      --llm-model <MODEL>
      --llm-base-url <URL>
      --llm-temperature <TEMP>
      --repo-path <PATH>
      --connect                Connect to running daemon (instead of self-contained)
  -h, --help                   Print help
```

## API Key Resolution

API keys are resolved in this priority order:

1. `--llm-api-key` CLI flag
2. `llm_api_key` config file setting
3. `{PROVIDER}_API_KEY` environment variable (e.g., `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`)
4. `KXAI_LLM_API_KEY` environment variable (fallback)
5. Provider-specific default (may be empty)

## Sandbox Limits

When a `repo_path` is configured, the daemon creates a `FilesystemRepository` with an optional `SandboxConfig`:

```toml
[sandbox]
max_blob_size = 1_048_576  # Max blob size in bytes (optional, no limit when absent)
```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The system being configured |
| [Project Structure](../architecture/project-structure.md) | How config files relate to crate layout |
| [Glossary](glossary.md) | Configuration-related terminology |
