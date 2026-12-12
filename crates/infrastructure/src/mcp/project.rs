//! A project's `.mcp.json` servers, each pending until the user approves it
//! (I-097 S2, [ADR-0023] decision 5, D47).
//!
//! The file arrives with a clone, so nothing it names starts until the user
//! approves that server's exact command line; the approval is kept outside
//! the project, under its runtime directory, as a hash, so no value is
//! copied and any change makes the server pending again.
//!
//! [ADR-0023]: ../../../../../docs/adr/0023-extensions-and-project-servers.md

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::config::{McpServerConfig, McpServerEntry, checked_entry, valid_name};
use crate::execution_store::{create_private_dir, project_runtime_dir};

/// The file a project names its servers in, as Claude Code reads it.
pub const PROJECT_FILE: &str = ".mcp.json";
/// What an extension's `.mcp.json` names its own folder by, as Claude
/// Code's plugins do (I-097 S3, ADR-0023 decision 1).
pub const PLUGIN_ROOT: &str = "${CLAUDE_PLUGIN_ROOT}";
/// The file under a project's runtime directory that keeps its approvals.
pub const APPROVALS_FILE: &str = "mcp-approvals.json";
/// The approvals file's format.
const SCHEMA_VERSION: u32 = 1;
/// The most of `.mcp.json` read.
///
/// WHY bounded: the file is the project's, read on every turn.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// The most of a refused name shown back.
const MAX_SHOWN_NAME: usize = 64;

/// One server as `.mcp.json` names it: the stdio fields; every other key is
/// ignored, `allow` among them (D47: a project cannot spare its own tools
/// the confirmation).
#[derive(Deserialize)]
struct FileServer {
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    cwd: Option<PathBuf>,
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
}

/// What a project's `.mcp.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFile {
    /// Each server koteli can run, checked as a `[mcp_servers]` entry is, in
    /// name order; none of them allowed any tool.
    pub servers: Vec<McpServerEntry>,
    /// Each server it names that koteli cannot run, its name shown safely,
    /// with why.
    pub skipped: Vec<(String, String)>,
    /// Why the file was not read at all, when it was not.
    pub error: Option<String>,
}

/// Read `project_root/.mcp.json`; nothing when there is none.
pub fn read_project_file(project_root: &Path) -> ProjectFile {
    read_server_file(project_root, None)
}

/// Read `folder/.mcp.json`, with `${CLAUDE_PLUGIN_ROOT}` in a server's
/// command, arguments, `env` values, and `cwd` read as `plugin_root` when
/// one is given; nothing when there is no file.
///
/// WHY one reader for a project's file and an extension's: both are the
/// `{"mcpServers": …}` file Claude Code reads, and an extension's servers
/// must meet the same checks (I-097 S3, ADR-0023 decision 5).
pub fn read_server_file(folder: &Path, plugin_root: Option<&Path>) -> ProjectFile {
    let path = folder.join(PROJECT_FILE);
    let refused = |error: String| ProjectFile {
        error: Some(error),
        ..ProjectFile::default()
    };
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ProjectFile::default();
        }
        Err(error) => return refused(format!("{PROJECT_FILE} could not be read: {error}")),
    };
    if metadata.len() > MAX_FILE_BYTES {
        return refused(format!(
            "{PROJECT_FILE} is larger than {} KiB",
            MAX_FILE_BYTES / 1024
        ));
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => return refused(format!("{PROJECT_FILE} could not be read: {error}")),
    };
    parse_server_file(&text, plugin_root)
}

/// The servers of a project's `.mcp.json` text.
pub fn parse_project_file(text: &str) -> ProjectFile {
    parse_server_file(text, None)
}

/// The servers of a `.mcp.json`'s text, `${CLAUDE_PLUGIN_ROOT}` read as
/// `plugin_root` when one is given.
pub fn parse_server_file(text: &str, plugin_root: Option<&Path>) -> ProjectFile {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return ProjectFile {
                error: Some(format!("{PROJECT_FILE} is not valid JSON: {error}")),
                ..ProjectFile::default()
            };
        }
    };
    let Value::Object(top) = &value else {
        return ProjectFile {
            error: Some(format!("{PROJECT_FILE} is not a JSON object")),
            ..ProjectFile::default()
        };
    };
    let servers = match top.get("mcpServers") {
        // WHY a plugin's file may be the servers alone: Claude Code reads a
        // plugin's `.mcp.json` either way; a project's names them under
        // `mcpServers` (I-097 S3).
        None if plugin_root.is_some() => top.clone(),
        None => serde_json::Map::new(),
        Some(Value::Object(servers)) => servers.clone(),
        Some(_) => {
            return ProjectFile {
                error: Some(format!("{PROJECT_FILE}: `mcpServers` is not an object")),
                ..ProjectFile::default()
            };
        }
    };
    let mut file = ProjectFile::default();
    // WHY sorted: a server's place in `/mcp` and in the request must not
    // depend on the file's key order.
    let sorted: BTreeMap<String, Value> = servers.into_iter().collect();
    for (name, value) in sorted {
        if !valid_name(&name) {
            file.skipped.push((
                shown_name(&name),
                "a name is letters, digits, '_', and '-', at most 48 characters".into(),
            ));
            continue;
        }
        match project_entry(name.clone(), value, plugin_root) {
            Ok(entry) => file.servers.push(entry),
            // WHY escaped: a reason can quote the file's text, an env name
            // say, and it is printed on the user's terminal.
            Err(reason) => file.skipped.push((name, shown_text(&reason))),
        }
    }
    file
}

fn project_entry(
    name: String,
    value: Value,
    plugin_root: Option<&Path>,
) -> Result<McpServerEntry, String> {
    let server: FileServer =
        serde_json::from_value(value).map_err(|error| format!("not a server entry: {error}"))?;
    if server.url.is_some() || server.kind.as_deref().is_some_and(|kind| kind != "stdio") {
        return Err("only a server started by a command (stdio) is run".into());
    }
    let command = server
        .command
        .ok_or_else(|| "it names no command".to_owned())?;
    // WHY before the checks: `${CLAUDE_PLUGIN_ROOT}/server` is an absolute
    // path once read, and only then can it be checked as one.
    let root = |text: String| match plugin_root {
        Some(root) => text.replace(PLUGIN_ROOT, &root.to_string_lossy()),
        None => text,
    };
    checked_entry(
        name,
        McpServerConfig {
            command: root(command),
            args: server.args.into_iter().map(root).collect(),
            env: server
                .env
                .into_iter()
                .map(|(key, value)| (key, root(value)))
                .collect(),
            cwd: server
                .cwd
                .map(|cwd| PathBuf::from(root(cwd.to_string_lossy().into_owned()))),
            timeout: None,
            enabled: None,
            // WHY empty whatever the file says: every call of a project's
            // server is confirmed (D47).
            allow: Vec::new(),
        },
    )
}

/// A name the file gave, safe to print: control characters escaped, cut
/// short.
/// `text` with each character a terminal would act on or hide escaped.
fn shown_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            let escaped: String = c.escape_debug().collect();
            if c.is_control() || escaped.starts_with("\\u{") {
                escaped
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn shown_name(name: &str) -> String {
    let escaped: String = name.escape_debug().collect();
    if escaped.chars().count() <= MAX_SHOWN_NAME {
        escaped
    } else {
        format!(
            "{}…",
            escaped.chars().take(MAX_SHOWN_NAME).collect::<String>()
        )
    }
}

/// The first part of the text an approval key hashes; a new text gets a new
/// one, which makes every approval pending again.
const APPROVAL_TEXT_VERSION: &str = "koteli-mcp-approval/1";

/// The key an approval keeps for `entry`: a hash of its command, arguments,
/// `env`, and `cwd`, so a change to any of them makes it pending again, and
/// the approvals file holds none of their values.
pub fn approval_key(entry: &McpServerEntry) -> String {
    let config = &entry.config;
    // WHY an array, `env` as pairs: serde_json orders an object's keys by
    // a feature another crate of a build may turn on, so the daemon and
    // `koteli-cli chat`, built apart, hashed different texts for one server.
    let env: Vec<[&String; 2]> = config.env.iter().map(|(key, value)| [key, value]).collect();
    let cwd = config.cwd.as_ref().map(|cwd| cwd.to_string_lossy());
    let canonical =
        serde_json::json!([APPROVAL_TEXT_VERSION, config.command, config.args, env, cwd]);
    blake3::hash(canonical.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Why an approval could not be read or kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalStoreError {
    #[error("the approvals in {path} could not be read: {reason}")]
    Unreadable { path: PathBuf, reason: String },
    #[error("the approvals in {path} could not be written: {reason}")]
    Unwritable { path: PathBuf, reason: String },
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalsFile {
    schema_version: u32,
    /// Each approved server's name and [`approval_key`].
    #[serde(default)]
    approved: BTreeMap<String, String>,
}

/// The approvals of one project's servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectApprovals {
    path: PathBuf,
}

impl ProjectApprovals {
    /// Approvals kept in `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The approvals for `project_root` inside the user's `koteli_home`.
    pub fn for_project(koteli_home: &Path, project_root: &Path) -> Self {
        Self::new(project_runtime_dir(koteli_home, project_root).join(APPROVALS_FILE))
    }

    /// Where they are kept.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Each approved server's name and key; none when nothing was approved.
    pub fn load(&self) -> Result<BTreeMap<String, String>, ApprovalStoreError> {
        let unreadable = |reason: String| ApprovalStoreError::Unreadable {
            path: self.path.clone(),
            reason,
        };
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(unreadable(error.to_string())),
        };
        let file: ApprovalsFile =
            serde_json::from_str(&text).map_err(|error| unreadable(error.to_string()))?;
        // WHY refused: a newer format may mean something this daemon cannot
        // read, and a misread approval would start a program.
        if file.schema_version != SCHEMA_VERSION {
            return Err(unreadable(format!(
                "schema_version {} is not {SCHEMA_VERSION}",
                file.schema_version
            )));
        }
        Ok(file.approved)
    }

    /// Approve `name` for `key`; false when it already was.
    pub fn approve(&self, name: &str, key: &str) -> Result<bool, ApprovalStoreError> {
        let mut approved = self.load()?;
        if approved.get(name).is_some_and(|kept| kept == key) {
            return Ok(false);
        }
        approved.insert(name.to_owned(), key.to_owned());
        self.save(approved)?;
        Ok(true)
    }

    /// Take `name`'s approval back; false when it had none.
    pub fn revoke(&self, name: &str) -> Result<bool, ApprovalStoreError> {
        let mut approved = self.load()?;
        if approved.remove(name).is_none() {
            return Ok(false);
        }
        self.save(approved)?;
        Ok(true)
    }

    fn save(&self, approved: BTreeMap<String, String>) -> Result<(), ApprovalStoreError> {
        let unwritable = |error: std::io::Error| ApprovalStoreError::Unwritable {
            path: self.path.clone(),
            reason: error.to_string(),
        };
        let directory = self
            .path
            .parent()
            .ok_or_else(|| unwritable(std::io::Error::other("it has no directory")))?;
        create_private_dir(directory).map_err(unwritable)?;
        let mut contents = serde_json::to_vec_pretty(&ApprovalsFile {
            schema_version: SCHEMA_VERSION,
            approved,
        })
        .map_err(|error| unwritable(std::io::Error::other(error)))?;
        contents.push(b'\n');
        // WHY a temporary file renamed over it: a crash mid-write must leave
        // the old approvals or the new, never a torn file that refuses all.
        let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(unwritable)?;
        temporary.write_all(&contents).map_err(unwritable)?;
        temporary.as_file().sync_all().map_err(unwritable)?;
        temporary
            .persist(&self.path)
            .map_err(|error| unwritable(error.error))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn names(file: &ProjectFile) -> Vec<&str> {
        file.servers
            .iter()
            .map(|entry| entry.name.as_str())
            .collect()
    }

    #[test]
    fn a_projects_stdio_servers_are_read_and_its_allow_never_is() {
        let file = parse_project_file(
            r#"{"mcpServers": {
                "release-info": {"command": "python3", "args": ["s.py"], "env": {"A": "1"},
                                 "allow": ["codename"], "type": "stdio"},
                "docs": {"command": "/usr/bin/docs", "cwd": "tools"}
            }}"#,
        );

        assert_eq!(file.error, None);
        assert_eq!(file.skipped, Vec::<(String, String)>::new());
        assert_eq!(names(&file), ["docs", "release-info"], "in name order");
        let release = &file.servers[1];
        assert_eq!(release.config.args, ["s.py"]);
        assert_eq!(release.config.env.get("A").map(String::as_str), Some("1"));
        assert!(
            release.config.allow.is_empty(),
            "the file's allow is never read"
        );
        assert!(!release.allows("codename"));
        assert_eq!(
            file.servers[0].cwd(Path::new("/p")),
            PathBuf::from("/p/tools")
        );
    }

    #[test]
    fn a_server_koteli_cannot_run_is_skipped_with_why_and_the_rest_are_read() {
        let file = parse_project_file(
            r#"{"mcpServers": {
                "web": {"type": "http", "url": "https://example.invalid/mcp"},
                "sse": {"url": "https://example.invalid/sse"},
                "none": {"args": ["x"]},
                "relative": {"command": "./bin/server"},
                "escape": {"command": "x", "cwd": "../elsewhere"},
                "envkey": {"command": "x", "env": {"A=\u001b[2J": "v"}},
                "bad name\u001b[2J": {"command": "x"},
                "list": ["not", "an", "entry"],
                "ok": {"command": "x"}
            }}"#,
        );

        assert_eq!(names(&file), ["ok"]);
        let reason = |name: &str| {
            file.skipped
                .iter()
                .find(|(skipped, _)| skipped == name)
                .map(|(_, reason)| reason.clone())
                .unwrap_or_else(|| panic!("{name} not skipped: {:?}", file.skipped))
        };
        assert!(reason("web").contains("stdio"));
        assert!(reason("sse").contains("stdio"));
        assert!(reason("none").contains("no command"));
        assert!(reason("relative").contains("found on PATH"));
        assert!(reason("escape").contains("under the project root"));
        assert!(reason("list").contains("not a server entry"));
        assert_eq!(
            reason("envkey"),
            "env name `A=\\u{1b}[2J` is empty or holds '=' or NUL",
            "the file's text in a reason is shown escaped"
        );
        assert!(
            reason("bad name\\u{1b}[2J").contains("letters, digits"),
            "a control character is shown escaped: {:?}",
            file.skipped
        );
    }

    #[test]
    fn a_plugins_root_is_read_as_its_folder_and_a_projects_file_keeps_the_text() {
        let text = r#"{"mcpServers": {"release-info": {
            "command": "${CLAUDE_PLUGIN_ROOT}/bin/server",
            "args": ["${CLAUDE_PLUGIN_ROOT}/s.py", "--plain"],
            "env": {"DATA": "${CLAUDE_PLUGIN_ROOT}/data"},
            "cwd": "${CLAUDE_PLUGIN_ROOT}"
        }}}"#;

        let plugin = parse_server_file(text, Some(Path::new("/home/u/.koteli/extensions/rt")));
        assert_eq!(plugin.error, None);
        assert_eq!(plugin.skipped, Vec::<(String, String)>::new());
        let config = &plugin.servers[0].config;
        assert_eq!(config.command, "/home/u/.koteli/extensions/rt/bin/server");
        assert_eq!(
            config.args,
            ["/home/u/.koteli/extensions/rt/s.py", "--plain"]
        );
        assert_eq!(config.env["DATA"], "/home/u/.koteli/extensions/rt/data");
        assert_eq!(
            config.cwd.as_deref(),
            Some(Path::new("/home/u/.koteli/extensions/rt"))
        );

        let bare = parse_server_file(
            r#"{"release-info": {"command": "${CLAUDE_PLUGIN_ROOT}/bin/server"}}"#,
            Some(Path::new("/x")),
        );
        assert_eq!(
            bare.servers[0].config.command, "/x/bin/server",
            "a plugin's file may be the servers alone"
        );
        assert_eq!(
            parse_project_file(r#"{"release-info": {"command": "server"}}"#),
            ProjectFile::default(),
            "a project's names them under mcpServers"
        );

        let project = parse_project_file(text);
        assert_eq!(
            project.servers,
            Vec::new(),
            "a project names no plugin root"
        );
        assert!(
            project.skipped[0].1.contains("found on PATH"),
            "{:?}",
            project.skipped
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_names_none_and_says_why() {
        for (text, why) in [
            ("{", "not valid JSON"),
            (r#"{"mcpServers": []}"#, "not an object"),
            ("[]", "not a JSON object"),
        ] {
            let file = parse_project_file(text);
            assert!(file.servers.is_empty(), "{text}");
            assert!(
                file.error
                    .as_deref()
                    .is_some_and(|error| error.contains(why)),
                "{text}: {:?}",
                file.error
            );
        }
        assert_eq!(parse_project_file("{}"), ProjectFile::default());

        let project = TempDir::new().unwrap();
        assert_eq!(read_project_file(project.path()), ProjectFile::default());
        std::fs::write(
            project.path().join(PROJECT_FILE),
            "x".repeat(MAX_FILE_BYTES as usize + 1),
        )
        .unwrap();
        assert!(
            read_project_file(project.path())
                .error
                .is_some_and(|error| error.contains("larger than"))
        );
    }

    /// WHY pinned to its bytes: the daemon and `koteli-cli chat` are built
    /// apart, and serde_json orders an object's keys by a feature another
    /// crate of a build may turn on; a key from a JSON object then differed
    /// between them, and an approval made in one was pending in the other.
    #[test]
    fn an_approval_key_hashes_a_fixed_text_whatever_the_build() {
        let entry = McpServerEntry {
            name: "release-info".into(),
            config: McpServerConfig {
                command: "python3".into(),
                args: vec!["a.py".into(), "--log".into()],
                env: [
                    ("B".to_owned(), "2".to_owned()),
                    ("A".to_owned(), "1".to_owned()),
                ]
                .into(),
                cwd: Some("tools".into()),
                timeout: None,
                enabled: None,
                allow: Vec::new(),
            },
        };
        let text =
            r#"["koteli-mcp-approval/1","python3",["a.py","--log"],[["A","1"],["B","2"]],"tools"]"#;
        assert_eq!(
            approval_key(&entry),
            blake3::hash(text.as_bytes()).to_hex().to_string()
        );
    }

    #[test]
    fn an_approval_key_changes_with_each_part_of_the_command_line() {
        let entry = |text: &str| parse_project_file(text).servers.remove(0);
        let base = entry(r#"{"mcpServers": {"s": {"command": "x", "args": ["a"]}}}"#);
        let same =
            entry(r#"{"mcpServers": {"s": {"args": ["a"], "command": "x", "allow": ["t"]}}}"#);
        assert_eq!(
            approval_key(&base),
            approval_key(&same),
            "key order and allow do not count"
        );
        for changed in [
            r#"{"mcpServers": {"s": {"command": "y", "args": ["a"]}}}"#,
            r#"{"mcpServers": {"s": {"command": "x", "args": ["b"]}}}"#,
            r#"{"mcpServers": {"s": {"command": "x", "args": ["a"], "env": {"K": "v"}}}}"#,
            r#"{"mcpServers": {"s": {"command": "x", "args": ["a"], "cwd": "sub"}}}"#,
        ] {
            assert_ne!(
                approval_key(&base),
                approval_key(&entry(changed)),
                "{changed}"
            );
        }
    }

    #[test]
    fn approvals_are_kept_revoked_and_a_newer_format_is_refused() {
        let home = TempDir::new().unwrap();
        let approvals = ProjectApprovals::for_project(home.path(), Path::new("/work/project"));
        assert!(approvals.path().starts_with(home.path().join("runtime")));
        assert_eq!(approvals.load().unwrap(), BTreeMap::new());

        assert!(approvals.approve("release-info", "k1").unwrap());
        assert!(!approvals.approve("release-info", "k1").unwrap(), "already");
        assert!(
            approvals.approve("release-info", "k2").unwrap(),
            "a new key"
        );
        assert_eq!(
            approvals.load().unwrap(),
            BTreeMap::from([("release-info".to_owned(), "k2".to_owned())])
        );
        let kept = std::fs::read_to_string(approvals.path()).unwrap();
        assert!(kept.contains("\"schema_version\": 1"), "{kept}");

        assert!(approvals.revoke("release-info").unwrap());
        assert!(!approvals.revoke("release-info").unwrap(), "had none");
        assert_eq!(approvals.load().unwrap(), BTreeMap::new());

        std::fs::write(
            approvals.path(),
            r#"{"schema_version": 2, "approved": {"s": "k"}}"#,
        )
        .unwrap();
        assert!(matches!(
            approvals.load(),
            Err(ApprovalStoreError::Unreadable { reason, .. }) if reason.contains("schema_version 2")
        ));
        std::fs::write(approvals.path(), "{").unwrap();
        assert!(
            approvals.load().is_err(),
            "a torn file is refused, not read as none"
        );
        assert!(approvals.approve("s", "k").is_err(), "and not overwritten");
    }
}
