//! `koteli-cli login` and `logout`: the providers koteli may call, stored in
//! `~/.koteli/credentials.json` (owner-only). Needs no daemon: `kotelid`
//! reads the file when it starts.

use std::io::{BufRead, IsTerminal, Write};

use clap::Args;
use koteli_infrastructure::model::provider::{self, CredentialStore, CredentialStoreError};
use serde::Serialize;

use crate::error::{CliError, CliResult};
use crate::output::format::OutputFormat;

#[derive(Args)]
pub struct LoginCommand {
    /// The provider: a preset (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama,
    /// openrouter, z-ai, opencode-zen) or any name with --base-url for an OpenAI-compatible
    /// server. Without it, lists the providers you are logged in to
    pub provider: Option<String>,
    /// The API key, or `-` to read it from stdin (keeps it out of shell history). Asked for
    /// on stdin when the provider needs one and this is left out
    #[arg(long)]
    pub key: Option<String>,
    /// The server's base URL, for a provider that is not a preset or runs elsewhere
    #[arg(long)]
    pub base_url: Option<String>,
}

#[derive(Args)]
pub struct LogoutCommand {
    /// The provider to forget
    pub provider: String,
}

/// One logged-in provider as `login` lists it: never its key.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LoggedIn {
    pub provider: String,
    pub has_key: bool,
    pub base_url: Option<String>,
}

pub fn handle_login(command: LoginCommand, output: OutputFormat) -> CliResult<()> {
    let mut stdout = std::io::stdout().lock();
    let Some(provider) = command.provider else {
        let store = CredentialStore::load_user().map_err(store_error)?;
        return print_list(&list(&store), output, &mut stdout);
    };
    let needs_key = key_needed(&provider, command.base_url.as_deref())?;
    let key = match command.key.as_deref() {
        Some("-") => Some(read_key(&provider, false)?),
        Some(key) => Some(key.to_owned()),
        None if needs_key => Some(read_key(&provider, true)?),
        None => None,
    };
    let mut store = CredentialStore::load_user().map_err(store_error)?;
    login(
        &mut store,
        &provider,
        key.as_deref(),
        command.base_url.as_deref(),
    )?;
    store.save_user().map_err(store_error)?;
    let entry = list(&store)
        .into_iter()
        .find(|entry| entry.provider == provider.trim())
        .ok_or_else(|| CliError::internal(anyhow::anyhow!("the login was not stored")))?;
    match output {
        OutputFormat::Json => write_json(&entry, &mut stdout),
        OutputFormat::Text => writeln!(
            stdout,
            "Logged in to {}. kotelid reads it when it starts; restart a running daemon to use it.",
            entry.provider
        )
        .map_err(CliError::internal),
    }
}

pub fn handle_logout(command: LogoutCommand, output: OutputFormat) -> CliResult<()> {
    let mut store = CredentialStore::load_user().map_err(store_error)?;
    if !store.logout(&command.provider) {
        return Err(CliError::InvalidInput(format!(
            "not logged in to '{}' (see `koteli-cli login`)",
            command.provider.trim()
        )));
    }
    store.save_user().map_err(store_error)?;
    let mut stdout = std::io::stdout().lock();
    match output {
        OutputFormat::Json => write_json(
            &serde_json::json!({ "provider": command.provider.trim(), "logged_out": true }),
            &mut stdout,
        ),
        OutputFormat::Text => writeln!(stdout, "Logged out of {}.", command.provider.trim())
            .map_err(CliError::internal),
    }
}

/// Whether `provider` needs a key, or why it cannot be logged in to.
fn key_needed(provider: &str, base_url: Option<&str>) -> CliResult<bool> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Err(CliError::InvalidInput("name a provider".into()));
    }
    if provider == "mock" {
        return Err(CliError::InvalidInput(
            "'mock' is the offline provider and needs no login".into(),
        ));
    }
    match provider::provider_defaults(provider) {
        Some(defaults) => Ok(defaults.needs_key),
        // WHY a base URL for any other name: without a preset koteli cannot
        // know where the server is, and calls it as OpenAI-compatible.
        None if base_url.is_some_and(|url| !url.trim().is_empty()) => Ok(true),
        None => Err(CliError::InvalidInput(format!(
            "'{provider}' is not a known provider; give its OpenAI-compatible server with --base-url"
        ))),
    }
}

/// Store the login, refusing a provider that needs a key without one.
fn login(
    store: &mut CredentialStore,
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> CliResult<()> {
    let needs_key = key_needed(provider, base_url)?;
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    if needs_key && key.is_none() && provider::provider_defaults(provider.trim()).is_some() {
        return Err(CliError::InvalidInput(format!(
            "'{}' needs an API key",
            provider.trim()
        )));
    }
    store.login(provider, key, base_url);
    Ok(())
}

fn list(store: &CredentialStore) -> Vec<LoggedIn> {
    store
        .providers
        .iter()
        .map(|(provider, stored)| LoggedIn {
            provider: provider.clone(),
            has_key: stored.api_key.is_some(),
            base_url: stored.base_url.clone(),
        })
        .collect()
}

fn print_list(entries: &[LoggedIn], output: OutputFormat, out: &mut impl Write) -> CliResult<()> {
    match output {
        OutputFormat::Json => write_json(&entries, out),
        OutputFormat::Text => {
            if entries.is_empty() {
                return writeln!(
                    out,
                    "Not logged in to any provider. `koteli-cli login <provider>` adds one; `mock` runs offline without one."
                )
                .map_err(CliError::internal);
            }
            for entry in entries {
                let key = if entry.has_key {
                    "key stored"
                } else {
                    "no key"
                };
                match &entry.base_url {
                    Some(url) => writeln!(out, "{}  {key}  {url}", entry.provider),
                    None => writeln!(out, "{}  {key}", entry.provider),
                }
                .map_err(CliError::internal)?;
            }
            Ok(())
        }
    }
}

fn read_key(provider: &str, prompt: bool) -> CliResult<String> {
    let stdin = std::io::stdin();
    if prompt && stdin.is_terminal() {
        eprint!("API key for {}: ", provider.trim());
        std::io::stderr().flush().map_err(CliError::internal)?;
    }
    let mut line = String::new();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(CliError::internal)?;
    Ok(line.trim().to_owned())
}

fn write_json(value: &impl Serialize, out: &mut impl Write) -> CliResult<()> {
    serde_json::to_writer(&mut *out, value).map_err(CliError::internal)?;
    writeln!(out).map_err(CliError::internal)
}

fn store_error(error: CredentialStoreError) -> CliError {
    CliError::OperationFailed(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_needs_its_key_and_a_local_server_does_not() {
        let mut store = CredentialStore::default();
        assert!(matches!(
            login(&mut store, "openai", None, None),
            Err(CliError::InvalidInput(message)) if message.contains("needs an API key")
        ));
        login(&mut store, "openai", Some("sk-test"), None).unwrap();
        login(
            &mut store,
            "lm-studio",
            None,
            Some("http://127.0.0.1:1234/v1"),
        )
        .unwrap();
        assert_eq!(
            list(&store),
            vec![
                LoggedIn {
                    provider: "lm-studio".into(),
                    has_key: false,
                    base_url: Some("http://127.0.0.1:1234/v1".into()),
                },
                LoggedIn {
                    provider: "openai".into(),
                    has_key: true,
                    base_url: None,
                },
            ]
        );
    }

    #[test]
    fn an_unknown_provider_needs_a_base_url_and_mock_no_login() {
        let mut store = CredentialStore::default();
        assert!(matches!(
            login(&mut store, "kilo", Some("k"), None),
            Err(CliError::InvalidInput(message)) if message.contains("--base-url")
        ));
        login(
            &mut store,
            "kilo",
            Some("k"),
            Some("https://example.invalid/v1"),
        )
        .unwrap();
        assert!(matches!(
            login(&mut store, "mock", None, None),
            Err(CliError::InvalidInput(message)) if message.contains("offline")
        ));
    }

    #[test]
    fn the_list_never_prints_a_key() {
        let mut store = CredentialStore::default();
        login(&mut store, "openai", Some("sk-very-secret"), None).unwrap();
        let mut text = Vec::new();
        print_list(&list(&store), OutputFormat::Text, &mut text).unwrap();
        let mut json = Vec::new();
        print_list(&list(&store), OutputFormat::Json, &mut json).unwrap();
        for out in [text, json] {
            let out = String::from_utf8(out).unwrap();
            assert!(out.contains("openai"));
            assert!(!out.contains("sk-very-secret"));
        }
    }
}
