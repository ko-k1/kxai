//! `koteli-cli login` and `logout`: the providers koteli may call, stored in
//! `~/.koteli/credentials.json` (owner-only). Needs no daemon: `kotelid`
//! reads the file when it starts.

use std::io::{BufRead, IsTerminal, Write};

use clap::Args;
use koteli_application::provider_login::{self, LoginError, LoginNote};
use koteli_infrastructure::model::provider::{CredentialStore, CredentialStoreError};
use serde::Serialize;

use crate::error::{CliError, CliResult};
use crate::output::format::{OutputFormat, write_json_line};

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

impl From<provider_login::LoggedIn> for LoggedIn {
    fn from(entry: provider_login::LoggedIn) -> Self {
        Self {
            provider: entry.provider,
            has_key: entry.has_key,
            base_url: entry.base_url,
        }
    }
}

/// One logged-in provider as `login` lists it: never its key.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LoggedIn {
    pub provider: String,
    pub has_key: bool,
    pub base_url: Option<String>,
}

pub async fn handle_login(command: LoginCommand, output: OutputFormat) -> CliResult<()> {
    let Some(provider) = command.provider else {
        let store = CredentialStore::load_user().map_err(store_error)?;
        return print_list(&list(&store), output, &mut std::io::stdout().lock());
    };
    let needs_key = key_needed(&provider, command.base_url.as_deref())?;
    let key = match command.key.as_deref() {
        Some("-") => Some(read_key(&provider)?),
        Some(key) => Some(key.to_owned()),
        None if needs_key => Some(read_key(&provider)?),
        None => None,
    };
    let dir = provider_login::user_koteli_dir().map_err(login_error)?;
    let kept =
        provider_login::login_checked(&dir, &provider, key.as_deref(), command.base_url.as_deref())
            .await
            .map_err(login_error)?;
    let entry = LoggedIn::from(kept.login);
    // WHY say so: the URL the user typed is not the one stored (I-083 R7).
    let given = command.base_url.as_deref().map(str::trim);
    let stored_as = match (&entry.base_url, given) {
        (Some(stored), Some(given)) if stored != given => {
            format!(" Its server is stored as {stored}, where its API is.")
        }
        _ => String::new(),
    };
    let (said, note) = outcome(&entry, &stored_as, given, kept.note);
    let mut stdout = std::io::stdout().lock();
    match output {
        OutputFormat::Json => write_json_line(&mut stdout, &entry)?,
        OutputFormat::Text => writeln!(stdout, "{said}").map_err(CliError::internal)?,
    }
    // WHY stderr: stdout stays what a script parses.
    if let Some(note) = note {
        eprintln!("note: {note}");
    }
    Ok(())
}

/// What a kept login says, and the note beside it. `given` is the base URL
/// the user typed, which a login again needs, too.
fn outcome(
    entry: &LoggedIn,
    stored_as: &str,
    given: Option<&str>,
    note: Option<LoginNote>,
) -> (String, Option<String>) {
    let provider = &entry.provider;
    if let Some(LoginNote::KeyAsked { status }) = note {
        let base_url = given.map_or_else(String::new, |url| format!(" --base-url {url}"));
        return (
            format!("Saved {provider} without a key.{stored_as}"),
            Some(format!(
                "its server asks for one (HTTP {status}), so no turn can run on it yet: \
                 `koteli-cli login {provider}{base_url} --key -` asks you for the key."
            )),
        );
    }
    let said = format!(
        "Logged in to {provider}.{stored_as} `koteli-cli models` lists its models, and \
         `ask --model` uses one now."
    );
    match note {
        Some(LoginNote::Unchecked(note)) => (said, Some(note)),
        _ => (said, None),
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
        OutputFormat::Json => write_json_line(
            &mut stdout,
            &serde_json::json!({ "provider": command.provider.trim(), "logged_out": true }),
        ),
        OutputFormat::Text => writeln!(stdout, "Logged out of {}.", command.provider.trim())
            .map_err(CliError::internal),
    }
}

/// The shared login rules ([`provider_login`]), the CLI naming its own flag.
fn key_needed(provider: &str, base_url: Option<&str>) -> CliResult<bool> {
    provider_login::key_needed(provider, base_url).map_err(login_error)
}

fn login_error(error: LoginError) -> CliError {
    match error {
        LoginError::UnknownWithoutBaseUrl(provider) => CliError::InvalidInput(format!(
            "'{provider}' is not a known provider; give its OpenAI-compatible server with --base-url"
        )),
        LoginError::Store(message) => CliError::OperationFailed(message),
        other => CliError::InvalidInput(other.to_string()),
    }
}

fn list(store: &CredentialStore) -> Vec<LoggedIn> {
    provider_login::logged_in_from(store)
        .into_iter()
        .map(LoggedIn::from)
        .collect()
}

fn print_list(entries: &[LoggedIn], output: OutputFormat, out: &mut impl Write) -> CliResult<()> {
    match output {
        OutputFormat::Json => write_json_line(out, &entries),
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

fn read_key(provider: &str) -> CliResult<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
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

fn store_error(error: CredentialStoreError) -> CliError {
    CliError::OperationFailed(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-516: "Logged in … uses one now" stood beside "asks for a key: log in
    /// again with one".
    #[test]
    fn a_login_whose_server_asks_for_a_key_is_not_called_logged_in() {
        let entry = LoggedIn {
            provider: "lm-studio".into(),
            has_key: false,
            base_url: Some("http://studio:1234/v1".into()),
        };
        let given = Some("http://studio:1234/v1");
        let asked = Some(LoginNote::KeyAsked { status: 401 });

        assert_eq!(
            outcome(&entry, "", given, asked.clone()),
            (
                "Saved lm-studio without a key.".into(),
                Some(
                    "its server asks for one (HTTP 401), so no turn can run on it yet: \
                     `koteli-cli login lm-studio --base-url http://studio:1234/v1 --key -` \
                     asks you for the key."
                        .into()
                )
            )
        );
        let (_, note) = outcome(&entry, "", None, asked);
        assert!(
            note.unwrap()
                .contains("`koteli-cli login lm-studio --key -`")
        );
        for note in [None, Some(LoginNote::Unchecked("not reached".into()))] {
            let (said, beside) = outcome(&entry, "", given, note.clone());
            assert!(said.starts_with("Logged in to lm-studio."), "{said}");
            assert_eq!(beside.is_some(), note.is_some());
        }
    }

    fn login(
        store: &mut CredentialStore,
        provider: &str,
        key: Option<&str>,
        base_url: Option<&str>,
    ) -> CliResult<()> {
        provider_login::login_into(store, provider, key, base_url).map_err(login_error)
    }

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
