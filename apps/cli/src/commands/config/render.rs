use std::fmt::Display;

use koteli_application::daemon::DaemonFileConfig;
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
    fields
}

pub(super) fn render_config(config: &DaemonFileConfig) -> String {
    let rows = config_fields(config)
        .into_iter()
        .filter_map(|field| {
            field
                .display
                .map(|display| vec![field.key.to_owned(), display])
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        "  (empty)\n".into()
    } else {
        format::render_table(&["Key", "Value"], &rows)
    }
}

pub(super) fn config_json(config: &DaemonFileConfig) -> serde_json::Value {
    config_fields(config)
        .into_iter()
        .map(|field| (field.key.to_owned(), field.json))
        .collect::<serde_json::Map<_, _>>()
        .into()
}
