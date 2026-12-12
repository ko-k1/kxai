//! What an extension adds, as `extension.list`, `/plugins`, and
//! `koteli-cli extension add` show it (I-097 S3, ADR-0023 decisions 1–4):
//! each skill, each server's whole command line and whether a turn gets
//! it, and the parts koteli does not load.

use koteli_infrastructure::extensions::{Extension, ExtensionServer, InstalledExtensions};
use koteli_infrastructure::mcp::McpServerEntry;
use koteli_protocol::{
    EXTENSION_DISABLED, EXTENSION_ENABLED, EXTENSION_SERVER_OFFERED, EXTENSION_SKIPPED,
    ExtensionListResult, ExtensionSkillSummary, ExtensionSummary, McpServerSummary,
};

/// The listing of `installed`, each loaded extension's servers standing as
/// `servers` says (D44).
pub fn listing(
    installed: &InstalledExtensions,
    servers: &[ExtensionServer],
) -> ExtensionListResult {
    ExtensionListResult {
        extensions: installed
            .extensions
            .iter()
            .map(|extension| summary(extension, Some(servers)))
            .collect(),
        error: installed.error.clone(),
    }
}

/// What `extension` adds, before it is installed: each skill, and each
/// server's command line as it will run.
pub fn preview(extension: &Extension) -> ExtensionSummary {
    summary(extension, None)
}

fn summary(extension: &Extension, standing: Option<&[ExtensionServer]>) -> ExtensionSummary {
    let mut summary = ExtensionSummary {
        name: extension.name.clone(),
        state: EXTENSION_ENABLED.into(),
        version: extension.version.clone(),
        description: extension.description.clone(),
        source: extension.source.clone(),
        commit: extension.commit.clone(),
        skills: Vec::new(),
        servers: Vec::new(),
        not_loaded: extension.not_loaded.clone(),
        reason: None,
    };
    if let Some(error) = &extension.error {
        summary.state = EXTENSION_SKIPPED.into();
        summary.reason = Some(error.clone());
        return summary;
    }
    if !extension.enabled {
        summary.state = EXTENSION_DISABLED.into();
    }
    if let Some(folder) = extension.skills_folder() {
        let (skills, _) = crate::skills::skills_in(&folder);
        summary.skills = skills
            .into_iter()
            .map(|skill| ExtensionSkillSummary {
                name: skill.name,
                description: skill.description,
            })
            .collect();
    }
    for entry in &extension.servers {
        let (state, reason) = if !extension.enabled {
            (EXTENSION_DISABLED, None)
        } else {
            let taken_by = standing.and_then(|servers| {
                servers
                    .iter()
                    .find(|server| {
                        server.extension == extension.name && server.entry.name == entry.name
                    })
                    .and_then(|server| server.taken_by.as_ref())
            });
            match taken_by {
                Some(holder) => (EXTENSION_SKIPPED, Some(holder.reason(&entry.name))),
                None => (EXTENSION_SERVER_OFFERED, None),
            }
        };
        summary.servers.push(server(entry, state, reason));
    }
    summary
        .servers
        .extend(
            extension
                .skipped_servers
                .iter()
                .map(|(name, reason)| McpServerSummary {
                    name: name.clone(),
                    command: String::new(),
                    state: EXTENSION_SKIPPED.into(),
                    source: None,
                    args: Vec::new(),
                    env: Default::default(),
                    cwd: None,
                    tools: Vec::new(),
                    reason: Some(reason.clone()),
                }),
        );
    summary.servers.sort_by(|a, b| a.name.cmp(&b.name));
    summary
}

fn server(entry: &McpServerEntry, state: &str, reason: Option<String>) -> McpServerSummary {
    McpServerSummary {
        name: entry.name.clone(),
        command: entry.config.command.clone(),
        state: state.into(),
        source: None,
        args: entry.config.args.clone(),
        env: entry.config.env.clone(),
        cwd: entry
            .config
            .cwd
            .as_ref()
            .map(|cwd| cwd.to_string_lossy().into_owned()),
        tools: Vec::new(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use koteli_infrastructure::extensions::{extension_servers, installed, set_enabled};
    use tempfile::TempDir;

    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn extension(home: &Path, name: &str, servers: &str) {
        let folder = home.join("extensions").join(name);
        write(
            &folder.join(".claude-plugin/plugin.json"),
            &format!(r#"{{"name": "{name}", "version": "0.1.0", "commands": "./c"}}"#),
        );
        write(
            &folder.join("skills/release-notes/SKILL.md"),
            "---\nname: release-notes\ndescription: How a release entry is written.\n---\nSteps.\n",
        );
        write(&folder.join(".mcp.json"), servers);
    }

    #[test]
    fn the_listing_shows_each_skill_and_each_servers_command_line_and_standing() {
        let home = TempDir::new().unwrap();
        extension(
            home.path(),
            "release-tools",
            r#"{"mcpServers": {
                "release-info": {"command": "python3", "args": ["${CLAUDE_PLUGIN_ROOT}/s.py"]},
                "docs": {"command": "docs-mcp"},
                "web": {"type": "http", "url": "https://example.invalid"}
            }}"#,
        );
        extension(
            home.path(),
            "off",
            r#"{"mcpServers": {"x": {"command": "x"}}}"#,
        );
        set_enabled(home.path(), "off", false).unwrap();
        write(
            &home
                .path()
                .join("extensions/broken/.claude-plugin/plugin.json"),
            "{",
        );
        let read = installed(home.path());
        let servers = extension_servers(&read, &["docs".to_owned()].into());

        let listing = listing(&read, &servers);

        let root = home.path().join("extensions/release-tools");
        assert_eq!(
            listing.lines(),
            [
                "Extensions:".to_owned(),
                "  broken (skipped)".to_owned(),
                "    .claude-plugin/plugin.json is not valid JSON: EOF while parsing an object at line 1 column 1".to_owned(),
                "  off 0.1.0 (disabled)".to_owned(),
                "    skill release-notes — How a release entry is written.".to_owned(),
                "    server x (disabled): x".to_owned(),
                "    not loaded: commands".to_owned(),
                "  release-tools 0.1.0 (enabled)".to_owned(),
                "    skill release-notes — How a release entry is written.".to_owned(),
                "    server docs (skipped): docs-mcp — your [mcp_servers.docs] is used instead".to_owned(),
                format!("    server release-info (offered): python3 {}", root.join("s.py").display()),
                "    server web (skipped) — only a server started by a command (stdio) is run".to_owned(),
                "    not loaded: commands".to_owned(),
            ]
        );
    }

    #[test]
    fn a_preview_offers_every_server_it_can_run() {
        let home = TempDir::new().unwrap();
        extension(
            home.path(),
            "release-tools",
            r#"{"mcpServers": {"docs": {"command": "docs-mcp"}}}"#,
        );
        let read = installed(home.path());

        let preview = preview(&read.extensions[0]);

        assert_eq!(preview.state, EXTENSION_ENABLED);
        assert_eq!(preview.servers[0].state, EXTENSION_SERVER_OFFERED);
        assert_eq!(preview.skills[0].name, "release-notes");
    }
}
