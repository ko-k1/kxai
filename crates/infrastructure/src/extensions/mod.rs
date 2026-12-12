//! Extensions (I-097 S3, [ADR-0023] decisions 1–4): Claude Code plugin
//! folders the user installs in `~/.koteli/extensions/<name>/`, read for
//! their `skills/` and the servers in their `.mcp.json`, nothing of them
//! running inside koteli.
//!
//! WHY read anew for each turn, as skills are: an install, a removal, or a
//! switch then changes the next turn with no restart (D45).
//!
//! WHY a broken extension is skipped and the daemon goes on: an extension
//! arrives from elsewhere, where a malformed entry in `koteli.toml`, the
//! user's own text, stops the daemon at start (D45).
//!
//! [ADR-0023]: ../../../../docs/adr/0023-extensions-and-project-servers.md

mod install;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mcp::{McpServerEntry, read_server_file};

pub use install::{StagedExtension, remove, set_enabled, stage};

/// The folder under the koteli home holding one folder per extension.
pub const EXTENSIONS_DIR: &str = "extensions";
/// The file under the koteli home keeping each extension's source, commit,
/// and whether it is enabled.
pub const EXTENSIONS_FILE: &str = "extensions.toml";
/// The file in `extensions/` whose lock `add`, `remove`, `enable`, and
/// `disable` hold while they read, change, and write the records (I-097
/// S5); a name starting with `.` is never read as an extension.
const LOCK_FILE: &str = ".lock";
/// The file that makes a folder a Claude Code plugin.
pub const MANIFEST: &str = ".claude-plugin/plugin.json";
/// The folder of an extension's skills.
pub const SKILLS_DIR: &str = "skills";
/// The records file's format.
const SCHEMA_VERSION: u32 = 1;
/// The most of `plugin.json` read.
///
/// WHY bounded: it arrives from elsewhere and is read on every turn.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_NAME_CHARS: usize = 64;
/// The most of a manifest's description or version shown.
const MAX_SHOWN_CHARS: usize = 512;

/// The parts of a Claude Code plugin koteli does not load, by the folder or
/// file that holds them, and by the `plugin.json` key that names them, each
/// with how `extension list` names it (ADR-0023 decision 1).
const NOT_LOADED: [(&str, &str, &str); 6] = [
    ("commands", "commands", "commands"),
    ("agents", "agents", "agents"),
    ("hooks", "hooks", "hooks"),
    ("output-styles", "outputStyles", "output styles"),
    (".lsp.json", "lspServers", "LSP servers"),
    ("", "mcpServers", "servers named in plugin.json"),
];

/// Why an extension could not be installed, removed, or switched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtensionError {
    #[error("{0}")]
    NotAPlugin(String),
    #[error(
        "an extension named `{0}` is installed already; remove it first with `koteli-cli extension remove {0}`"
    )]
    AlreadyInstalled(String),
    #[error("no extension named `{0}` is installed")]
    NotInstalled(String),
    #[error("{0}")]
    Source(String),
    #[error("{path}: {reason}")]
    Io { path: PathBuf, reason: String },
    #[error("{path} could not be read: {reason}")]
    Records { path: PathBuf, reason: String },
}

impl ExtensionError {
    fn io(path: &Path, error: impl std::fmt::Display) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }
}

/// One extension, as read from its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    /// Its name: its folder's, which its `plugin.json` names.
    pub name: String,
    /// The folder it was read from.
    pub folder: PathBuf,
    /// False when the user disabled it: nothing of it is loaded.
    pub enabled: bool,
    /// Where it was installed from, when koteli installed it.
    pub source: Option<String>,
    /// The commit a git source was pinned to.
    pub commit: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    /// Whether it has a `skills/` folder.
    pub has_skills: bool,
    /// The servers of its `.mcp.json`, `${CLAUDE_PLUGIN_ROOT}` read as its
    /// installed folder, none of them allowed any tool.
    pub servers: Vec<McpServerEntry>,
    /// Each server of its `.mcp.json` koteli cannot run, its name shown
    /// safely, with why.
    pub skipped_servers: Vec<(String, String)>,
    /// The parts it has that koteli does not load, as `extension list`
    /// names them.
    pub not_loaded: Vec<String>,
    /// Why nothing of it is loaded, when it is broken.
    pub error: Option<String>,
}

impl Extension {
    /// Whether its skills and servers reach a turn: enabled and readable.
    pub fn loaded(&self) -> bool {
        self.enabled && self.error.is_none()
    }

    /// The folder of its skills, when it has one.
    pub fn skills_folder(&self) -> Option<PathBuf> {
        self.has_skills.then(|| self.folder.join(SKILLS_DIR))
    }
}

/// The extensions installed in a koteli home, in name order, and why their
/// records could not be read, when they could not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledExtensions {
    pub extensions: Vec<Extension>,
    pub error: Option<String>,
}

impl InstalledExtensions {
    /// The extensions whose skills and servers reach a turn.
    pub fn loaded(&self) -> impl Iterator<Item = &Extension> {
        self.extensions
            .iter()
            .filter(|extension| extension.loaded())
    }
}

/// Every extension in `koteli_home/extensions/`, each read anew; none when
/// there is no such folder.
pub fn installed(koteli_home: &Path) -> InstalledExtensions {
    let dir = koteli_home.join(EXTENSIONS_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return InstalledExtensions::default();
        }
        Err(error) => {
            return InstalledExtensions {
                extensions: Vec::new(),
                error: Some(format!("{} could not be read: {error}", dir.display())),
            };
        }
    };
    let (records, records_error) = match ExtensionRecords::in_home(koteli_home).load() {
        Ok(records) => (records, None),
        Err(error) => (BTreeMap::new(), Some(error.to_string())),
    };
    // WHY a name starting with `.` is skipped: `add` stages a copy, and
    // `remove` moves a folder aside, under such a name.
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    let extensions = names
        .into_iter()
        .map(|name| {
            let folder = dir.join(&name);
            let mut extension = read_extension(&folder, &folder);
            if extension.error.is_none() && extension.name != name {
                extension.error = Some(format!(
                    "its {MANIFEST} names `{}`, not its folder's name",
                    extension.name
                ));
            }
            if !valid_name(&name) {
                extension.error = Some(format!(
                    "a name is letters, digits, '_', and '-', at most {MAX_NAME_CHARS} characters"
                ));
            }
            // WHY nothing loads then: a record may say it is disabled, and
            // a disabled extension must never start a server.
            if records_error.is_some() {
                extension.error = Some(format!(
                    "not loaded while ~/.koteli/{EXTENSIONS_FILE} cannot be read"
                ));
            }
            extension.name = shown(&name);
            if let Some(record) = records.get(&name) {
                extension.enabled = record.enabled;
                extension.source = record.source.clone();
                extension.commit = record.commit.clone();
            }
            extension
        })
        .collect();
    InstalledExtensions {
        extensions,
        error: records_error,
    }
}

/// The extension in `folder`, its servers' `${CLAUDE_PLUGIN_ROOT}` read as
/// `root`, where it is (or will be) installed; `error` says why it cannot
/// be loaded, when it cannot.
pub fn read_extension(folder: &Path, root: &Path) -> Extension {
    let mut extension = Extension {
        name: folder
            .file_name()
            .map(|name| shown(&name.to_string_lossy()))
            .unwrap_or_default(),
        folder: folder.to_path_buf(),
        enabled: true,
        source: None,
        commit: None,
        version: None,
        description: None,
        has_skills: false,
        servers: Vec::new(),
        skipped_servers: Vec::new(),
        not_loaded: Vec::new(),
        error: None,
    };
    let manifest = match read_manifest(folder) {
        Ok(manifest) => manifest,
        Err(reason) => {
            extension.error = Some(reason);
            return extension;
        }
    };
    extension.name = manifest.name;
    extension.version = manifest.version;
    extension.description = manifest.description;
    extension.not_loaded = NOT_LOADED
        .iter()
        .filter(|(path, key, _)| {
            (!path.is_empty() && folder.join(path).exists()) || manifest.keys.contains(*key)
        })
        .map(|(_, _, label)| (*label).to_owned())
        .collect();
    extension.has_skills = folder.join(SKILLS_DIR).is_dir();
    let servers = read_server_file(folder, Some(root));
    if let Some(error) = servers.error {
        extension.error = Some(error);
        return extension;
    }
    extension.servers = servers.servers;
    extension.skipped_servers = servers.skipped;
    extension
}

/// What `plugin.json` says of an extension.
struct Manifest {
    name: String,
    version: Option<String>,
    description: Option<String>,
    keys: BTreeSet<String>,
}

fn read_manifest(folder: &Path) -> Result<Manifest, String> {
    let path = folder.join(MANIFEST);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "not a Claude Code plugin folder: it has no {MANIFEST}"
            ));
        }
        Err(error) => return Err(format!("{MANIFEST} could not be read: {error}")),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("{MANIFEST} could not be read: {error}"))?;
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!(
            "{MANIFEST} is larger than {} KiB",
            MAX_MANIFEST_BYTES / 1024
        ));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{MANIFEST} is not valid JSON: {error}"))?;
    let Value::Object(fields) = value else {
        return Err(format!("{MANIFEST} is not a JSON object"));
    };
    let name = match fields.get("name") {
        Some(Value::String(name)) if valid_name(name) => name.clone(),
        Some(Value::String(name)) => {
            return Err(format!(
                "{MANIFEST} names `{}`: a name is letters, digits, '_', and '-', at most {MAX_NAME_CHARS} characters",
                shown(name)
            ));
        }
        _ => return Err(format!("{MANIFEST} names no extension (`name`)")),
    };
    let text_of = |key: &str| match fields.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(shown(text.trim())),
        _ => None,
    };
    Ok(Manifest {
        version: text_of("version"),
        description: text_of("description"),
        name,
        keys: fields.keys().cloned().collect(),
    })
}

/// Whether `name` can name an extension's folder.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `text` safe to print: each character a terminal would act on or hide
/// escaped, cut short.
///
/// WHY: the text arrives with the extension and is printed on the user's
/// terminal.
fn shown(text: &str) -> String {
    let escaped: String = text
        .chars()
        .map(|c| {
            let escaped: String = c.escape_debug().collect();
            if c.is_control() || escaped.starts_with("\\u{") {
                escaped
            } else {
                c.to_string()
            }
        })
        .collect();
    if escaped.chars().count() <= MAX_SHOWN_CHARS {
        escaped
    } else {
        format!(
            "{}…",
            escaped.chars().take(MAX_SHOWN_CHARS).collect::<String>()
        )
    }
}

/// Who holds a server's name instead of an extension (D44).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameHolder {
    /// The user's `[mcp_servers]` in `koteli.toml`.
    User,
    /// An extension earlier in name order.
    Extension(String),
}

impl NameHolder {
    /// Why the extension's server of `name` is skipped, in a line.
    pub fn reason(&self, name: &str) -> String {
        match self {
            Self::User => format!("your [mcp_servers.{name}] is used instead"),
            Self::Extension(other) => {
                format!("the extension `{other}`'s server of that name is used instead")
            }
        }
    }
}

/// One server of a loaded extension, and who holds its name instead, when
/// another does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionServer {
    pub extension: String,
    pub entry: McpServerEntry,
    pub taken_by: Option<NameHolder>,
}

/// The servers of `installed`'s loaded extensions, in name order: a name
/// the user's `[mcp_servers]` holds, or an extension earlier in name order,
/// is skipped, never renamed, so a skill that names its tool still finds
/// it (D44).
pub fn extension_servers(
    installed: &InstalledExtensions,
    user_names: &BTreeSet<String>,
) -> Vec<ExtensionServer> {
    let mut holders: BTreeMap<&str, &str> = BTreeMap::new();
    let mut servers = Vec::new();
    for extension in installed.loaded() {
        for entry in &extension.servers {
            let taken_by = if user_names.contains(&entry.name) {
                Some(NameHolder::User)
            } else if let Some(other) = holders.get(entry.name.as_str()) {
                Some(NameHolder::Extension((*other).to_owned()))
            } else {
                holders.insert(&entry.name, &extension.name);
                None
            };
            servers.push(ExtensionServer {
                extension: extension.name.clone(),
                entry: entry.clone(),
                taken_by,
            });
        }
    }
    servers
}

/// What `extensions.toml` keeps of one extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionRecord {
    /// The path or git URL it was installed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The commit a git source was pinned to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordsFile {
    schema_version: u32,
    #[serde(default)]
    extensions: BTreeMap<String, ExtensionRecord>,
}

/// `~/.koteli/extensions.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionRecords {
    path: PathBuf,
}

impl ExtensionRecords {
    /// The records in `koteli_home`.
    pub fn in_home(koteli_home: &Path) -> Self {
        Self {
            path: koteli_home.join(EXTENSIONS_FILE),
        }
    }

    /// Each extension's record; none when the file does not exist.
    pub fn load(&self) -> Result<BTreeMap<String, ExtensionRecord>, ExtensionError> {
        let unreadable = |reason: String| ExtensionError::Records {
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
        let file: RecordsFile =
            toml::from_str(&text).map_err(|error| unreadable(error.to_string()))?;
        // WHY refused: a newer format may mean something this koteli cannot
        // read, and a misread record could start a disabled extension.
        if file.schema_version != SCHEMA_VERSION {
            return Err(unreadable(format!(
                "schema_version {} is not {SCHEMA_VERSION}",
                file.schema_version
            )));
        }
        Ok(file.extensions)
    }

    /// Replace the file with `records`.
    pub fn save(&self, records: &BTreeMap<String, ExtensionRecord>) -> Result<(), ExtensionError> {
        let unwritable = |error: &dyn std::fmt::Display| ExtensionError::io(&self.path, error);
        let directory = self
            .path
            .parent()
            .ok_or_else(|| unwritable(&"it has no directory"))?;
        std::fs::create_dir_all(directory).map_err(|error| unwritable(&error))?;
        let body = toml::to_string(&RecordsFile {
            schema_version: SCHEMA_VERSION,
            extensions: records.clone(),
        })
        .map_err(|error| unwritable(&error))?;
        let contents = format!(
            "# The extensions in ~/.koteli/{EXTENSIONS_DIR}/, kept by `koteli-cli extension`.\n{body}"
        );
        // WHY a temporary file renamed over it: a crash mid-write must leave
        // the old records or the new, never a torn file that loads nothing.
        let mut temporary =
            tempfile::NamedTempFile::new_in(directory).map_err(|error| unwritable(&error))?;
        temporary
            .write_all(contents.as_bytes())
            .map_err(|error| unwritable(&error))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| unwritable(&error))?;
        temporary
            .persist(&self.path)
            .map_err(|error| unwritable(&error.error))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
