use std::fmt::Display;

use std::collections::BTreeMap;

use koteli_application::daemon::{ConfigLevel, DaemonFileConfig, LayeredDaemonFile};
use serde::Serialize;

use crate::output::format;

/// One row of the `config show` surface.
///
/// WHY: the text table and the JSON document enumerated the same
/// `DaemonFileConfig` fields twice and drifted; one ordered field list drives
/// both. `display` is `None` when the setting is unset (row hidden in text),
/// while `json` always carries a value (`Null` when unset) so the JSON
/// document keeps its stable shape.
struct ConfigField {
    key: &'static str,
    display: Option<String>,
    json: serde_json::Value,
}

fn absent(key: &'static str) -> ConfigField {
    ConfigField {
        key,
        display: None,
        json: serde_json::Value::Null,
    }
}

fn push<T>(fields: &mut Vec<ConfigField>, key: &'static str, value: Option<T>)
where
    T: Display + Serialize,
{
    fields.push(match value {
        Some(value) => ConfigField {
            key,
            display: Some(value.to_string()),
            json: serde_json::json!(value),
        },
        None => absent(key),
    });
}

fn push_mapped<T>(
    fields: &mut Vec<ConfigField>,
    key: &'static str,
    value: Option<T>,
    render: impl FnOnce(T) -> (String, serde_json::Value),
) {
    fields.push(match value {
        Some(value) => {
            let (display, json) = render(value);
            ConfigField {
                key,
                display: Some(display),
                json,
            }
        }
        None => absent(key),
    });
}

fn lowercase_debug<T: std::fmt::Debug>(value: T) -> (String, serde_json::Value) {
    let display = format!("{value:?}").to_lowercase();
    (display.clone(), serde_json::json!(display))
}

fn debug_string<T: std::fmt::Debug>(value: T) -> (String, serde_json::Value) {
    let display = format!("{value:?}");
    (display.clone(), serde_json::json!(display))
}

fn config_fields(config: &DaemonFileConfig) -> Vec<ConfigField> {
    let mut fields = Vec::with_capacity(16);
    push(&mut fields, "port", config.port);
    push(&mut fields, "workers", config.workers);
    push(&mut fields, "llm_provider", config.llm_provider.as_deref());
    // WHY: the API key never leaves this module unredacted.
    push_mapped(
        &mut fields,
        "llm_api_key",
        config.llm_api_key.as_ref(),
        |_| ("<redacted>".to_owned(), serde_json::json!("<redacted>")),
    );
    push(&mut fields, "llm_model", config.llm_model.as_deref());
    push(&mut fields, "llm_base_url", config.llm_base_url.as_deref());
    push(&mut fields, "llm_temperature", config.llm_temperature);
    push(&mut fields, "context_window", config.context_window);
    push(&mut fields, "auto_compact", config.auto_compact);
    push(
        &mut fields,
        "auto_compact_threshold",
        config.auto_compact_threshold,
    );
    push_mapped(
        &mut fields,
        "repository_mode",
        config.repository_mode,
        lowercase_debug,
    );
    push_mapped(
        &mut fields,
        "repo_path",
        config.repo_path.as_ref(),
        |path| (path.display().to_string(), serde_json::json!(path)),
    );
    push(&mut fields, "http_port", config.http_port);
    push_mapped(&mut fields, "sandbox", config.sandbox, debug_string);
    push_mapped(
        &mut fields,
        "agent_sandbox",
        config.agent_sandbox.as_ref(),
        debug_string,
    );
    push_mapped(
        &mut fields,
        "agent_shell",
        config.agent_shell.as_ref(),
        debug_string,
    );
    push(&mut fields, "allow_destructive", config.allow_destructive);
    fields
}

pub(super) fn render_config(
    config: &DaemonFileConfig,
    sources: &BTreeMap<String, ConfigLevel>,
) -> String {
    let source = |key: &str| {
        sources
            .get(key)
            .map_or_else(String::new, |level| level.as_str().to_owned())
    };
    let fields = config_fields(config);
    let mut rows = Vec::with_capacity(fields.len());
    for field in &fields {
        if let Some(display) = &field.display {
            rows.push(vec![
                field.key.to_owned(),
                display.clone(),
                source(field.key),
            ]);
        }
    }
    // WHY: tables such as `[validation]` have no value row of their own, but
    // `config show` names the source of every key a file sets.
    for (key, level) in sources {
        if !fields.iter().any(|field| field.key == key) {
            rows.push(vec![
                key.clone(),
                "(set)".to_owned(),
                level.as_str().to_owned(),
            ]);
        }
    }
    if rows.is_empty() {
        "  (empty)\n".into()
    } else {
        format::render_table(&["Key", "Value", "Source"], &rows)
    }
}

/// The files `config show` read, each key's source, and what does not apply.
pub(super) fn render_layers(layered: &LayeredDaemonFile) -> String {
    let mut out = String::from("Configuration files (each overrides the one before):\n");
    for file in &layered.files {
        let missing = if file.exists { "" } else { "  (not found)" };
        out.push_str(&format!(
            "  {:<8} {}{missing}\n",
            file.level.as_str(),
            file.path.display()
        ));
    }
    out.push('\n');
    out.push_str(&render_config(&layered.config, &layered.sources));
    if !layered.ignored.is_empty() {
        out.push_str("\nSet but not applied:\n");
        for setting in &layered.ignored {
            out.push_str(&format!(
                "  {} in {}: {}\n",
                setting.key,
                setting.level.as_str(),
                setting.reason.explanation()
            ));
        }
    }
    out
}

/// The `files`, `sources`, and `ignored` fields of the JSON document.
pub(super) fn layers_json(
    layered: &LayeredDaemonFile,
) -> serde_json::Map<String, serde_json::Value> {
    let files = layered
        .files
        .iter()
        .map(|file| {
            serde_json::json!({
                "level": file.level.as_str(),
                "path": file.path,
                "exists": file.exists,
            })
        })
        .collect::<Vec<_>>();
    let sources = layered
        .sources
        .iter()
        .map(|(key, level)| (key.clone(), serde_json::json!(level.as_str())))
        .collect::<serde_json::Map<_, _>>();
    let ignored = layered
        .ignored
        .iter()
        .map(|setting| {
            serde_json::json!({
                "key": setting.key,
                "level": setting.level.as_str(),
                "path": setting.path,
                "reason": setting.reason.as_str(),
                "message": setting.reason.explanation(),
            })
        })
        .collect::<Vec<_>>();
    let mut map = serde_json::Map::new();
    map.insert("files".into(), files.into());
    map.insert("sources".into(), sources.into());
    map.insert("ignored".into(), ignored.into());
    map
}

pub(super) fn config_json(config: &DaemonFileConfig) -> serde_json::Value {
    config_fields(config)
        .into_iter()
        .map(|field| (field.key.to_owned(), field.json))
        .collect::<serde_json::Map<_, _>>()
        .into()
}
