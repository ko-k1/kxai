use std::collections::HashMap;
use std::path::Path;

use kxai_core::agent::AgentProfile;
use kxai_shared::task::ToolPermissions;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct RawAgentEntry {
    provider: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    base_url: Option<String>,
    temperature: Option<f64>,
    prompt: Option<RawPrompt>,
    tools: Option<RawToolPermissions>,
}

#[derive(Debug, Deserialize)]
struct RawPrompt {
    file: Option<String>,
    inline: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawToolPermissions {
    write: Option<bool>,
    read: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawAgentConfig {
    #[serde(default)]
    default: Option<RawDefaultSection>,
    agent: Option<HashMap<String, RawAgentEntry>>,
}

#[derive(Debug, Deserialize)]
struct RawDefaultSection {
    provider: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    base_url: Option<String>,
    temperature: Option<f64>,
}

fn resolve_env_var(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("$env:") {
        std::env::var(rest).unwrap_or_else(|_| {
            tracing::warn!("resolve_env_var: environment variable '{rest}' not set");
            String::new()
        })
    } else {
        s.to_string()
    }
}

fn resolve_prompt(raw: Option<&RawPrompt>, prompts_dir: &Path, name: &str) -> String {
    match raw {
        Some(RawPrompt { file: Some(path), .. }) => {
            let full_path = prompts_dir.join(path);
            match std::fs::read_to_string(&full_path) {
                Ok(content) => content,
                Err(e) => {
                    tracing::warn!(
                        "agent profile '{name}': failed to read prompt file '{}': {e}",
                        full_path.display()
                    );
                    format!("You are an AI assistant specialized in {name} tasks.")
                }
            }
        }
        Some(RawPrompt { inline: Some(text), .. }) => text.clone(),
        _ => format!("You are an AI assistant specialized in {name} tasks."),
    }
}

pub fn load_agent_profiles(project_root: &Path) -> HashMap<String, AgentProfile> {
    let config_path = project_root.join(".kxai/agents.toml");
    let prompts_dir = project_root.join(".kxai/prompts/agents");

    let contents = match std::fs::read_to_string(&config_path) {
        Ok(c) => c,
        Err(_) => return HashMap::new(),
    };

    let raw: RawAgentConfig = match toml::from_str(&contents) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("failed to parse .kxai/agents.toml: {e}");
            return HashMap::new();
        }
    };

    let default_provider = raw
        .default
        .as_ref()
        .and_then(|d| d.provider.as_deref())
        .unwrap_or("mock");
    let default_model = raw
        .default
        .as_ref()
        .and_then(|d| d.model.as_deref())
        .unwrap_or("local-model");
    let default_api_key = raw.default.as_ref().and_then(|d| d.api_key.as_deref());
    let default_base_url = raw.default.as_ref().and_then(|d| d.base_url.as_deref());
    let default_temperature = raw
        .default
        .as_ref()
        .and_then(|d| d.temperature)
        .unwrap_or(0.7);

    let agents = match &raw.agent {
        Some(a) => a,
        None => return HashMap::new(),
    };

    let mut profiles = HashMap::new();

    for (name, entry) in agents {
        let provider = entry
            .provider
            .as_deref()
            .unwrap_or(default_provider)
            .to_string();
        let model = entry
            .model
            .as_deref()
            .unwrap_or(default_model)
            .to_string();
        let api_key = match &entry.api_key {
            Some(key) => resolve_env_var(key),
            None => default_api_key.map(resolve_env_var).unwrap_or_default(),
        };
        let base_url = entry
            .base_url
            .as_deref()
            .or(default_base_url)
            .map(|s| s.to_string());
        let temperature = entry.temperature.unwrap_or(default_temperature);
        let prompt = resolve_prompt(entry.prompt.as_ref(), &prompts_dir, name);
        let tool_permissions = ToolPermissions {
            write: entry
                .tools
                .as_ref()
                .and_then(|t| t.write)
                .unwrap_or(true),
            read: entry
                .tools
                .as_ref()
                .and_then(|t| t.read)
                .unwrap_or(true),
        };

        profiles.insert(
            name.clone(),
            AgentProfile {
                name: name.clone(),
                provider,
                model,
                api_key,
                base_url,
                temperature,
                prompt,
                tool_permissions,
            },
        );
    }

    profiles
}

/// Generate commented-out template files in .kxai/ (kxai.toml + agents.toml + prompts dir).
/// Each file is independently checked and only written if missing.
/// Safe to call on every startup.
pub fn generate_config_template(project_root: &std::path::Path) {
    let kxai_dir = project_root.join(".kxai");
    if let Err(e) = std::fs::create_dir_all(&kxai_dir) {
        tracing::error!("failed to create .kxai directory: {e}");
        return;
    }

    let template_path = kxai_dir.join("kxai.toml");
    if !template_path.exists() {
        let contents = r#"# LLM provider: mock, openai, anthropic, gemini, deepseek, groq,
#   lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy, opencode-zen
# llm_provider = "mock"

# API key — can also be set via {PROVIDER}_API_KEY or KXAI_LLM_API_KEY.
# Note: newer LM Studio versions require an API token (set in LM Studio settings).
# llm_api_key = "sk-..."

# Model name override (provider-dependent default)
# llm_model = "claude-sonnet-4-20250514"

# Base URL override (provider-dependent default)
# llm_base_url = "https://api.anthropic.com"

# Temperature (0.0–1.0, default 0.7)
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
"#;
        match std::fs::write(&template_path, contents) {
            Ok(_) => tracing::info!(
                "config template written to {} — edit to customize",
                template_path.display()
            ),
            Err(e) => tracing::error!("failed to write config template: {e}"),
        }
    }

    let agents_path = kxai_dir.join("agents.toml");
    if !agents_path.exists() {
        let agents_contents = r#"# Agent profiles for kxai worker agents.
# Each profile defines an LLM backend, system prompt, and tool permissions.
# Profiles inherit missing fields from [default].
# If absent, the single-backend from kxai.toml is used (backward compatible).

[default]
provider = "anthropic"
model = "claude-sonnet-4-20250514"
temperature = 0.7

[agent.build]
api-key = "$env:ANTHROPIC_API_KEY"
description = "Primary coding agent for development work"
prompt = { file = "prompts/agents/build.md" }
tools = { write = true, read = true }

[agent.planner]
api-key = "$env:OPENAI_API_KEY"
provider = "openai"
model = "gpt-5-5-turbo"
description = "Expert planning specialist"
prompt = { file = "prompts/agents/planner.md" }
tools = { write = false, read = true }

[agent.architect]
api-key = "$env:LMSTUDIO_API_KEY"
provider = "lm-studio"
model = "qwen-3-6-35b"
description = "Software architecture specialist"
prompt = { file = "prompts/agents/architect.md" }
tools = { write = false, read = true }

[agent.code-reviewer]
api-key = "$env:OPENCODEZEN_API_KEY"
provider = "opencode-zen"
model = "big-pickle"
description = "Code review specialist"
prompt = { file = "prompts/agents/code-reviewer.md" }
tools = { write = false, read = true }

[agent.security-reviewer]
api-key = "$env:GEMINI_API_KEY"
provider = "gemini"
model = "gemma-4-5-pro"
description = "Security vulnerability detection"
prompt = { file = "prompts/agents/security-reviewer.md" }
tools = { write = false, read = true }

[agent.debugger]
api-key = "$env:ZAI_API_KEY"
provider = "z-ai"
model = "glm-model-4-5"
description = "Debugging specialist"
prompt = { file = "prompts/agents/debugger.md" }
tools = { write = false, read = true }
"#;
        match std::fs::write(&agents_path, agents_contents) {
            Ok(_) => tracing::info!(
                "agent profiles template written to {} — edit to customize",
                agents_path.display()
            ),
            Err(e) => tracing::error!("failed to write agent profiles template: {e}"),
        }
    }

    let prompts_dir = kxai_dir.join("prompts").join("agents");
    if !prompts_dir.exists() {
        if let Err(e) = std::fs::create_dir_all(&prompts_dir) {
            tracing::error!("failed to create prompts directory: {e}");
        }
    }
}
