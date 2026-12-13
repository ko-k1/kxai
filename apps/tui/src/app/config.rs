use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::tool::ToolDef;
use koteli_shared::config_dir;
use koteli_shared::task::ToolPermissions;

use crate::daemon::{DaemonHandle, DaemonTurnLauncher, SharedDaemonEndpoint};
use crate::model::chat::{AgentType, TurnLauncher};

pub(crate) const MIN_RENDER_FPS: u16 = 10;
pub(crate) const MAX_RENDER_FPS: u16 = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SynchronizedOutputMode {
    Auto,
    On,
    Off,
}

impl SynchronizedOutputMode {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RenderPreferences {
    pub fps: u16,
    pub synchronized_output: SynchronizedOutputMode,
}

impl Default for RenderPreferences {
    fn default() -> Self {
        Self {
            fps: 60,
            synchronized_output: SynchronizedOutputMode::Auto,
        }
    }
}

impl RenderPreferences {
    pub(crate) fn validate(self) -> Result<Self, String> {
        if !(MIN_RENDER_FPS..=MAX_RENDER_FPS).contains(&self.fps) {
            return Err(format!(
                "render FPS must be in {MIN_RENDER_FPS}..={MAX_RENDER_FPS}, got {}",
                self.fps
            ));
        }
        Ok(self)
    }
}

/// What the mouse does in the TUI (`[mouse] mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseMode {
    /// Wheel, clicks, and in-app selection.
    #[default]
    Full,
    /// Wheel and clicks; a drag selects nothing.
    Scroll,
    /// No capture: the terminal's own selection and wheel work instead.
    Off,
}

impl MouseMode {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Full => Self::Scroll,
            Self::Scroll => Self::Off,
            Self::Off => Self::Full,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Scroll => "Scroll only",
            Self::Off => "Off (terminal selection)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MousePreferences {
    pub mode: MouseMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CopyPreferences {
    /// Copy when a mouse selection is released.
    pub on_select: bool,
    pub clipboard: crate::clipboard::ClipboardMode,
}

impl Default for CopyPreferences {
    fn default() -> Self {
        Self {
            on_select: true,
            clipboard: crate::clipboard::ClipboardMode::Auto,
        }
    }
}

/// The icons the sidebar's Files tree draws left of each name
/// (`[ui] file_icons`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileIcons {
    /// `▸`/`▾` folders and a `▫` on files; any font.
    Plain,
    /// `▸`/`▾` folders and a `≡` text page on files; any font.
    Text,
    /// Per-filetype Nerd Font glyphs in their usual colours, like a Neovim
    /// file tree; needs a Nerd Font, or they draw as boxes (then pick
    /// `plain` or `text`).
    #[default]
    Nerd,
}

impl FileIcons {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Plain => Self::Text,
            Self::Text => Self::Nerd,
            Self::Nerd => Self::Plain,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Plain => "Plain ▫",
            Self::Text => "Text ≡",
            Self::Nerd => "Nerd Font",
        }
    }
}

/// `[ui]` in `tui.toml`: what the screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    /// Show the bottom status row: daemon connection, task counts, key hints.
    pub developer_mode: bool,
    /// The sidebar Files tree's icons.
    pub file_icons: FileIcons,
}

/// Everything `tui.toml` holds that the TUI edits: one table each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TuiPreferences {
    pub render: RenderPreferences,
    pub mouse: MousePreferences,
    pub copy: CopyPreferences,
    pub ui: UiPreferences,
}

pub(crate) fn load_tui_preferences() -> TuiPreferences {
    static INVALID_CONFIG_WARNING: std::sync::Once = std::sync::Once::new();

    let path = tui_config_path();
    let (preferences, problems) = load_tui_preferences_from(&path);
    if !problems.is_empty() {
        INVALID_CONFIG_WARNING.call_once(|| {
            tracing::warn!(
                path = %path.display(),
                problems = %problems.join("; "),
                "invalid TUI configuration; using defaults where invalid"
            );
        });
    }
    preferences
}

pub(crate) fn persist_tui_preferences(preferences: &TuiPreferences) -> Result<(), String> {
    persist_tui_preferences_to(&tui_config_path(), preferences)
}

/// Each table loads on its own: a missing one takes its defaults, and so
/// does an invalid one, which is reported.
fn load_tui_preferences_from(path: &Path) -> (TuiPreferences, Vec<String>) {
    let mut preferences = TuiPreferences::default();
    let mut problems = Vec::new();
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (preferences, problems);
        }
        Err(error) => {
            problems.push(format!("could not read configuration: {error}"));
            return (preferences, problems);
        }
    };
    let table = match contents.parse::<toml::Table>() {
        Ok(table) => table,
        Err(error) => {
            problems.push(format!("could not parse configuration: {error}"));
            return (preferences, problems);
        }
    };
    fn section<T: serde::de::DeserializeOwned>(
        table: &toml::Table,
        name: &str,
        problems: &mut Vec<String>,
    ) -> Option<T> {
        let value = table.get(name)?.clone();
        value
            .try_into()
            .map_err(|error| problems.push(format!("[{name}]: {error}")))
            .ok()
    }
    if let Some(render) = section::<RenderPreferences>(&table, "render", &mut problems) {
        match render.validate() {
            Ok(render) => preferences.render = render,
            Err(error) => problems.push(format!("[render]: {error}")),
        }
    }
    if let Some(mouse) = section(&table, "mouse", &mut problems) {
        preferences.mouse = mouse;
    }
    if let Some(copy) = section(&table, "copy", &mut problems) {
        preferences.copy = copy;
    }
    if let Some(ui) = section(&table, "ui", &mut problems) {
        preferences.ui = ui;
    }
    (preferences, problems)
}

/// Rewrite the TUI's own tables and keep every other table and key.
///
/// WHY: the file is the user's; a setting the TUI does not know (from a
/// newer build, or added by hand) must survive a preference change. A file
/// that does not parse is left as it is.
fn persist_tui_preferences_to(path: &Path, preferences: &TuiPreferences) -> Result<(), String> {
    preferences.render.validate()?;
    let mut table = match std::fs::read_to_string(path) {
        Ok(contents) => contents.parse::<toml::Table>().map_err(|error| {
            format!(
                "{} does not parse, so it was left unchanged: {error}",
                path.display()
            )
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    let encode = |value: Result<toml::Value, toml::ser::Error>| {
        value.map_err(|error| format!("could not encode configuration: {error}"))
    };
    table.insert(
        "render".into(),
        encode(toml::Value::try_from(preferences.render))?,
    );
    table.insert(
        "mouse".into(),
        encode(toml::Value::try_from(preferences.mouse))?,
    );
    table.insert(
        "copy".into(),
        encode(toml::Value::try_from(preferences.copy))?,
    );
    table.insert("ui".into(), encode(toml::Value::try_from(preferences.ui))?);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create config directory: {error}"))?;
    }
    let contents = toml::to_string_pretty(&table)
        .map_err(|error| format!("could not encode configuration: {error}"))?;
    std::fs::write(path, contents)
        .map_err(|error| format!("could not save {}: {error}", path.display()))
}

/// The user's TUI settings file.
fn tui_config_path() -> PathBuf {
    user_dir().join("tui.toml")
}

/// The TUI's own directory: `~/.koteli` on every platform.
///
/// One location, whatever the operating system, so settings written on one
/// machine are found on the next and there is a single place to look when a
/// preference does not stick. A missing home directory leaves nowhere durable
/// to write, so the session falls back to a temporary copy rather than failing.
fn user_dir() -> PathBuf {
    config_dir::home().unwrap_or_else(|| std::env::temp_dir().join(config_dir::DIR_NAME))
}

/// Create the project's `.koteli` with the same templates the daemon writes.
///
/// WHY: `/init` used to write a three-line `koteli.toml` of its own, so a
/// project initialized from the TUI documented none of the settings a project
/// initialized any other way did. One generator, one set of contents.
pub(crate) fn initialize_project_config(current_dir: &Path) -> std::io::Result<PathBuf> {
    koteli_application::daemon::initialize_project_config(current_dir)
}

pub(super) fn resolve_project_root(current_dir: &Path) -> PathBuf {
    koteli_client::discovery::find_project_root(current_dir)
        .unwrap_or_else(|| current_dir.to_path_buf())
}

/// The directory the session store lives in, whatever project is open.
///
/// Sessions follow the user, not the checkout: the same history is there
/// whichever directory the TUI is started from, and a project never gains a
/// `.koteli` just because someone chatted in it.
pub(super) fn resolve_session_koteli_dir(_daemon_project_root: Option<&str>) -> PathBuf {
    user_dir()
}

pub(super) fn provider_status_message(
    daemon: &DaemonHandle,
    active_profile: Option<&str>,
) -> Option<String> {
    let status = active_profile
        .and_then(|profile| daemon.get_profile_provider_status(profile))
        .or_else(|| daemon.get_provider_status())?;
    if let Some(message) = &status.last_error_message {
        return Some(format!("LLM {}: {message}", status.state));
    }
    Some(format!("LLM {}: {}", status.state, status.provider))
}

/// The model `agent_type`'s turns report: its profile's, else the
/// daemon's, else `daemon`; none while the daemon has no model set up.
///
/// WHY none then: "daemon" would read as a model, while the landing page
/// says none is set up (I-088 S2).
pub(super) fn agent_model_name(agent_type: AgentType, daemon: &DaemonHandle) -> String {
    daemon
        .get_agent_profiles()
        .get(agent_type.profile_name())
        .map(|profile| profile.model.clone())
        .or_else(|| daemon.get_llm_model().map(str::to_owned))
        .unwrap_or_else(|| match daemon.model_setup_hint() {
            Some(_) => String::new(),
            None => "daemon".into(),
        })
}

/// Where `agent_type`'s turns run, plus the model, prompt, and context window
/// they report.
///
/// Turns run in the daemon against `root`; the daemon confines them to its
/// project and runs every tool itself.
pub(super) fn load_agent_launcher(
    agent_type: AgentType,
    daemon: &DaemonHandle,
    daemon_endpoint: SharedDaemonEndpoint,
    root: &str,
) -> (Arc<dyn TurnLauncher>, String, String, Option<u64>) {
    let profile_name = agent_type.profile_name();
    let profile = daemon.get_agent_profiles().get(profile_name);
    let model = agent_model_name(agent_type, daemon);
    let context_window = profile
        .and_then(|profile| profile.context_window)
        .or_else(|| daemon.get_context_window());
    let system_prompt = agent_type.system_prompt().to_string();
    (
        Arc::new(DaemonTurnLauncher::new(
            daemon_endpoint,
            profile_name,
            daemon.turn_root(root),
        )),
        model,
        system_prompt,
        context_window,
    )
}

/// Definitions of the tools `agent_type` is offered, for context estimates.
///
/// The daemon builds and runs the real tools; this tab only counts them. A
/// profile's grant decides them, and without a profile the agent type does.
pub(super) fn load_agent_tool_defs(
    agent_type: AgentType,
    root_dir: &str,
    profile_permissions: Option<ToolPermissions>,
) -> Result<Vec<ToolDef>, String> {
    let permissions = profile_permissions.unwrap_or(ToolPermissions {
        read: true,
        write: agent_type.allows_write(),
        bash: agent_type.allows_write(),
        web: true,
    });
    koteli_application::chat_tools::tool_definitions(root_dir, permissions)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    allow_destructive: Option<bool>,
}

/// The chat settings one `koteli.toml`-shaped file holds, or none when it is
/// missing or does not parse.
fn read_chat_config(path: &Path) -> Option<ChatCfg> {
    let contents = std::fs::read_to_string(path).ok()?;
    toml::from_str(&contents).ok()
}

/// Whether the TUI skips confirmations in `project_root`, and the notice to
/// show when the project's shared file asked for it and was refused.
///
/// The levels, each overriding the one before: the user's `~/.koteli`, the
/// project's shared `.koteli/koteli.toml`, and the project's personal
/// `.koteli/koteli.local.toml`.
///
/// WHY the shared file may only tighten: it can arrive with a cloned
/// repository, and `allow_destructive = true` skips the confirmation of
/// edits and shell commands. A repository may ask for more care, never for
/// less; relaxing is the user's own choice, at the user level or in the
/// personal file.
pub(super) fn resolve_allow_destructive(project_root: Option<&Path>) -> (bool, Option<String>) {
    resolve_allow_destructive_in(config_dir::home().as_deref(), project_root)
}

/// [`resolve_allow_destructive`] with the user's `~/.koteli` given.
fn resolve_allow_destructive_in(
    koteli_home: Option<&Path>,
    project_root: Option<&Path>,
) -> (bool, Option<String>) {
    let home = koteli_home
        .and_then(|dir| read_chat_config(&dir.join(config_dir::CONFIG_FILE)))
        .and_then(|cfg| cfg.allow_destructive);
    let Some(root) = project_root else {
        return (home.unwrap_or(false), None);
    };
    let project = config_dir::project(root);
    let local = read_chat_config(&project.join(config_dir::LOCAL_CONFIG_FILE))
        .and_then(|cfg| cfg.allow_destructive);
    if let Some(local) = local {
        return (local, None);
    }
    let shared_path = project.join(config_dir::CONFIG_FILE);
    match read_chat_config(&shared_path).and_then(|cfg| cfg.allow_destructive) {
        Some(false) => (false, None),
        Some(true) => (
            home.unwrap_or(false),
            Some(format!(
                "Ignored allow_destructive = true in {}: a shared project file may not skip \
                 confirmations. Set it in {} or ~/.koteli/koteli.toml to keep it.",
                shared_path.display(),
                project.join(config_dir::LOCAL_CONFIG_FILE).display()
            )),
        ),
        None => (home.unwrap_or(false), None),
    }
}

/// Keep the personal file out of version control when the directory has no
/// ignore file yet, as `/init` would have written it.
fn write_gitignore_if_missing(koteli_path: &Path) {
    if let Err(error) = koteli_application::daemon::write_project_gitignore(koteli_path) {
        tracing::warn!(
            "could not write {}/.gitignore: {error}",
            koteli_path.display()
        );
    }
}

pub(crate) fn persist_allow_destructive(koteli_path: &Path) {
    if let Err(error) = set_allow_destructive(koteli_path) {
        tracing::error!("{error}");
    }
}

/// Set `allow_destructive = true` in the project's personal
/// `koteli.local.toml`, keeping every other key.
///
/// WHY the personal file: "allow for this directory" is one user's choice. In
/// the shared file it would reach everyone who clones the repository, and
/// that file may not relax confirmations anyway. A file that exists but
/// cannot be read or parsed is left untouched: rewriting it from an empty
/// table would erase its settings.
fn set_allow_destructive(koteli_path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(koteli_path)
        .map_err(|error| format!("failed to create koteli dir: {error}"))?;
    write_gitignore_if_missing(koteli_path);
    let toml_path = koteli_path.join(config_dir::LOCAL_CONFIG_FILE);
    let mut cfg = match std::fs::read_to_string(&toml_path) {
        Ok(contents) => toml::from_str::<toml::value::Table>(&contents).map_err(|error| {
            format!(
                "not saving allow_destructive: {} does not parse ({error})",
                toml_path.display()
            )
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::value::Table::new(),
        Err(error) => {
            return Err(format!("failed to read {}: {error}", toml_path.display()));
        }
    };
    cfg.insert("allow_destructive".into(), toml::Value::Boolean(true));
    let contents = toml::to_string_pretty(&toml::Value::Table(cfg))
        .map_err(|error| format!("failed to serialize {}: {error}", toml_path.display()))?;
    std::fs::write(&toml_path, contents)
        .map_err(|error| format!("failed to write {}: {error}", toml_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_init_writes_is_one_a_project_file_sets() {
        // WHY: the daemon ignores a project's koteli.toml, so the chat
        // settings below are all a project file can change. A template key
        // outside them would look like a setting and do nothing.
        let root = tempfile::tempdir().unwrap();
        initialize_project_config(root.path()).unwrap();
        let written =
            std::fs::read_to_string(root.path().join(".koteli").join("koteli.toml")).unwrap();
        let uncommented: String = written
            .lines()
            .filter_map(|line| line.strip_prefix("# "))
            .filter(|line| line.contains(" = "))
            .map(|line| format!("{line}\n"))
            .collect();
        let table: toml::value::Table = toml::from_str(&uncommented).unwrap();

        let keys: Vec<&str> = table.keys().map(String::as_str).collect();
        assert_eq!(keys, ["allow_destructive"]);
        let cfg: ChatCfg = toml::Value::Table(table).try_into().unwrap();
        assert_eq!(cfg.allow_destructive, Some(false));
    }

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "koteli-tools-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    fn names(defs: &[ToolDef]) -> Vec<&str> {
        defs.iter().map(|def| def.name.as_str()).collect()
    }

    #[test]
    fn the_profile_grant_decides_which_tools_are_counted() {
        let root = test_dir("grant");
        std::fs::create_dir_all(&root).unwrap();
        let root_text = root.to_string_lossy();
        let grant = |bash, write| {
            Some(ToolPermissions {
                read: true,
                write,
                bash,
                web: true,
            })
        };

        let with_shell = load_agent_tool_defs(AgentType::Build, &root_text, grant(true, true))
            .expect("definitions never need a configured shell");
        let without_shell =
            load_agent_tool_defs(AgentType::Build, &root_text, grant(false, true)).unwrap();
        let read_only =
            load_agent_tool_defs(AgentType::Build, &root_text, grant(false, false)).unwrap();

        assert!(names(&with_shell).contains(&"bash"));
        assert!(!names(&without_shell).contains(&"bash"));
        for write_tool in ["edit_file", "write_file"] {
            assert!(names(&without_shell).contains(&write_tool));
            assert!(!names(&read_only).contains(&write_tool));
        }
        assert!(names(&read_only).contains(&"read_file"));
        // The daemon offers explorers to every turn that may read and
        // change agents to turns that may also write and execute, so the
        // estimate counts the tool with the kinds the turn has;
        // `run_coding_task` waits for a daemon setting the client cannot
        // see, and the client-side tool stays gone.
        let kinds = |defs: &[koteli_core::tool::ToolDef]| {
            defs.iter()
                .find(|def| def.name == "agent")
                .map(|def| def.input_schema["properties"]["kind"]["enum"].clone())
        };
        assert_eq!(
            kinds(&with_shell),
            Some(serde_json::json!(["explore", "change"]))
        );
        assert_eq!(kinds(&without_shell), Some(serde_json::json!(["explore"])));
        assert_eq!(kinds(&read_only), Some(serde_json::json!(["explore"])));
        assert!(!names(&with_shell).contains(&"run_coding_task"));
        assert!(!names(&with_shell).contains(&"run_agent_task"));
        // I-098 A4: the tools only `[tools] extra` offers are not counted;
        // the daemon's settings, which the client cannot see, add them.
        for extra in [
            "find_symbol",
            "find_references",
            "call_graph",
            "module_graph",
            "data_analyze",
            "describe_image",
        ] {
            assert!(!names(&with_shell).contains(&extra), "{extra}");
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn without_a_profile_the_agent_type_decides_write_access() {
        let root = test_dir("no-profile");
        std::fs::create_dir_all(&root).unwrap();
        let root_text = root.to_string_lossy();

        let build = load_agent_tool_defs(AgentType::Build, &root_text, None).unwrap();
        let ask = load_agent_tool_defs(AgentType::Ask, &root_text, None).unwrap();

        assert!(names(&build).contains(&"write_file"));
        assert!(!names(&ask).contains(&"write_file"));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn allow_for_this_directory_goes_to_the_personal_file_and_keeps_its_settings() {
        let dir = test_dir("allow-keep");
        let local = dir.join(config_dir::LOCAL_CONFIG_FILE);
        let shared = dir.join(config_dir::CONFIG_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&local, "theme = \"dark\"\n").unwrap();
        std::fs::write(&shared, "# shared with the team\n").unwrap();

        set_allow_destructive(&dir).unwrap();

        let saved: toml::value::Table =
            toml::from_str(&std::fs::read_to_string(&local).unwrap()).unwrap();
        let shared_after = std::fs::read_to_string(&shared).unwrap();
        let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(saved["theme"].as_str(), Some("dark"));
        assert_eq!(saved["allow_destructive"].as_bool(), Some(true));
        assert_eq!(
            shared_after, "# shared with the team\n",
            "the shared file is untouched"
        );
        assert!(
            ignore
                .lines()
                .any(|line| line == config_dir::LOCAL_CONFIG_FILE)
        );
    }

    /// A home and a project with the given `koteli.toml` contents at each level.
    fn levels(
        name: &str,
        home: Option<&str>,
        shared: Option<&str>,
        local: Option<&str>,
    ) -> (PathBuf, PathBuf, PathBuf) {
        let root = test_dir(name);
        let home_dir = root.join("home");
        let project = root.join("project");
        let koteli = project.join(".koteli");
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::create_dir_all(&koteli).unwrap();
        for (dir, file, contents) in [
            (&home_dir, config_dir::CONFIG_FILE, home),
            (&koteli, config_dir::CONFIG_FILE, shared),
            (&koteli, config_dir::LOCAL_CONFIG_FILE, local),
        ] {
            if let Some(contents) = contents {
                std::fs::write(dir.join(file), contents).unwrap();
            }
        }
        (root, home_dir, project)
    }

    #[test]
    fn a_shared_project_file_may_tighten_but_not_relax() {
        const ON: &str = "allow_destructive = true\n";
        const OFF: &str = "allow_destructive = false\n";
        // (home, shared, local) -> skips confirmations, refused shared value
        let cases = [
            (None, None, None, false, false),
            (Some(ON), None, None, true, false),
            (None, Some(ON), None, false, true),
            (Some(ON), Some(OFF), None, false, false),
            (Some(ON), Some(ON), None, true, true),
            (None, Some(ON), Some(ON), true, false),
            (Some(ON), None, Some(OFF), false, false),
            (None, Some(OFF), Some(ON), true, false),
        ];
        for (index, (home, shared, local, expected, refused)) in cases.into_iter().enumerate() {
            let (root, home_dir, project) = levels(&format!("levels-{index}"), home, shared, local);

            let (allowed, notice) = resolve_allow_destructive_in(Some(&home_dir), Some(&project));

            let _ = std::fs::remove_dir_all(&root);
            assert_eq!(
                allowed, expected,
                "case {index}: {home:?} {shared:?} {local:?}"
            );
            assert_eq!(notice.is_some(), refused, "case {index}: {notice:?}");
            if let Some(notice) = notice {
                assert!(notice.contains("koteli.toml") && notice.contains("koteli.local.toml"));
            }
        }
    }

    #[test]
    fn tui_preferences_load_by_table_and_default_what_is_missing_or_invalid() {
        let dir = test_dir("tui-load");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tui.toml");
        let load = |contents: &str| {
            std::fs::write(&path, contents).unwrap();
            load_tui_preferences_from(&path)
        };

        // A file from before the mouse and copy tables.
        let (old, problems) = load("[render]\nfps = 120\nsynchronized_output = \"on\"\n");
        assert!(problems.is_empty());
        assert_eq!(old.render.fps, 120);
        assert_eq!(old.mouse, MousePreferences::default());
        assert_eq!(old.copy, CopyPreferences::default());
        assert!(!old.ui.developer_mode, "developer mode is off by default");

        let (ui, problems) = load("[ui]\ndeveloper_mode = true\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(ui.ui.developer_mode);
        let (ui, problems) = load("[ui]\ndeveloper_mode = \"yes\"\n");
        assert!(!ui.ui.developer_mode);
        assert!(problems[0].starts_with("[ui]"), "{problems:?}");

        // file_icons: nerd unless set; an unknown style is reported.
        assert_eq!(old.ui.file_icons, FileIcons::Nerd);
        for (name, icons) in [
            ("plain", FileIcons::Plain),
            ("text", FileIcons::Text),
            ("nerd", FileIcons::Nerd),
        ] {
            let (ui, problems) = load(&format!("[ui]\nfile_icons = \"{name}\"\n"));
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(ui.ui.file_icons, icons);
        }
        let (ui, problems) = load("[ui]\nfile_icons = \"emoji\"\n");
        assert_eq!(ui.ui.file_icons, FileIcons::Nerd);
        assert!(problems[0].starts_with("[ui]"), "{problems:?}");

        // No [render]: it defaults instead of failing the file.
        let (without_render, problems) =
            load("[mouse]\nmode = \"off\"\n[copy]\non_select = false\nclipboard = \"osc52\"\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(without_render.render, RenderPreferences::default());
        assert_eq!(without_render.mouse.mode, MouseMode::Off);
        assert!(!without_render.copy.on_select);
        assert_eq!(
            without_render.copy.clipboard,
            crate::clipboard::ClipboardMode::Osc52
        );

        // An invalid table defaults alone and is reported.
        let (invalid, problems) =
            load("[mouse]\nmode = \"sometimes\"\n[copy]\non_select = false\n");
        assert_eq!(invalid.mouse, MousePreferences::default());
        assert!(!invalid.copy.on_select, "the valid table still loads");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("[mouse]"), "{problems:?}");

        let (_, problems) = load("not toml at all");
        assert!(problems[0].contains("parse"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_tui_preferences_keeps_other_tables_and_refuses_a_broken_file() {
        let dir = test_dir("tui-save");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tui.toml");
        std::fs::write(
            &path,
            "top = 1\n[render]\nfps = 30\nsynchronized_output = \"auto\"\n[future]\nflag = true\n",
        )
        .unwrap();
        let preferences = TuiPreferences {
            mouse: MousePreferences {
                mode: MouseMode::Scroll,
            },
            ui: UiPreferences {
                developer_mode: true,
                file_icons: FileIcons::Plain,
            },
            ..TuiPreferences::default()
        };
        persist_tui_preferences_to(&path, &preferences).unwrap();
        let saved: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        assert_eq!(saved["top"].as_integer(), Some(1));
        assert_eq!(saved["future"]["flag"].as_bool(), Some(true));
        assert_eq!(saved["render"]["fps"].as_integer(), Some(60));
        assert_eq!(saved["mouse"]["mode"].as_str(), Some("scroll"));
        assert_eq!(saved["copy"]["clipboard"].as_str(), Some("auto"));
        assert_eq!(saved["ui"]["developer_mode"].as_bool(), Some(true));
        assert_eq!(saved["ui"]["file_icons"].as_str(), Some("plain"));
        assert_eq!(load_tui_preferences_from(&path), (preferences, Vec::new()));

        let broken = "[render\nfps = 30\n";
        std::fs::write(&path, broken).unwrap();
        assert!(persist_tui_preferences_to(&path, &preferences).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unparsable_config_is_left_untouched() {
        let dir = test_dir("allow-broken");
        let toml_path = dir.join(config_dir::LOCAL_CONFIG_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let broken = "workers = 2\nthis is not toml\n";
        std::fs::write(&toml_path, broken).unwrap();

        let result = set_allow_destructive(&dir);
        let after = std::fs::read_to_string(&toml_path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(result.is_err());
        assert_eq!(after, broken);
    }
}
