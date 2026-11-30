//! Which configuration file each `koteli.toml` setting comes from, and which
//! settings a file sets that nothing applies from it.
//!
//! WHY a view of its own: [`super::load_daemon_file`] merges the home and
//! project files into one value, which cannot say where a key came from, and
//! leaves out the personal `koteli.local.toml`. `koteli-cli config show` must
//! report what actually applies: the daemon reads only `~/.koteli`, and the
//! TUI reads `allow_destructive` from all three files, refusing a relaxation
//! from the shared one (`docs/architecture/configuration.md`, "Configuration
//! levels").

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use koteli_shared::config_dir;

use super::config::{DaemonConfigError, DaemonFileConfig};

/// The one key a project file may set that anything applies.
const ALLOW_DESTRUCTIVE: &str = "allow_destructive";

/// A configuration level, in increasing order of precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfigLevel {
    /// `~/.koteli/koteli.toml`: the daemon's settings and the user's defaults.
    Home,
    /// `.koteli/koteli.toml`: shared with the repository, and may be committed.
    Project,
    /// `.koteli/koteli.local.toml`: the user's own choices for the project.
    Local,
}

impl ConfigLevel {
    /// The name `config show` prints and its JSON carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Project => "project",
            Self::Local => "local",
        }
    }
}

/// One file `config show` looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    pub level: ConfigLevel,
    pub path: PathBuf,
    pub exists: bool,
}

/// Why a setting a file holds does not apply from that file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoredReason {
    /// The daemon reads its settings from `~/.koteli/koteli.toml` only.
    DaemonReadsHomeOnly,
    /// `allow_destructive = true` in the shared file: a file a clone brings
    /// may tighten, never relax.
    SharedFileMayNotRelax,
    /// The personal file holds `allow_destructive` only.
    NotReadFromPersonalFile,
}

impl IgnoredReason {
    /// A stable identifier for JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DaemonReadsHomeOnly => "daemon_reads_home_only",
            Self::SharedFileMayNotRelax => "shared_file_may_not_relax",
            Self::NotReadFromPersonalFile => "not_read_from_personal_file",
        }
    }

    /// Why, as `config show` prints it.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::DaemonReadsHomeOnly => {
                "the daemon reads its settings from ~/.koteli/koteli.toml only"
            }
            Self::SharedFileMayNotRelax => {
                "a shared project file may not skip confirmations; set it in \
                 .koteli/koteli.local.toml or ~/.koteli/koteli.toml"
            }
            Self::NotReadFromPersonalFile => "koteli.local.toml holds allow_destructive only",
        }
    }
}

/// A setting a file holds that nothing applies from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredSetting {
    pub key: String,
    pub level: ConfigLevel,
    pub path: PathBuf,
    pub reason: IgnoredReason,
}

/// The configuration files of a project, read level by level.
#[derive(Debug)]
pub struct LayeredDaemonFile {
    /// The home and project files merged by top-level key (the project wins),
    /// with `allow_destructive` resolved over all three files as the TUI does.
    pub config: DaemonFileConfig,
    /// Every file looked for, in increasing order of precedence.
    pub files: Vec<ConfigFile>,
    /// The level each key in `config` came from.
    pub sources: BTreeMap<String, ConfigLevel>,
    /// Settings a file holds that nothing applies from it.
    pub ignored: Vec<IgnoredSetting>,
}

impl LayeredDaemonFile {
    /// Whether any of the files exists.
    pub fn any_file(&self) -> bool {
        self.files.iter().any(|file| file.exists)
    }
}

/// Read the home, shared project, and personal project `koteli.toml` files
/// of `project_root` level by level.
pub fn load_layered_daemon_file(
    project_root: &Path,
) -> Result<LayeredDaemonFile, DaemonConfigError> {
    load_layered_in(config_dir::home().as_deref(), Some(project_root))
}

/// The user's `~/.koteli/koteli.toml` alone, as [`load_layered_daemon_file`]
/// reports it, for a directory that belongs to no project.
///
/// WHY a view of its own: before `/init` no directory has a project file,
/// and the home file is then the only one anything reads, the daemon's
/// settings included.
pub fn load_home_layered_daemon_file() -> Result<LayeredDaemonFile, DaemonConfigError> {
    load_layered_in(config_dir::home().as_deref(), None)
}

/// [`load_layered_daemon_file`] with the user's `~/.koteli` given; with no
/// `project_root`, only the home file is looked for.
fn load_layered_in(
    koteli_home: Option<&Path>,
    project_root: Option<&Path>,
) -> Result<LayeredDaemonFile, DaemonConfigError> {
    let project = project_root.map(config_dir::project);
    let shared_path = project
        .as_ref()
        .map(|dir| dir.join(config_dir::CONFIG_FILE));
    let local_path = project
        .as_ref()
        .map(|dir| dir.join(config_dir::LOCAL_CONFIG_FILE));
    let home_path = koteli_home.map(|dir| dir.join(config_dir::CONFIG_FILE));

    let read = |path: &Option<PathBuf>| match path {
        Some(path) => read_table(path),
        None => Ok(None),
    };
    let home = read(&home_path)?;
    let shared = read(&shared_path)?;
    let local = read(&local_path)?;

    let mut files = Vec::with_capacity(3);
    if let Some(path) = &home_path {
        files.push(ConfigFile {
            level: ConfigLevel::Home,
            path: path.clone(),
            exists: home.is_some(),
        });
    }
    if let (Some(shared_path), Some(local_path)) = (&shared_path, &local_path) {
        files.push(ConfigFile {
            level: ConfigLevel::Project,
            path: shared_path.clone(),
            exists: shared.is_some(),
        });
        files.push(ConfigFile {
            level: ConfigLevel::Local,
            path: local_path.clone(),
            exists: local.is_some(),
        });
    }
    // INVARIANT: a table read from a path exists only when that path does,
    // so these stand-ins are never reported for a file that was read.
    let shared_path = shared_path.unwrap_or_default();
    let local_path = local_path.unwrap_or_default();
    // A merge error is blamed on the most specific file in play.
    let merged_path = if project_root.is_some() {
        shared_path.clone()
    } else {
        home_path.clone().unwrap_or_default()
    };

    let home = home.unwrap_or_default();
    let shared = shared.unwrap_or_default();
    let local = local.unwrap_or_default();

    let mut sources = BTreeMap::new();
    let mut ignored = Vec::new();
    for key in home.keys() {
        sources.insert(key.clone(), ConfigLevel::Home);
    }
    for (key, value) in &shared {
        if key == ALLOW_DESTRUCTIVE {
            // INVARIANT: matches the TUI's `resolve_allow_destructive_in`. The
            // shared file may set it false; a true there is refused.
            if value.as_bool() == Some(true) {
                ignored.push(IgnoredSetting {
                    key: key.clone(),
                    level: ConfigLevel::Project,
                    path: shared_path.clone(),
                    reason: IgnoredReason::SharedFileMayNotRelax,
                });
                continue;
            }
        } else {
            ignored.push(IgnoredSetting {
                key: key.clone(),
                level: ConfigLevel::Project,
                path: shared_path.clone(),
                reason: IgnoredReason::DaemonReadsHomeOnly,
            });
        }
        sources.insert(key.clone(), ConfigLevel::Project);
    }

    // The home and project files merged as `load_daemon_file` merges them, so
    // `config` keeps the values it always showed; unknown keys are blamed on
    // the most specific file, as there.
    let mut merged = home.clone();
    merged.extend(shared.clone());
    let mut config: DaemonFileConfig =
        toml::Value::Table(merged)
            .try_into()
            .map_err(|source| DaemonConfigError::Parse {
                path: merged_path,
                source: Box::new(source),
            })?;

    config.allow_destructive = home.get(ALLOW_DESTRUCTIVE).and_then(toml::Value::as_bool);
    if shared.get(ALLOW_DESTRUCTIVE).and_then(toml::Value::as_bool) == Some(false) {
        config.allow_destructive = Some(false);
    }
    if config.allow_destructive.is_none() {
        sources.remove(ALLOW_DESTRUCTIVE);
    }

    for (key, value) in &local {
        match (key.as_str(), value.as_bool()) {
            (ALLOW_DESTRUCTIVE, Some(allow)) => {
                config.allow_destructive = Some(allow);
                sources.insert(key.clone(), ConfigLevel::Local);
            }
            _ => ignored.push(IgnoredSetting {
                key: key.clone(),
                level: ConfigLevel::Local,
                path: local_path.clone(),
                reason: IgnoredReason::NotReadFromPersonalFile,
            }),
        }
    }

    Ok(LayeredDaemonFile {
        config,
        files,
        sources,
        ignored,
    })
}

/// One file's top-level table, or `None` when it does not exist.
fn read_table(path: &Path) -> Result<Option<toml::value::Table>, DaemonConfigError> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(DaemonConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let table: toml::value::Table =
        toml::from_str(&contents).map_err(|source| DaemonConfigError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
    super::config::refuse_moved_keys(path, &table)?;
    Ok(Some(table))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    /// A scratch home and project with the given contents at each level
    /// (`None` leaves that file out).
    struct Levels {
        home: TempDir,
        project: TempDir,
    }

    impl Levels {
        fn new(home: Option<&str>, shared: Option<&str>, local: Option<&str>) -> Self {
            let levels = Self {
                home: TempDir::new().unwrap(),
                project: TempDir::new().unwrap(),
            };
            let koteli = config_dir::project(levels.project.path());
            fs::create_dir_all(&koteli).unwrap();
            for (dir, name, contents) in [
                (levels.home.path(), config_dir::CONFIG_FILE, home),
                (koteli.as_path(), config_dir::CONFIG_FILE, shared),
                (koteli.as_path(), config_dir::LOCAL_CONFIG_FILE, local),
            ] {
                if let Some(contents) = contents {
                    fs::write(dir.join(name), contents).unwrap();
                }
            }
            levels
        }

        fn load(&self) -> Result<LayeredDaemonFile, DaemonConfigError> {
            load_layered_in(Some(self.home.path()), Some(self.project.path()))
        }
    }

    fn reasons(layered: &LayeredDaemonFile) -> Vec<(&str, ConfigLevel, IgnoredReason)> {
        layered
            .ignored
            .iter()
            .map(|setting| (setting.key.as_str(), setting.level, setting.reason))
            .collect()
    }

    #[test]
    fn each_key_names_the_level_it_came_from_and_project_daemon_keys_do_not_apply() {
        let levels = Levels::new(
            Some("default_agent = \"build\"\nworkers = 2"),
            Some("workers = 4"),
            None,
        );

        let layered = levels.load().unwrap();

        assert_eq!(layered.config.workers, Some(4));
        assert_eq!(layered.config.default_agent.as_deref(), Some("build"));
        assert_eq!(layered.sources["default_agent"], ConfigLevel::Home);
        assert_eq!(layered.sources["workers"], ConfigLevel::Project);
        assert_eq!(
            reasons(&layered),
            [(
                "workers",
                ConfigLevel::Project,
                IgnoredReason::DaemonReadsHomeOnly
            )]
        );
        let found = layered
            .files
            .iter()
            .map(|file| (file.level, file.exists))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                (ConfigLevel::Home, true),
                (ConfigLevel::Project, true),
                (ConfigLevel::Local, false)
            ]
        );
    }

    #[test]
    fn a_shared_relaxation_is_ignored_and_the_home_value_applies() {
        let levels = Levels::new(
            Some("allow_destructive = false"),
            Some("allow_destructive = true"),
            None,
        );

        let layered = levels.load().unwrap();

        assert_eq!(layered.config.allow_destructive, Some(false));
        assert_eq!(layered.sources["allow_destructive"], ConfigLevel::Home);
        assert_eq!(
            reasons(&layered),
            [(
                "allow_destructive",
                ConfigLevel::Project,
                IgnoredReason::SharedFileMayNotRelax
            )]
        );
    }

    #[test]
    fn a_shared_relaxation_with_nothing_at_home_leaves_the_setting_unset() {
        let levels = Levels::new(None, Some("allow_destructive = true"), None);

        let layered = levels.load().unwrap();

        assert_eq!(layered.config.allow_destructive, None);
        assert!(!layered.sources.contains_key("allow_destructive"));
    }

    #[test]
    fn the_shared_file_may_tighten() {
        let levels = Levels::new(
            Some("allow_destructive = true"),
            Some("allow_destructive = false"),
            None,
        );

        let layered = levels.load().unwrap();

        assert_eq!(layered.config.allow_destructive, Some(false));
        assert_eq!(layered.sources["allow_destructive"], ConfigLevel::Project);
        assert!(layered.ignored.is_empty());
    }

    #[test]
    fn the_personal_file_wins_and_holds_allow_destructive_only() {
        let levels = Levels::new(
            None,
            Some("allow_destructive = true"),
            Some("allow_destructive = true\nworkers = 9"),
        );

        let layered = levels.load().unwrap();

        assert_eq!(layered.config.allow_destructive, Some(true));
        assert_eq!(layered.config.workers, None);
        assert_eq!(layered.sources["allow_destructive"], ConfigLevel::Local);
        assert_eq!(
            reasons(&layered),
            [
                (
                    "allow_destructive",
                    ConfigLevel::Project,
                    IgnoredReason::SharedFileMayNotRelax
                ),
                (
                    "workers",
                    ConfigLevel::Local,
                    IgnoredReason::NotReadFromPersonalFile
                )
            ]
        );
    }

    #[test]
    fn a_broken_or_unknown_setting_is_still_an_error() {
        let broken = Levels::new(None, None, Some("allow_destructive = [")).load();
        assert!(matches!(broken, Err(DaemonConfigError::Parse { .. })));

        let unknown = Levels::new(None, Some("future_setting = true"), None).load();
        assert!(matches!(unknown, Err(DaemonConfigError::Parse { path, .. })
            if path.ends_with(config_dir::CONFIG_FILE)));
    }

    #[test]
    fn no_files_is_not_an_error() {
        let layered = Levels::new(None, None, None).load().unwrap();

        assert!(!layered.any_file());
        assert!(layered.sources.is_empty());
        assert!(layered.ignored.is_empty());
    }

    /// Outside any project the home file is the only one looked for, and a
    /// setting it does not know is blamed on it.
    #[test]
    fn without_a_project_only_the_home_file_is_read() {
        let levels = Levels::new(Some("default_agent = \"build\"\nworkers = 4"), None, None);

        let layered = load_layered_in(Some(levels.home.path()), None).unwrap();

        assert_eq!(layered.files.len(), 1);
        assert_eq!(layered.files[0].level, ConfigLevel::Home);
        assert!(layered.files[0].exists);
        assert_eq!(layered.config.default_agent.as_deref(), Some("build"));
        assert_eq!(layered.sources.get("workers"), Some(&ConfigLevel::Home));
        assert!(layered.ignored.is_empty());

        fs::write(
            levels.home.path().join(config_dir::CONFIG_FILE),
            "llm_provder = \"openai\"",
        )
        .unwrap();
        let unknown = load_layered_in(Some(levels.home.path()), None);
        assert!(matches!(unknown, Err(DaemonConfigError::Parse { path, .. })
            if path == levels.home.path().join(config_dir::CONFIG_FILE)));
    }
}
