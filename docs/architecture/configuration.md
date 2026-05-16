---
title: Configuration
tags: [config, environment, cli, setup, deployment]
related: [../architecture/architecture.md, ../architecture/project-structure.md, ../core/security-model.md]
glossary: [Configuration, CLI, Environment Variable, Config Validation]
priority: required
reading_order: 7
---

# Configuration

## Design Principle

Configuration follows a **layered override** pattern: defaults → config file → environment variables → CLI flags. Each layer overrides the previous one. All configuration is validated at startup.

```
CLI flags (highest priority)
    ↑
Environment variables
    ↑
Config file (kxai.toml)
    ↑
Built-in defaults
```

## Config File (kxai.toml)

The primary configuration surface. Located at project root or specified via `--config`.

```toml
[system]
name = "kxai-cluster"
data_dir = "./data"              # SQLite databases, logs, cache
log_level = "info"               # trace, debug, info, warn, error
max_concurrent_workers = 5       # Global worker limit
token_budget_per_minute = 50000  # Global token rate limit

[scheduler]
default_priority = 100
max_queue_depth = 1000
deadlock_check_interval_ms = 1000
stale_task_timeout_s = 300

[agent]
default_model_tier = "balanced"  # fast, balanced, powerful
max_retries = 3
max_suspension_duration_s = 300
heartbeat_interval_ms = 5000
agent_timeout_s = 120

[llm]
provider = "openai"              # mock, openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy
api_key = "${OPENAI_API_KEY}"    # env var reference
default_model = "gpt-4o"
fallback_model = "gpt-4o-mini"

[llm.models.fast]
provider = "openai"
model = "gpt-4o-mini"
max_tokens = 2000
timeout_s = 30
cost_per_1k_input = 0.00015
cost_per_1k_output = 0.0006

[llm.models.balanced]
provider = "openai"
model = "gpt-4o"
max_tokens = 4000
timeout_s = 60
cost_per_1k_input = 0.0025
cost_per_1k_output = 0.01

[llm.models.powerful]
provider = "anthropic"
model = "claude-opus-4"
max_tokens = 8000
timeout_s = 120
cost_per_1k_input = 0.015
cost_per_1k_output = 0.075

[storage]
backend = "sqlite"               # sqlite, postgres

[storage.sqlite]
path = "./data/kxai.db"
journal_mode = "wal"             # WAL mode for concurrent access

[storage.postgres]
url = "${DATABASE_URL}"
max_connections = 20
pool_timeout_s = 30

[queue]
backend = "memory"               # memory, nats, redis

[queue.nats]
url = "nats://localhost:4222"
consumer_group = "kxai-workers"

[queue.redis]
url = "redis://localhost:6379"
stream_key = "kxai:tasks"

[semantic]
enabled = true
index_path = "./data/index"
languages = ["rust", "typescript", "python"]
rebuild_on_start = false

[sandbox]
mode = "tempdir"                 # tempdir, worktree, container
keep_on_failure = false          # preserve sandbox dir for debugging

[security]
deny_by_default = true
require_human_approval = [       # Task kinds needing human sign-off
    "architecture_change",
    "api_breaking_change",
    "security_sensitive",
    "dependency_major_update",
]
max_file_deletions_per_task = 10
allowed_commands = [
    "cargo *",
    "npm *",
    "pytest *",
]

[observability]
tracing_enabled = true
metrics_export_interval_s = 60
log_events = true
log_reasoning = true
trace_retention_days = 30

[interaction]
cli_prompt_format = "detailed"   # detailed, compact, json
enable_discord_bot = false
discord_token = "${DISCORD_TOKEN}"
enable_api_server = true
api_bind_address = "127.0.0.1:8080"
```

## Environment Variables

| Variable | Overrides | Example |
|----------|-----------|---------|
| `KXAI_CONFIG` | Config file path | `KXAI_CONFIG=/etc/kxai/config.toml` |
| `KXAI_DATA_DIR` | `system.data_dir` | `KXAI_DATA_DIR=./production-data` |
| `KXAI_LOG_LEVEL` | `system.log_level` | `KXAI_LOG_LEVEL=debug` |
| `KXAI_MAX_WORKERS` | `system.max_concurrent_workers` | `KXAI_MAX_WORKERS=10` |
| `KXAI_LLM_PROVIDER` | `llm.provider` | `KXAI_LLM_PROVIDER=anthropic` |
| `KXAI_DEFAULT_MODEL` | `llm.default_model` | `KXAI_DEFAULT_MODEL=claude-sonnet-4` |
| `KXAI_TOKEN_BUDGET` | `system.token_budget_per_minute` | `KXAI_TOKEN_BUDGET=100000` |
| `KXAI_SANDBOX_MODE` | `sandbox.mode` | `KXAI_SANDBOX_MODE=container` |
| `OPENAI_API_KEY` | Used by OpenAI adapter | |
| `ANTHROPIC_API_KEY` | Used by Anthropic adapter | |
| `GEMINI_API_KEY` | Used by Gemini adapter | |
| `DEEPSEEK_API_KEY` | Used by DeepSeek adapter | |
| `GROQ_API_KEY` | Used by Groq adapter | |
| `OPENROUTER_API_KEY` | Used by OpenRouter adapter | |
| `ZAI_API_KEY` | Used by z.ai adapter | |
| `THREE02_AI_API_KEY` | Used by 302.ai adapter | |
| `OPENCODE_API_KEY` | Used by Opencode adapter | |
| `OPENCODE_PROXY_API_KEY` | Used by Opencode-proxy adapter | |
| `KXAI_LLM_API_KEY` | Fallback for any provider when provider-specific key is unset | |
| `DATABASE_URL` | `storage.postgres.url` | |
| `DISCORD_TOKEN` | `interaction.discord_token` | |

### Build-time Environment Variables

| Variable | Purpose | Example |
|----------|---------|----------|
| `KXAI_LIB_SEARCH_PATH` | Native library search path used by the workspace build script for linker search | `/opt/kxai/lib` |

`KXAI_LIB_SEARCH_PATH` must point to a valid directory containing native libraries required by the linker. The workspace build script checks this value at build time and fails fast if it is missing or empty.

## CLI Flags

```
kxai [OPTIONS] [COMMAND]

Commands:
  start         Start the coordinator daemon
  task          Create, list, or manage tasks
  agent         Inspect or manage agents
  status        Show system status
  config        View or validate configuration
  metrics       Show system metrics

Global Options:
  -c, --config <FILE>          Config file path
      --data-dir <DIR>         Data directory
  -v, --verbose...             Increase log verbosity
  -q, --quiet...               Decrease log verbosity
      --log-format <FORMAT>    Output format (text, json)

Start Command Options:
      --port <PORT>                API server port [default: 8080]
      --workers <N>                Max concurrent workers
      --sandbox <MODE>             Sandbox mode
      --llm-provider <PROVIDER>    LLM provider [default: mock] (mock, openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy)
      --llm-api-key <KEY>          LLM API key (overrides {PROVIDER}_API_KEY / KXAI_LLM_API_KEY env)
      --llm-model <MODEL>          Model name [default: mock-model]
      --llm-base-url <URL>         Base URL for OpenAI-compatible providers
      --llm-temperature <TEMP>     Temperature for generation [default: 0.7]

Task Command Options:
  create --kind <KIND> --scope <SCOPE> --description <DESC>
  list [--status <STATUS>] [--limit <N>]
  status <TASK_ID>
  cancel <TASK_ID>
  retry <TASK_ID>
```

## Validation

At startup, the system validates all configuration:

```rust
#[derive(Deserialize)]
struct Config {
    system: SystemConfig,
    scheduler: SchedulerConfig,
    agent: AgentConfig,
    llm: LLMConfig,
    storage: StorageConfig,
    queue: QueueConfig,
    semantic: SemanticConfig,
    sandbox: SandboxConfig,
    security: SecurityConfig,
    observability: ObservabilityConfig,
    interaction: InteractionConfig,
}
```

Validation rules:
- All file paths must be writable (data_dir, index_path)
- LLM provider must have corresponding API key
- If storage=postgres, DATABASE_URL must be set
- Queue backend must be valid (memory, nats, redis)
- Sandbox mode must be supported on this platform
- Token budgets must be positive integers
- Worker limits must be between 1 and 1000
- Model configs must have unique provider+model combinations

Validation errors are reported as a batch (not fail-fast) so all config issues are visible at once.

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The system being configured |
| [Project Structure](../architecture/project-structure.md) | How config files relate to crate layout |
| [Security Model](../core/security-model.md) | Security configuration (capabilities, sandbox) |
| [Glossary](glossary.md) | Configuration-related terminology |
