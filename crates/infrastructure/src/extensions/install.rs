//! `koteli-cli extension add`, `remove`, `enable`, and `disable` (I-097 S3,
//! ADR-0023 decision 4, D46): a path copied, or a git URL cloned with the
//! `git` on `PATH` and pinned to its commit, staged first so the user sees
//! what it adds before anything is installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{
    EXTENSIONS_DIR, Extension, ExtensionError, ExtensionRecord, ExtensionRecords, LOCK_FILE,
    MANIFEST, read_extension, valid_name,
};
use crate::execution_store::create_private_dir;

/// The most files `add` copies.
///
/// WHY bounded: a path or a repository could hold anything, the user's
/// whole home included.
const MAX_FILES: usize = 10_000;
/// The most bytes `add` copies.
const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// The folder a staged copy is made in, inside the staging folder.
const STAGED: &str = "plugin";

/// An extension copied aside, not yet installed: what it adds, its
/// command lines read as they will be once installed.
pub struct StagedExtension {
    home: PathBuf,
    staging: tempfile::TempDir,
    /// What it adds, `${CLAUDE_PLUGIN_ROOT}` read as its installed folder.
    pub extension: Extension,
    /// The path or git URL it came from.
    pub source: String,
    /// The commit a git source was pinned to.
    pub commit: Option<String>,
    /// How many links in the source were left out.
    pub links_left_out: usize,
}

impl std::fmt::Debug for StagedExtension {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StagedExtension")
            .field("name", &self.extension.name)
            .field("source", &self.source)
            .field("commit", &self.commit)
            .finish()
    }
}

/// Copy the extension at `source` aside in `koteli_home`: a folder holding
/// `.claude-plugin/plugin.json` is copied, anything else is cloned with
/// `git`. Nothing in it runs, and nothing is installed until
/// [`StagedExtension::install`].
pub fn stage(koteli_home: &Path, source: &str) -> Result<StagedExtension, ExtensionError> {
    let dir = koteli_home.join(EXTENSIONS_DIR);
    create_private_dir(&dir).map_err(|error| ExtensionError::io(&dir, error))?;
    // WHY inside the extensions folder: installing is then a rename, so a
    // turn never reads half a copy.
    let staging = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(&dir)
        .map_err(|error| ExtensionError::io(&dir, error))?;
    let plugin = staging.path().join(STAGED);
    let path = Path::new(source);
    let (source, commit, links_left_out) = if path.join(MANIFEST).is_file() {
        let canonical = path
            .canonicalize()
            .map_err(|error| ExtensionError::io(path, error))?;
        let links = copy_tree(&canonical, &plugin)?;
        (canonical.display().to_string(), None, links)
    } else {
        let clone = staging.path().join("clone");
        let commit = git_clone(source, &clone)?;
        let links = copy_tree(&clone, &plugin)?;
        (source.to_owned(), Some(commit), links)
    };
    let probe = read_extension(&plugin, &plugin);
    if let Some(error) = probe.error {
        return Err(ExtensionError::NotAPlugin(format!(
            "{source} cannot be installed: {error}"
        )));
    }
    let target = dir.join(&probe.name);
    refuse_installed(koteli_home, &probe.name, &target)?;
    let extension = read_extension(&plugin, &target);
    Ok(StagedExtension {
        home: koteli_home.to_path_buf(),
        staging,
        extension,
        source,
        commit,
        links_left_out,
    })
}

impl StagedExtension {
    /// Install it: its folder moved into place and its record kept,
    /// enabled; the next turn has its skills and servers.
    pub fn install(self) -> Result<Extension, ExtensionError> {
        let name = self.extension.name.clone();
        let target = self.home.join(EXTENSIONS_DIR).join(&name);
        let _locked = lock(&self.home)?;
        refuse_installed(&self.home, &name, &target)?;
        let records = ExtensionRecords::in_home(&self.home);
        let mut kept = records.load()?;
        std::fs::rename(self.staging.path().join(STAGED), &target)
            .map_err(|error| ExtensionError::io(&target, error))?;
        kept.insert(
            name.clone(),
            ExtensionRecord {
                source: Some(self.source.clone()),
                commit: self.commit.clone(),
                enabled: true,
            },
        );
        if let Err(error) = records.save(&kept) {
            // WHY taken back: a folder with no record loads as enabled with
            // no source, which the user was told did not install.
            if let Err(cleanup) = std::fs::remove_dir_all(&target) {
                tracing::warn!(path = %target.display(), %cleanup, "a half-installed extension could not be removed");
            }
            return Err(error);
        }
        let mut installed = read_extension(&target, &target);
        installed.source = Some(self.source);
        installed.commit = self.commit;
        Ok(installed)
    }
}

/// Wait for, then hold until it drops, the lock on `koteli_home`'s
/// extensions.
///
/// WHY: `add`, `remove`, `enable`, and `disable` each read, change, and
/// write `extensions.toml`, and two `koteli-cli extension` processes at once
/// would otherwise lose one's change (I-097 S5); a turn only reads, so it
/// takes none.
fn lock(koteli_home: &Path) -> Result<std::fs::File, ExtensionError> {
    let dir = koteli_home.join(EXTENSIONS_DIR);
    create_private_dir(&dir).map_err(|error| ExtensionError::io(&dir, error))?;
    let path = dir.join(LOCK_FILE);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| ExtensionError::io(&path, error))?;
    file.lock()
        .map_err(|error| ExtensionError::io(&path, error))?;
    Ok(file)
}

fn refuse_installed(koteli_home: &Path, name: &str, target: &Path) -> Result<(), ExtensionError> {
    let recorded = ExtensionRecords::in_home(koteli_home)
        .load()?
        .contains_key(name);
    if target.exists() || recorded {
        return Err(ExtensionError::AlreadyInstalled(name.to_owned()));
    }
    Ok(())
}

/// Remove the extension `name`: its folder and its record. The next turn
/// has none of it; a server it ran stops once its last call ends.
pub fn remove(koteli_home: &Path, name: &str) -> Result<(), ExtensionError> {
    if !valid_name(name) {
        return Err(ExtensionError::NotInstalled(name.to_owned()));
    }
    let dir = koteli_home.join(EXTENSIONS_DIR);
    let folder = dir.join(name);
    let _locked = lock(koteli_home)?;
    let records = ExtensionRecords::in_home(koteli_home);
    let mut kept = records.load()?;
    let recorded = kept.remove(name).is_some();
    if !folder.exists() && !recorded {
        return Err(ExtensionError::NotInstalled(name.to_owned()));
    }
    if folder.exists() {
        // WHY moved aside first: a turn starting while it is deleted would
        // read half an extension; a name starting with `.` is never read.
        let aside = tempfile::Builder::new()
            .prefix(".removing-")
            .tempdir_in(&dir)
            .map_err(|error| ExtensionError::io(&dir, error))?;
        std::fs::rename(&folder, aside.path().join(STAGED))
            .map_err(|error| ExtensionError::io(&folder, error))?;
        aside
            .close()
            .map_err(|error| ExtensionError::io(&folder, error))?;
    }
    if recorded {
        records.save(&kept)?;
    }
    Ok(())
}

/// Enable or disable the extension `name`; false when it already was.
pub fn set_enabled(koteli_home: &Path, name: &str, enabled: bool) -> Result<bool, ExtensionError> {
    let folder = koteli_home.join(EXTENSIONS_DIR).join(name);
    if !valid_name(name) || !folder.is_dir() {
        return Err(ExtensionError::NotInstalled(name.to_owned()));
    }
    let _locked = lock(koteli_home)?;
    let records = ExtensionRecords::in_home(koteli_home);
    let mut kept = records.load()?;
    let record = kept.entry(name.to_owned()).or_insert(ExtensionRecord {
        source: None,
        commit: None,
        enabled: true,
    });
    if record.enabled == enabled {
        return Ok(false);
    }
    record.enabled = enabled;
    records.save(&kept)?;
    Ok(true)
}

/// Clone `source` into `into` with the `git` on `PATH`; the commit cloned.
fn git_clone(source: &str, into: &Path) -> Result<String, ExtensionError> {
    let not_cloned = |reason: String| {
        ExtensionError::Source(format!(
            "{source} is not a Claude Code plugin folder (it has no {MANIFEST}), and git could not clone it: {reason}"
        ))
    };
    // WHY these flags: `--` keeps a source starting with `-` from being read
    // as an option, no submodule is fetched, the `ext::` transport (which
    // runs a command) is refused whatever the user's git config says, and
    // a source that asks for a password fails rather than waiting.
    let output = Command::new("git")
        .args([
            "-c",
            "protocol.ext.allow=never",
            "clone",
            "--quiet",
            "--no-recurse-submodules",
            "--",
            source,
        ])
        .arg(into)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| not_cloned(format!("git could not be run: {error}")))?;
    if !output.status.success() {
        return Err(not_cloned(last_line(&output.stderr)));
    }
    let head = Command::new("git")
        .arg("-C")
        .arg(into)
        .args(["rev-parse", "--verify", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| not_cloned(format!("git could not be run: {error}")))?;
    if !head.status.success() {
        return Err(not_cloned(format!(
            "it has no commit: {}",
            last_line(&head.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_owned())
}

fn last_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it failed")
        .trim()
        .to_owned()
}

/// Copy `from` into `to`, leaving out `.git` at its top and every link;
/// how many links were left out.
///
/// WHY no link: a link could point a skill's file at one outside the
/// extension, such as a key, which the `skill` tool would then send to the
/// model.
fn copy_tree(from: &Path, to: &Path) -> Result<usize, ExtensionError> {
    let mut copied = Copied {
        root: from.to_path_buf(),
        ..Copied::default()
    };
    copy_dir(from, to, true, &mut copied)?;
    Ok(copied.links)
}

#[derive(Default)]
struct Copied {
    root: PathBuf,
    files: usize,
    bytes: u64,
    links: usize,
}

fn copy_dir(from: &Path, to: &Path, top: bool, copied: &mut Copied) -> Result<(), ExtensionError> {
    std::fs::create_dir_all(to).map_err(|error| ExtensionError::io(to, error))?;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(from)
        .map_err(|error| ExtensionError::io(from, error))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|error| ExtensionError::io(from, error))?;
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default();
        if top && name == ".git" {
            continue;
        }
        let meta =
            std::fs::symlink_metadata(&path).map_err(|error| ExtensionError::io(&path, error))?;
        let target = to.join(name);
        if meta.file_type().is_symlink() {
            copied.links += 1;
        } else if meta.is_dir() {
            copy_dir(&path, &target, false, copied)?;
        } else if meta.is_file() {
            copied.files += 1;
            copied.bytes += meta.len();
            if copied.files > MAX_FILES || copied.bytes > MAX_BYTES {
                return Err(ExtensionError::Source(format!(
                    "{} holds more than {MAX_FILES} files or {} MiB: too large for an extension",
                    copied.root.display(),
                    MAX_BYTES / (1024 * 1024)
                )));
            }
            // WHY `copy`: it keeps the file's mode, so a server's script
            // stays executable.
            std::fs::copy(&path, &target).map_err(|error| ExtensionError::io(&path, error))?;
        }
    }
    Ok(())
}
