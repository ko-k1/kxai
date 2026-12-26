use clap::Parser;

pub(crate) mod commands;
pub mod error;
pub(crate) mod gateway;
pub(crate) mod output;

use error::CliResult;
use output::format::OutputFormat;

#[derive(Parser)]
#[command(
    name = "koteli-cli",
    bin_name = "koteli-cli",
    version,
    about = "Koteli AI orchestration CLI — chat is the default"
)]
pub struct Cli {
    /// Stdout representation for non-interactive commands.
    #[arg(long, global = true, value_enum, default_value_t)]
    pub output: OutputFormat,

    /// Connect to this remote daemon (see `koteli-cli remote`) instead of the local one
    #[arg(
        long,
        global = true,
        env = "KOTELI_DAEMON",
        hide_env_values = true,
        value_name = "NAME"
    )]
    pub daemon: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Watch and control agent-created tasks: list, status, cost, stats, cancel, retry (with `[subagents] run_coding_task = true`)
    Task(commands::task::TaskCommand),

    /// Manage agents: list, inspect, kill, steer (with `[subagents] run_coding_task = true`)
    Agent(commands::agent::AgentCommand),

    /// Interactive chat with conversational agent (default)
    Chat(commands::chat::ChatCommand),

    /// Ask the running daemon's chat for work in one turn, for scripts
    Ask(commands::ask::AskCommand),

    /// List the running daemon's sessions (resume one with `chat --resume`)
    Session(commands::session::SessionCommand),

    /// The name of `session` before 2026-12, kept for one migration release
    #[command(hide = true)]
    Conversation(commands::session::SessionCommand),

    /// Removed: it ran a runtime no client could reach (`kotelid` is the
    /// daemon). Kept for one migration release so old invocations, whatever
    /// their flags, learn what to do instead.
    #[command(hide = true)]
    Start(commands::start::StartCommand),

    /// Log in to a model provider (stores its key or base URL), or list the ones you are in
    Login(commands::login::LoginCommand),

    /// Forget a provider's stored key and base URL
    Logout(commands::login::LogoutCommand),

    /// List the models your providers serve, as provider/model
    Models(commands::models::ModelsCommand),

    /// Show system status
    Status,

    /// Print a login link for the daemon's web dashboard
    Dashboard,

    /// Show a task's events, each with its time, until it ends (with `[subagents] run_coding_task = true`)
    Trace(commands::trace::TraceCommand),

    /// Removed: `trace` shows the same, each event with its time. Kept for
    /// one migration release as its alias.
    #[command(hide = true)]
    Log(commands::trace::TraceCommand),

    /// Pair with peer daemons and ask them to run tasks, which they run with `[subagents] run_coding_task = true`
    #[command(subcommand)]
    Peer(commands::peer::PeerCommand),

    /// Check a signed capability grant, KOTELI_GRANT (with `[subagents] run_coding_task = true`)
    #[command(subcommand)]
    Grant(commands::grant::GrantCommand),

    /// Read the Semantic World: its version and the entities of a file (with `[subagents] run_coding_task = true`)
    #[command(subcommand)]
    World(commands::world::WorldCommand),

    /// List what finished tasks taught koteli (with `[subagents] run_coding_task = true`), then what you taught it
    #[command(subcommand)]
    Memory(commands::memory::MemoryCommand),

    /// List the MCP servers the daemon runs, with their tools
    #[command(subcommand)]
    Mcp(commands::mcp::McpCommand),

    /// List the skills (SKILL.md packages) a turn here finds
    #[command(subcommand)]
    Skills(commands::skills::SkillsCommand),

    /// Install and list extensions: Claude Code plugin folders of skills and MCP servers
    #[command(subcommand)]
    Extension(commands::extension::ExtensionCommand),

    /// List recorded security decisions (the audit trail)
    Audit(commands::audit::AuditCommand),

    /// Issue a client token another machine connects to this daemon with
    Pair(commands::clients::PairCommand),

    /// List or revoke client tokens
    Clients(commands::clients::ClientsCommand),

    /// Name remote daemons to connect to with `--daemon` (add, list, remove)
    Remote(commands::remote::RemoteCommand),

    /// Removed: `status` shows the same. Kept for one migration release as
    /// its alias.
    #[command(hide = true)]
    Metrics,

    /// Manage configuration
    Config(commands::config::ConfigCommand),
}

pub async fn run(cli: Cli) -> CliResult<()> {
    let output = cli.output;
    gateway::select_remote(cli.daemon);
    match cli.command {
        Some(Command::Task(command)) => commands::task::handle_task(command, output).await,
        Some(Command::Agent(command)) => commands::agent::handle_agent(command, output).await,
        Some(Command::Ask(command)) => commands::ask::handle_ask(command, output).await,
        Some(Command::Session(command)) => {
            commands::session::handle_session(command, output, commands::session::CalledAs::Session)
                .await
        }
        Some(Command::Conversation(command)) => {
            commands::session::handle_session(command, output, commands::session::CalledAs::OldName)
                .await
        }
        Some(Command::Chat(command)) => {
            output.require_text("chat")?;
            commands::chat::handle_chat(command).await
        }
        Some(Command::Start(command)) => commands::start::handle_start(command),
        Some(Command::Login(command)) => commands::login::handle_login(command, output).await,
        Some(Command::Logout(command)) => commands::login::handle_logout(command, output),
        Some(Command::Models(command)) => commands::models::handle_models(command, output).await,
        Some(Command::Status) => commands::status::handle_status(output).await,
        Some(Command::Dashboard) => commands::dashboard::handle_dashboard(output).await,
        Some(Command::Trace(command)) => commands::trace::handle_trace(command, output).await,
        Some(Command::Log(command)) => {
            // WHY stderr: stdout stays what a script parses.
            eprintln!("{}", commands::trace::LOG_NOTICE);
            commands::trace::handle_trace(command, output).await
        }
        Some(Command::Peer(command)) => commands::peer::handle_peer(command, output).await,
        Some(Command::Grant(command)) => commands::grant::handle_grant(command, output).await,
        Some(Command::World(command)) => commands::world::handle_world(command, output).await,
        Some(Command::Memory(command)) => commands::memory::handle_memory(command, output).await,
        Some(Command::Mcp(command)) => commands::mcp::handle_mcp(command, output).await,
        Some(Command::Skills(command)) => commands::skills::handle_skills(command, output).await,
        Some(Command::Extension(command)) => {
            commands::extension::handle_extension(command, output).await
        }
        Some(Command::Audit(command)) => commands::audit::handle_audit(command, output).await,
        Some(Command::Pair(command)) => commands::clients::handle_pair(command, output).await,
        Some(Command::Clients(command)) => commands::clients::handle_clients(command, output).await,
        Some(Command::Remote(command)) => commands::remote::handle_remote(command, output),
        Some(Command::Metrics) => {
            // WHY stderr: stdout stays what a script parses.
            eprintln!("{}", commands::status::METRICS_NOTICE);
            commands::status::handle_status(output).await
        }
        Some(Command::Config(command)) => commands::config::handle_config(command, output).await,
        None => {
            output.require_text("chat")?;
            let command = commands::chat::ChatCommand::parse_from(["koteli"]);
            commands::chat::handle_chat(command).await
        }
    }
}

/// Initialize process logging at `default_level` unless `RUST_LOG` says
/// otherwise. Application configuration owns environment file loading so CLI
/// and daemon behavior cannot drift.
pub fn initialize_process(default_level: &str) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level)),
        )
        .try_init();
}

/// The log level `cli` runs at when `RUST_LOG` is unset.
pub fn default_log_level(cli: &Cli) -> &'static str {
    use std::io::IsTerminal;
    let typed_into = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    log_level_for(cli.command.as_ref(), typed_into)
}

/// WHY `warn` for a chat typed into on a terminal: its in-process runtime
/// logs its startup and every turn at `info` to stdout, above the banner and
/// through the input box. Scripts and piped runs keep `info`.
fn log_level_for(command: Option<&Command>, typed_into: bool) -> &'static str {
    match command {
        None | Some(Command::Chat(_)) if typed_into => "warn",
        _ => "info",
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn only_a_chat_typed_into_on_a_terminal_logs_below_info() {
        let level = |args: &[&str], typed_into| {
            let cli = Cli::try_parse_from(args).unwrap();
            log_level_for(cli.command.as_ref(), typed_into)
        };

        assert_eq!(level(&["koteli-cli"], true), "warn");
        assert_eq!(level(&["koteli-cli", "chat"], true), "warn");
        assert_eq!(level(&["koteli-cli", "chat"], false), "info");
        assert_eq!(level(&["koteli-cli"], false), "info");
        assert_eq!(level(&["koteli-cli", "start"], true), "info");
        assert_eq!(level(&["koteli-cli", "status"], true), "info");
    }

    /// Bare `session` (and its old name `conversation`) and `remote` list,
    /// as `clients` does, and `ask` takes `--agent` with `--profile` kept as
    /// its older name (I-048 S2).
    #[test]
    fn list_commands_default_to_list_and_ask_takes_agent() {
        for args in [
            ["koteli-cli", "session"],
            ["koteli-cli", "conversation"],
            ["koteli-cli", "remote"],
            ["koteli-cli", "clients"],
            ["koteli-cli", "login"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok(), "{args:?}");
        }
        for flag in ["--agent", "--profile"] {
            let cli = Cli::try_parse_from(["koteli-cli", "ask", flag, "plan", "hi"]).unwrap();
            let Some(Command::Ask(ask)) = cli.command else {
                panic!("not ask");
            };
            assert_eq!(ask.profile.as_deref(), Some("plan"), "{flag}");
        }
    }

    /// Every visible command says what it does in `--help` (I-082 F11,
    /// F23): a bare name gave the user nothing to choose by.
    #[test]
    fn every_visible_command_has_a_description() {
        fn undescribed(command: &clap::Command, path: &str, missing: &mut Vec<String>) {
            for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
                let name = format!("{path} {}", sub.get_name());
                if sub.get_name() != "help" && sub.get_about().is_none() {
                    missing.push(name.clone());
                }
                undescribed(sub, &name, missing);
            }
        }
        let mut missing = Vec::new();
        undescribed(&Cli::command(), "koteli-cli", &mut missing);
        assert!(
            missing.is_empty(),
            "commands without a description: {missing:#?}"
        );
    }

    #[test]
    fn root_parser_keeps_documented_command_surface() {
        let command = Cli::command();
        let names = command
            .get_subcommands()
            .map(|command| command.get_name())
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            [
                "task",
                "agent",
                "chat",
                "ask",
                "session",
                "conversation",
                "start",
                "login",
                "logout",
                "models",
                "status",
                "dashboard",
                "trace",
                "log",
                "peer",
                "grant",
                "world",
                "memory",
                "mcp",
                "skills",
                "extension",
                "audit",
                "pair",
                "clients",
                "remote",
                "metrics",
                "config"
            ]
        );
    }

    /// A command removed for doing what another does stays, for one
    /// migration release, a hidden alias of that command.
    #[test]
    fn removed_commands_are_hidden_aliases() {
        let command = Cli::command();
        for name in ["metrics", "log"] {
            let removed = command.find_subcommand(name).unwrap();
            assert!(removed.is_hide_set(), "{name} is still listed in --help");
        }
    }

    #[test]
    fn no_command_preserves_chat_default() {
        let parsed = Cli::try_parse_from(["koteli"]).unwrap();

        assert!(parsed.command.is_none());
    }

    /// I-101 N3: `chat` takes `--yes`, as `ask` does, and keeps
    /// `--allow-destructive` as its older name; the options for coding tasks
    /// leave its help, and `--api-key` points to `login`.
    #[test]
    fn chat_takes_yes_and_its_help_shows_what_a_default_chat_uses() {
        for flag in ["--yes", "-y", "--allow-destructive"] {
            let cli = Cli::try_parse_from(["koteli", "chat", flag]).unwrap();
            let Some(Command::Chat(chat)) = cli.command else {
                panic!("{flag} is not chat");
            };
            assert!(chat.allow_destructive, "{flag}");
        }
        let resumed = Cli::try_parse_from(["koteli", "chat", "--resume", "c1", "--yes"]).unwrap();
        assert!(matches!(
            resumed.command,
            Some(Command::Chat(chat)) if chat.allow_destructive
        ));

        let mut command = Cli::command();
        let help = command
            .find_subcommand_mut("chat")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(help.contains("-y, --yes"), "{help}");
        // WHY by option line: `--yes` names its older name in its help.
        let options: Vec<&str> = help
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with('-'))
            .collect();
        for hidden in ["--allow-destructive", "--workers", "--repo-path"] {
            assert!(
                !options.iter().any(|line| line.contains(hidden)),
                "{hidden} listed:\n{help}"
            );
        }
        assert!(help.contains("koteli-cli login"), "{help}");
    }

    /// I-101 N6: a session is the unit of work, a conversation its
    /// messages; `ask --unattended` sets a session's mode.
    #[test]
    fn ask_help_names_the_sessions_unattended_mode() {
        let mut command = Cli::command();
        let help = command
            .find_subcommand_mut("ask")
            .unwrap()
            .render_long_help()
            .to_string();

        assert!(help.contains("The session's unattended mode"), "{help}");
        assert!(!help.contains("conversation's unattended"), "{help}");
    }

    /// N10 (I-101): a command for a system a default daemon does not run
    /// says what turns it on; the default path's commands do not.
    #[test]
    fn help_names_the_setting_the_coding_task_commands_need() {
        let help = Cli::command().render_help().to_string();
        let line = |name: &str| {
            help.lines()
                .find(|line| line.trim_start().starts_with(&format!("{name} ")))
                .unwrap_or_else(|| panic!("no `{name}` in {help}"))
                .to_owned()
        };
        for name in ["task", "agent", "trace", "peer", "grant", "world", "memory"] {
            let line = line(name);
            assert!(
                line.contains("`[subagents] run_coding_task = true`"),
                "{line}"
            );
        }
        for name in ["chat", "ask", "session", "mcp", "skills"] {
            assert!(!line(name).contains("run_coding_task"), "{}", line(name));
        }
    }

    #[test]
    fn root_help_matches_snapshot() {
        let help = Cli::command().render_help().to_string();

        // `render_help` always emits LF, so the snapshot is normalised too:
        // otherwise the test would fail wherever git checks the file out with
        // CRLF rather than testing anything about the help text.
        assert_eq!(
            help,
            include_str!("help_snapshot.txt").replace("\r\n", "\n")
        );
    }

    #[test]
    fn documented_commands_and_options_remain_parseable() {
        let invocations = [
            vec![
                "koteli",
                "task",
                "create",
                "Refactor CLI",
                "--targets",
                "src/lib.rs,README.md",
                "--kind",
                "refactor",
                "--retry-limit",
                "2",
                "--timeout",
                "30",
                "--connect",
            ],
            vec!["koteli", "task", "list"],
            vec!["koteli", "task", "status", "task-placeholder"],
            vec!["koteli", "task", "cancel", "task-placeholder"],
            vec!["koteli", "task", "retry", "task-placeholder"],
            vec!["koteli", "agent", "list"],
            vec!["koteli", "agent", "inspect", "agent-placeholder"],
            vec!["koteli", "agent", "kill", "agent-placeholder"],
            vec![
                "koteli",
                "chat",
                "--provider",
                "mock",
                "--model",
                "offline",
                "--temperature",
                "0.2",
                "--root",
                ".",
                "--workers",
                "2",
            ],
            vec![
                "koteli",
                "start",
                "--workers",
                "2",
                "--llm-provider",
                "mock",
            ],
            vec!["koteli", "--output", "json", "status"],
            vec!["koteli", "trace", "task-placeholder"],
            vec!["koteli", "log", "task-placeholder"],
            vec!["koteli", "audit"],
            vec!["koteli", "audit", "--task", "task-placeholder", "--denied"],
            vec!["koteli", "metrics"],
            vec!["koteli", "config", "show"],
            vec!["koteli", "config", "validate"],
            vec!["koteli", "ask", "tidy it", "--interactive"],
            vec!["koteli", "conversation", "list"],
            vec!["koteli", "--output", "json", "conversation", "list"],
            vec!["koteli", "chat", "--resume", "c1"],
            vec![
                "koteli",
                "chat",
                "--resume",
                "c1",
                "--allow-destructive",
                "--root",
                ".",
            ],
        ];

        for invocation in invocations {
            assert!(
                Cli::try_parse_from(&invocation).is_ok(),
                "documented invocation stopped parsing: {invocation:?}"
            );
        }
    }

    /// A resumed chat runs in the daemon, on its provider: the in-process
    /// chat's provider options would be silently ignored, so they are refused.
    #[test]
    fn resuming_refuses_the_in_process_provider_options() {
        for option in [["--provider", "mock"], ["--model", "m"], ["--workers", "2"]] {
            let invocation = ["koteli", "chat", "--resume", "c1", option[0], option[1]];
            assert!(Cli::try_parse_from(invocation).is_err(), "{invocation:?}");
        }
    }

    /// `--yes` allows every prompt unasked; it cannot also ask.
    #[test]
    fn asking_interactively_refuses_yes() {
        let invocation = ["koteli", "ask", "tidy it", "--interactive", "--yes"];
        assert!(Cli::try_parse_from(invocation).is_err());
    }

    #[test]
    fn unknown_output_format_is_invalid_input() {
        let error = Cli::try_parse_from(["koteli", "--output", "xml", "status"])
            .err()
            .expect("xml must not be an accepted output format");

        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
        assert_eq!(error.exit_code(), 2);
    }
}
