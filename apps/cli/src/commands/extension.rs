//! `koteli-cli extension` and `/plugins` (I-097 S3, ADR-0023 decisions 1–4):
//! Claude Code plugin folders installed in `~/.koteli/extensions/`, whose
//! skills and servers the next turn gets.
//!
//! WHY `add`, `remove`, `enable`, and `disable` need no daemon: they change
//! files in the user's `~/.koteli`, as `login` writes its credentials, and
//! the daemon reads them when each turn starts (D45). `list` asks the
//! daemon, so it shows what its turns get.

use std::io::{BufRead, Write};
use std::path::Path;

use clap::Subcommand;
use koteli_infrastructure::extensions::{self, ExtensionError};
use koteli_protocol::ExtensionListResult;

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, ExtensionGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Subcommand)]
pub enum ExtensionCommand {
    /// Install a Claude Code plugin folder from a path or a git URL, after showing what it adds
    Add {
        /// A folder holding .claude-plugin/plugin.json, or a git URL to clone
        source: String,
        /// Install without asking
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// List the extensions the daemon's turns get, with their skills and servers
    List,
    /// Remove an extension: the next turn has none of it
    Remove {
        /// The extension's name, as `koteli-cli extension list` shows it
        name: String,
    },
    /// Turn a disabled extension back on
    Enable {
        /// The extension's name
        name: String,
    },
    /// Keep an extension installed but out of every turn
    Disable {
        /// The extension's name
        name: String,
    },
}

pub async fn handle_extension(command: ExtensionCommand, output: OutputFormat) -> CliResult<()> {
    refuse_remote(&command, crate::gateway::selected_remote())?;
    let mut stdout = std::io::stdout().lock();
    if let ExtensionCommand::List = command {
        let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
        return print_list(&gateway, output, &mut stdout).await;
    }
    let home = koteli_shared::config_dir::home()
        .ok_or_else(|| CliError::Unavailable("no home directory: set HOME".into()))?;
    match command {
        ExtensionCommand::Add { source, yes } => {
            let mut stdin = std::io::stdin().lock();
            let mut stderr = std::io::stderr().lock();
            // WHY the question on stderr for JSON: stdout stays the one line
            // a script parses.
            let asked: &mut dyn Write = match output {
                OutputFormat::Json => &mut stderr,
                OutputFormat::Text => &mut stdout,
            };
            let installed = add(&home, &source, yes, &mut stdin, asked)?;
            match (installed, output) {
                (Some(summary), OutputFormat::Json) => write_json_line(&mut stdout, &summary),
                _ => Ok(()),
            }
        }
        ExtensionCommand::Remove { name } => {
            extensions::remove(&home, &name).map_err(extension_error)?;
            let line = format!("Removed {name}: the next turn has none of its skills or servers.");
            print_change(output, &mut stdout, &name, "removed", true, &line)
        }
        ExtensionCommand::Enable { name } => {
            let changed = extensions::set_enabled(&home, &name, true).map_err(extension_error)?;
            let line = if changed {
                format!("Enabled {name}: the next turn has its skills and servers.")
            } else {
                format!("{name} was enabled already.")
            };
            print_change(output, &mut stdout, &name, "enabled", changed, &line)
        }
        ExtensionCommand::Disable { name } => {
            let changed = extensions::set_enabled(&home, &name, false).map_err(extension_error)?;
            let line = if changed {
                format!(
                    "Disabled {name}: the next turn has none of its skills or servers; \
                     koteli-cli extension enable {name} turns it back on."
                )
            } else {
                format!("{name} was disabled already.")
            };
            print_change(output, &mut stdout, &name, "disabled", changed, &line)
        }
        ExtensionCommand::List => unreachable!("answered above"),
    }
}

/// Stage `source`, show what it adds on `asked`, and install it after a yes
/// read from `answers`, or at once with `yes`; the installed extension as
/// `extension list` shows it, or none when the user said no.
pub(crate) fn add(
    home: &Path,
    source: &str,
    yes: bool,
    answers: &mut impl BufRead,
    asked: &mut dyn Write,
) -> CliResult<Option<koteli_protocol::ExtensionSummary>> {
    let staged = extensions::stage(home, source).map_err(extension_error)?;
    let mut preview = koteli_application::extensions::preview(&staged.extension);
    preview.state = "not installed".into();
    preview.source = Some(staged.source.clone());
    preview.commit = staged.commit.clone();
    let mut lines = preview.lines();
    if staged.links_left_out > 0 {
        lines.push(format!(
            "  {} link(s) in it are left out: an extension's files are its own.",
            staged.links_left_out
        ));
    }
    let say = |asked: &mut dyn Write, text: &str| -> CliResult<()> {
        writeln!(asked, "{text}").map_err(CliError::internal)
    };
    say(asked, &lines.join("\n"))?;
    if !yes {
        write!(
            asked,
            "Its servers start with the next turn that may run commands, called or not, and each \
             call is confirmed. Install it? [y/N] "
        )
        .map_err(CliError::internal)?;
        asked.flush().map_err(CliError::internal)?;
        let mut answer = String::new();
        answers.read_line(&mut answer).map_err(CliError::internal)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            say(asked, "Not installed.")?;
            return Ok(None);
        }
    }
    let installed = staged.install().map_err(extension_error)?;
    say(
        asked,
        &format!(
            "Installed {}: the next turn has its skills and servers, each server call confirmed.",
            installed.name
        ),
    )?;
    let mut summary = koteli_application::extensions::preview(&installed);
    summary.source = installed.source;
    summary.commit = installed.commit;
    Ok(Some(summary))
}

fn print_change(
    format: OutputFormat,
    output: &mut impl Write,
    name: &str,
    state: &str,
    changed: bool,
    line: &str,
) -> CliResult<()> {
    match format {
        OutputFormat::Json => write_json_line(
            output,
            &serde_json::json!({"name": name, "state": state, "changed": changed}),
        ),
        OutputFormat::Text => writeln!(output, "{line}").map_err(CliError::internal),
    }
}

async fn print_list(
    gateway: &impl ExtensionGateway,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let listing = gateway.extensions().await?;
    match format {
        OutputFormat::Json => {
            for extension in &listing.extensions {
                write_json_line(output, extension)?;
            }
            Ok(())
        }
        OutputFormat::Text => writeln!(output, "{}", render(&listing)).map_err(CliError::internal),
    }
}

/// The listing as `/plugins` and `koteli-cli extension list` print it.
pub(crate) fn render(listing: &ExtensionListResult) -> String {
    listing.lines().join("\n")
}

/// The reply to `/plugins` in either chat.
pub(crate) async fn chat_answer(gateway: &impl ExtensionGateway) -> String {
    match gateway.extensions().await {
        Ok(listing) => render(&listing),
        Err(error) => format!("the extensions could not be listed: {error}"),
    }
}

/// The category of a refused change: the user named something that is not
/// an extension, or the files could not be changed.
/// Refuse a command that changes this machine's extensions when `--daemon`
/// names a remote, whose turns read its own (I-097 S5).
///
/// WHY: `add`, `remove`, `enable`, and `disable` write `~/.koteli` here, as
/// `koteli-cli chat` runs here, so with a remote named they would report a
/// change its turns never see; `list` asks the remote.
fn refuse_remote(command: &ExtensionCommand, remote: Option<&str>) -> CliResult<()> {
    let verb = match command {
        ExtensionCommand::List => return Ok(()),
        ExtensionCommand::Add { .. } => "add",
        ExtensionCommand::Remove { .. } => "remove",
        ExtensionCommand::Enable { .. } => "enable",
        ExtensionCommand::Disable { .. } => "disable",
    };
    match remote {
        Some(name) => Err(CliError::InvalidInput(format!(
            "`koteli-cli extension {verb}` changes this machine's ~/.koteli/extensions, and the \
             remote `{name}` reads its own: run it on that machine"
        ))),
        None => Ok(()),
    }
}

fn extension_error(error: ExtensionError) -> CliError {
    match error {
        ExtensionError::NotAPlugin(_)
        | ExtensionError::AlreadyInstalled(_)
        | ExtensionError::NotInstalled(_)
        | ExtensionError::Source(_) => CliError::InvalidInput(error.to_string()),
        ExtensionError::Io { .. } | ExtensionError::Records { .. } => {
            CliError::OperationFailed(error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use async_trait::async_trait;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_change_is_refused_with_a_remote_named_and_a_listing_is_not() {
        let remote = Some("home");
        let name = || "release-tools".to_owned();
        for command in [
            ExtensionCommand::Add {
                source: "./plugin".into(),
                yes: true,
            },
            ExtensionCommand::Remove { name: name() },
            ExtensionCommand::Enable { name: name() },
            ExtensionCommand::Disable { name: name() },
        ] {
            let error = refuse_remote(&command, remote).unwrap_err();
            assert!(matches!(error, CliError::InvalidInput(_)), "{error}");
            let message = error.to_string();
            assert!(
                message.contains("this machine's ~/.koteli/extensions"),
                "{message}"
            );
            assert!(message.contains("remote `home`"), "{message}");
        }
        assert!(refuse_remote(&ExtensionCommand::List, remote).is_ok());
        assert!(refuse_remote(&ExtensionCommand::Remove { name: name() }, None).is_ok());
    }

    fn plugin(parent: &Path) -> PathBuf {
        let folder = parent.join("release-tools");
        let write = |path: &str, text: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            ".claude-plugin/plugin.json",
            r#"{"name": "release-tools", "version": "0.1.0", "description": "Release tools."}"#,
        );
        write(
            "skills/release-notes/SKILL.md",
            "---\nname: release-notes\ndescription: How a release entry is written.\n---\nSteps.\n",
        );
        write(
            ".mcp.json",
            r#"{"mcpServers": {"release-info": {"command": "python3", "args": ["${CLAUDE_PLUGIN_ROOT}/s.py"]}}}"#,
        );
        folder
    }

    fn run_add(home: &Path, source: &Path, yes: bool, typed: &str) -> (CliResult<bool>, String) {
        let mut asked = Vec::new();
        let result = add(
            home,
            source.to_str().unwrap(),
            yes,
            &mut typed.as_bytes(),
            &mut asked,
        )
        .map(|installed| installed.is_some());
        (result, String::from_utf8(asked).unwrap())
    }

    #[test]
    fn add_shows_each_skill_and_command_line_and_installs_only_after_a_yes() {
        let home = TempDir::new().unwrap();
        let sources = TempDir::new().unwrap();
        let source = plugin(sources.path());
        let installed_at = home.path().join("extensions/release-tools");

        for no in ["n\n", "\n", ""] {
            let (result, shown) = run_add(home.path(), &source, false, no);
            assert!(!result.unwrap(), "{no:?}");
            assert!(
                shown.starts_with("release-tools 0.1.0 (not installed) — Release tools.\n"),
                "{shown}"
            );
            assert!(
                shown.contains("  skill release-notes — How a release entry is written.\n"),
                "{shown}"
            );
            assert!(
                shown.contains(&format!(
                    "  server release-info (offered): python3 {}\n",
                    installed_at.join("s.py").display()
                )),
                "the command line that will run: {shown}"
            );
            // WHY the whole question: it is what the user agrees to, and a
            // server starts with the next turn offering tools, used or not.
            assert!(
                shown.contains(
                    "Its servers start with the next turn that may run commands, called or \
                     not, and each call is confirmed. Install it? [y/N] "
                ),
                "{shown}"
            );
            assert!(shown.ends_with("Not installed.\n"), "{shown}");
            assert!(!installed_at.exists(), "{no:?}: nothing copied");
        }

        let (result, shown) = run_add(home.path(), &source, false, "y\n");
        assert!(result.unwrap());
        assert!(
            shown.ends_with("Installed release-tools: the next turn has its skills and servers, each server call confirmed.\n"),
            "{shown}"
        );
        assert!(installed_at.join(".claude-plugin/plugin.json").is_file());

        let (again, _) = run_add(home.path(), &source, true, "");
        let refused = again.unwrap_err();
        assert_eq!(refused.exit_status(), 2);
        assert!(
            refused
                .to_string()
                .contains("koteli-cli extension remove release-tools"),
            "{refused}"
        );
    }

    #[test]
    fn yes_installs_without_asking_and_a_folder_that_is_no_plugin_is_refused() {
        let home = TempDir::new().unwrap();
        let sources = TempDir::new().unwrap();
        let (result, shown) = run_add(home.path(), &plugin(sources.path()), true, "");
        assert!(result.unwrap());
        assert!(!shown.contains("[y/N]"), "{shown}");

        let empty = TempDir::new().unwrap();
        let (refused, _) = run_add(home.path(), empty.path(), true, "");
        let refused = refused.unwrap_err();
        assert_eq!(refused.exit_status(), 2);
        assert!(
            refused
                .to_string()
                .contains("no .claude-plugin/plugin.json"),
            "{refused}"
        );
    }

    struct Listed(Result<ExtensionListResult, String>);

    #[async_trait]
    impl ExtensionGateway for Listed {
        async fn extensions(&self) -> CliResult<ExtensionListResult> {
            self.0.clone().map_err(CliError::Unsupported)
        }
    }

    #[tokio::test]
    async fn plugins_in_a_chat_lists_them_or_says_why_not() {
        assert_eq!(
            chat_answer(&Listed(Ok(ExtensionListResult::default()))).await,
            "No extensions. Install a Claude Code plugin folder with koteli-cli extension add <path or git URL>."
        );
        assert_eq!(
            chat_answer(&Listed(Err(
                "this kotelid cannot list extensions; upgrade it".into()
            )))
            .await,
            "the extensions could not be listed: this kotelid cannot list extensions; upgrade it"
        );
    }

    #[tokio::test]
    async fn json_prints_a_line_per_extension() {
        let listing = ExtensionListResult {
            extensions: vec![koteli_protocol::ExtensionSummary {
                name: "release-tools".into(),
                state: "enabled".into(),
                version: None,
                description: None,
                source: None,
                commit: None,
                skills: Vec::new(),
                servers: Vec::new(),
                not_loaded: Vec::new(),
                reason: None,
            }],
            error: None,
        };
        let mut output = Vec::new();
        print_list(&Listed(Ok(listing)), OutputFormat::Json, &mut output)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "{\"name\":\"release-tools\",\"state\":\"enabled\"}\n"
        );
    }
}
