//! Process-local provider credential lookup.

pub fn provider_env_var_names(provider: &str) -> Vec<String> {
    let upper = provider.to_uppercase();
    let underscore = upper.replace('-', "_");
    let compact = underscore.replace('_', "");
    let mut names = Vec::new();
    push_unique(&mut names, format!("{underscore}_API_KEY"));
    if underscore != upper {
        push_unique(&mut names, format!("{upper}_API_KEY"));
    }
    if compact != underscore {
        push_unique(&mut names, format!("{compact}_API_KEY"));
    }
    names
}

fn push_unique(names: &mut Vec<String>, name: String) {
    if !names.iter().any(|existing| existing == &name) {
        names.push(name);
    }
}

pub fn resolve_api_key_reference(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }

    if let Some(var_name) = key.strip_prefix("$env:") {
        let var_name = var_name.trim();
        if var_name.is_empty() {
            return None;
        }
        return std::env::var(var_name)
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                tracing::warn!(
                    "API key references environment variable '{var_name}', but it is not set"
                );
                None
            });
    }

    Some(key.to_string())
}

pub fn resolve_api_key(provider: &str, cli_key: Option<String>) -> Option<String> {
    let result = cli_key
        .and_then(|key| resolve_api_key_reference(&key))
        .or_else(|| {
            let var_names = provider_env_var_names(provider);
            for name in &var_names {
                if let Ok(value) = std::env::var(name)
                    && !value.is_empty()
                {
                    return Some(value);
                }
            }
            None
        });
    if result.is_some() {
        return result;
    }
    match provider {
        "lm-studio" => std::env::var("LM_API_TOKEN")
            .ok()
            .filter(|key| !key.is_empty()),
        _ => None,
    }
}
