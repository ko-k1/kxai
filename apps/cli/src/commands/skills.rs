//! `koteli-cli skills`, `/skills`, and the skill a `/<name>` line runs
//! (I-095 S3, ADR-0020).

use std::io::Write;

use clap::Subcommand;
use koteli_protocol::{HiddenSkillSummary, SkillSummary, SkillsListResult, SkippedSkillSummary};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, SkillsGateway};
use crate::output::format::{OutputFormat, write_json_line};

/// The chat commands of `koteli-cli chat`, which keep their names over a
/// skill's: each command the chat lists and each alias it takes, as a test
/// beside the list in `chat/render.rs` checks.
pub(crate) const CHAT_COMMANDS: &[&str] = &[
    "/help",
    "/undo",
    "/thinking",
    "/details",
    "/memory",
    "/skills",
    "/mcp",
    "/plugins",
    "/fork",
    "/btw",
    "/exit",
    "/quit",
];

#[derive(Subcommand)]
pub enum SkillsCommand {
    /// List the skills a turn here finds, and those skipped or hidden
    List,
}

pub async fn handle_skills(command: SkillsCommand, output: OutputFormat) -> CliResult<()> {
    match command {
        SkillsCommand::List => {
            let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
            let mut stdout = std::io::stdout().lock();
            print_skills(&gateway, output, &mut stdout).await
        }
    }
}

async fn print_skills(
    gateway: &impl SkillsGateway,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let listing = gateway.skills().await?;
    match format {
        OutputFormat::Json => {
            // WHY `kind`: one line per entry, told apart as `memory list`'s are.
            for skill in &listing.skills {
                write_json_line(output, &Line::Skill(skill))?;
            }
            for skipped in &listing.skipped {
                write_json_line(output, &Line::Skipped(skipped))?;
            }
            for hidden in &listing.hidden {
                write_json_line(output, &Line::Hidden(hidden))?;
            }
        }
        OutputFormat::Text => {
            writeln!(output, "{}", render(&listing, CHAT_COMMANDS)).map_err(CliError::internal)?;
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line<'a> {
    Skill(&'a SkillSummary),
    Skipped(&'a SkippedSkillSummary),
    Hidden(&'a HiddenSkillSummary),
}

/// The listing as `/skills` and `koteli-cli skills list` print it; a skill
/// whose name a command in `commands` has is marked as hidden by it.
pub(crate) fn render(listing: &SkillsListResult, commands: &[&str]) -> String {
    if listing.skills.is_empty() && listing.skipped.is_empty() && listing.hidden.is_empty() {
        return "No skills. Add a folder holding a SKILL.md to ~/.koteli/skills/, \
                ~/.agents/skills/, or the project's .agents/skills/."
            .into();
    }
    let mut lines = vec!["Skills (run one with /<name> <request>):".to_owned()];
    if listing.skills.is_empty() {
        lines.push("  (none)".into());
    }
    for skill in &listing.skills {
        let mut about = skill.scope.clone();
        if !skill.model_invocable {
            about.push_str(&format!(", only by /{}", skill.name));
        }
        let command = format!("/{}", skill.name);
        let shadowed = if commands.contains(&command.as_str()) {
            format!(" (the command {command} keeps the name)")
        } else {
            String::new()
        };
        lines.push(format!(
            "  {} ({about}): {}{shadowed}",
            skill.name, skill.description
        ));
        lines.push(format!("    {}", skill.folder));
    }
    if !listing.skipped.is_empty() {
        lines.push("Skipped:".into());
        for skipped in &listing.skipped {
            lines.push(format!("  {}: {}", skipped.path, skipped.reason));
        }
    }
    if !listing.hidden.is_empty() {
        lines.push("Hidden by another of the same name:".into());
        for hidden in &listing.hidden {
            lines.push(format!(
                "  {} ({}) at {}, by {}",
                hidden.name, hidden.scope, hidden.folder, hidden.by
            ));
        }
    }
    lines.join("\n")
}

/// What a chat does with a line (I-095 S3).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SkillLine {
    /// Not a skill's line: a message, or a command handled elsewhere.
    Message,
    /// Run this skill, which the daemon lists.
    Run(String),
    /// Print this instead: an unknown command, or the listing's failure.
    Answer(String),
}

/// Whether `line` runs a skill, asking the daemon which it has.
///
/// WHY ask first: a typo is answered as one, not sent as a turn the
/// daemon refuses.
pub(crate) async fn classify(gateway: &impl SkillsGateway, line: &str) -> SkillLine {
    let Some(skill) = skill_of(line, CHAT_COMMANDS) else {
        return SkillLine::Message;
    };
    match gateway.skills().await {
        Ok(listing) if listing.skills.iter().any(|found| found.name == skill) => {
            SkillLine::Run(skill)
        }
        Ok(_) => SkillLine::Answer(format!("Unknown command: {line}. Try /help.")),
        Err(error) => SkillLine::Answer(format!("Cannot run a skill: {error}")),
    }
}

/// The skill `line` runs: `/<name>` or `/<name> <request>`, with a name a
/// skill can have that no command in `commands` has.
///
/// WHY the name's own rule: a message such as `/etc/hosts is wrong` stays a
/// message.
pub(crate) fn skill_of(line: &str, commands: &[&str]) -> Option<String> {
    let rest = line.strip_prefix('/')?;
    let name = rest.split(char::is_whitespace).next()?;
    let valid = !name.is_empty()
        && name.chars().count() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--");
    (valid && !commands.contains(&line.split(char::is_whitespace).next()?)).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    fn listing() -> SkillsListResult {
        SkillsListResult {
            skills: vec![
                SkillSummary {
                    name: "release".into(),
                    scope: "user".into(),
                    folder: "/home/u/.agents/skills/release".into(),
                    description: "Prepares a release.".into(),
                    model_invocable: true,
                },
                SkillSummary {
                    name: "memory".into(),
                    scope: "project".into(),
                    folder: "/p/.agents/skills/memory".into(),
                    description: "Notes.".into(),
                    model_invocable: false,
                },
            ],
            skipped: vec![SkippedSkillSummary {
                path: "/p/.agents/skills/broken/SKILL.md".into(),
                reason: "no `description` in its frontmatter".into(),
            }],
            hidden: vec![HiddenSkillSummary {
                name: "release".into(),
                scope: "project".into(),
                folder: "/p/.agents/skills/release".into(),
                by: "/home/u/.agents/skills/release".into(),
            }],
        }
    }

    struct Listing(SkillsListResult);

    #[async_trait]
    impl SkillsGateway for Listing {
        async fn skills(&self) -> CliResult<SkillsListResult> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn a_line_runs_a_skill_only_by_a_skills_name_no_command_has() {
        for (line, skill) in [
            ("/release 0.2.0", Some("release")),
            ("/release", Some("release")),
            ("/add-command  count", Some("add-command")),
            ("/help", None),
            ("/memory remove 1", None),
            ("/etc/hosts is wrong", None),
            ("/Release", None),
            ("/ release", None),
            ("/re--lease", None),
            ("/-x", None),
            ("release", None),
            ("/", None),
        ] {
            assert_eq!(skill_of(line, CHAT_COMMANDS).as_deref(), skill, "{line:?}");
        }
    }

    #[test]
    fn the_listing_shows_each_skill_its_folder_and_each_skipped_or_hidden_one() {
        let text = render(&listing(), CHAT_COMMANDS);

        assert_eq!(
            text,
            "Skills (run one with /<name> <request>):\n\
             \x20 release (user): Prepares a release.\n\
             \x20   /home/u/.agents/skills/release\n\
             \x20 memory (project, only by /memory): Notes. (the command /memory keeps the name)\n\
             \x20   /p/.agents/skills/memory\n\
             Skipped:\n\
             \x20 /p/.agents/skills/broken/SKILL.md: no `description` in its frontmatter\n\
             Hidden by another of the same name:\n\
             \x20 release (project) at /p/.agents/skills/release, by /home/u/.agents/skills/release"
        );
        assert!(
            render(&SkillsListResult::default(), CHAT_COMMANDS)
                .starts_with("No skills. Add a folder")
        );
    }

    #[tokio::test]
    async fn a_line_runs_a_listed_skill_and_another_name_is_an_unknown_command() {
        let gateway = Listing(listing());
        assert_eq!(
            classify(&gateway, "/release 0.2.0").await,
            SkillLine::Run("release".into())
        );
        assert_eq!(
            classify(&gateway, "/deploy now").await,
            SkillLine::Answer("Unknown command: /deploy now. Try /help.".into())
        );
        assert_eq!(
            classify(&gateway, "fix the parser").await,
            SkillLine::Message
        );
        assert_eq!(
            classify(&gateway, "/etc/hosts is wrong").await,
            SkillLine::Message
        );
    }

    #[tokio::test]
    async fn json_prints_one_line_per_entry_with_its_kind() {
        let mut out = Vec::new();
        print_skills(&Listing(listing()), OutputFormat::Json, &mut out)
            .await
            .unwrap();

        let lines: Vec<serde_json::Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let kinds: Vec<&str> = lines
            .iter()
            .map(|line| line["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["skill", "skill", "skipped", "hidden"]);
        assert_eq!(lines[0]["name"], "release");
        assert_eq!(lines[1]["model_invocable"], false);
        assert_eq!(lines[2]["reason"], "no `description` in its frontmatter");
        assert_eq!(lines[3]["by"], "/home/u/.agents/skills/release");
    }
}
