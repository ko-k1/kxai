//! Where configuration lives, at both levels that matter.
//!
//! Everything the product reads or writes for itself sits in a directory named
//! [`DIR_NAME`], found in exactly two places: the user's home directory, and
//! the project root. Home holds defaults, the project overrides them, and
//! nothing else is consulted.
//!
//! The layout is identical on every platform. `~/.koteli` on Linux and macOS,
//! `%USERPROFILE%\.koteli` on Windows — no `APPDATA`, no `XDG_*`. One path to
//! document, one place to look when a setting does not take effect, and a
//! config directory that moves with a home directory that gets synced or
//! copied between machines.

use std::path::{Path, PathBuf};

/// The configuration directory's name at both levels.
pub const DIR_NAME: &str = ".koteli";

/// The main configuration file inside [`DIR_NAME`].
pub const CONFIG_FILE: &str = "koteli.toml";

/// A user's own settings for one project, inside the project's
/// [`DIR_NAME`]. It wins over the shared [`CONFIG_FILE`] there and is kept
/// out of version control.
pub const LOCAL_CONFIG_FILE: &str = "koteli.local.toml";

/// Environment overrides read from [`DIR_NAME`].
pub const ENV_FILE: &str = ".env";

/// The daemon endpoint record inside [`DIR_NAME`].
pub const ENDPOINT_FILE: &str = "daemon.json";

/// The directory inside `~/.koteli` that holds one directory per project a
/// daemon served: what it keeps for that project between runs, its endpoint
/// record included.
pub const RUNTIME_DIR: &str = "runtime";

/// The user's `~/.koteli`, or `None` when the home directory is unknown.
///
/// A missing home is not an error: the caller falls back to project-level
/// configuration alone rather than inventing a directory somewhere else.
pub fn home() -> Option<PathBuf> {
    home_root().map(|home| home.join(DIR_NAME))
}

/// A project's `<root>/.koteli`.
pub fn project(root: &Path) -> PathBuf {
    root.join(DIR_NAME)
}

/// A project's `<root>/.koteli/daemon.json`, where a daemon before the
/// endpoint record moved under `~/.koteli/runtime` wrote it. Clients still
/// read it for one release; no daemon writes it.
///
/// WHY here: the endpoint file is a rendezvous between two processes — the
/// daemon writes it, clients read it — so neither side may own the other's
/// path. Keeping the location here lets the writer and the readers agree
/// without a dependency between them.
pub fn project_endpoint(project_root: &Path) -> PathBuf {
    project(project_root).join(ENDPOINT_FILE)
}

/// The user-wide `~/.koteli/daemon.json`, or `None` without a home directory.
///
/// It sits alongside the user's own configuration so there is one directory to
/// look in when a client cannot find a project daemon.
pub fn user_endpoint() -> Option<PathBuf> {
    home().map(|dir| dir.join(ENDPOINT_FILE))
}

/// The per-project runtime directories, `~/.koteli/runtime`, or `None`
/// without a home directory.
pub fn runtime() -> Option<PathBuf> {
    home().map(|dir| dir.join(RUNTIME_DIR))
}

/// The directory of daemon client tokens, `~/.koteli/auth`.
pub fn auth_dir() -> Option<PathBuf> {
    home().map(|dir| dir.join("auth"))
}

/// The client token of the daemon listening on TCP `port`,
/// `~/.koteli/auth/<port>.token`, or `None` without a home directory.
///
/// WHY by port and under home only: a client that knows just a port (a
/// manual connection) must still find the token, and a project's `.koteli`
/// may sit in a checkout other users can read, so the secret never goes
/// there.
pub fn auth_token(port: u16) -> Option<PathBuf> {
    auth_dir().map(|dir| dir.join(format!("{port}.token")))
}

/// The client tokens a daemon accepts beside its per-start token,
/// `~/.koteli/auth/clients.json` (ADR-0016), or `None` without a home
/// directory.
///
/// WHY one file for the user, not one per port: a token names a client of the
/// user, not of one daemon start, so it outlives restarts and opens each of
/// the user's daemons on that machine.
pub fn client_tokens() -> Option<PathBuf> {
    auth_dir().map(|dir| dir.join("clients.json"))
}

/// The remote daemons this user's clients can name with `--daemon`,
/// `~/.koteli/remotes.json` (ADR-0016 Decision 3), or `None` without a home
/// directory. It holds client tokens, so it is readable by the user only.
pub fn remotes() -> Option<PathBuf> {
    home().map(|dir| dir.join("remotes.json"))
}

/// The home and project config files, in increasing order of precedence.
///
/// Callers read them in order and let each later file override the keys it
/// sets, so a project states only its differences from the user's defaults.
pub fn config_files(project_root: &Path) -> Vec<PathBuf> {
    layered(project_root, CONFIG_FILE)
}

/// The home and project copies of `name`, in increasing order of precedence.
///
/// Only paths whose level exists are returned; both may be absent.
pub fn layered(project_root: &Path, name: &str) -> Vec<PathBuf> {
    home()
        .map(|dir| dir.join(name))
        .into_iter()
        .chain(std::iter::once(project(project_root).join(name)))
        .collect()
}

/// The highest-precedence existing copy of `name`: the project's, else home's.
pub fn resolve(project_root: &Path, name: &str) -> Option<PathBuf> {
    layered(project_root, name)
        .into_iter()
        .rev()
        .find(|path| path.exists())
}

/// The user's home directory.
///
/// Windows reports it as `USERPROFILE`; `HOME` is honored first everywhere
/// because a user who sets it — under a shell, a container, or a test — means
/// it, and silently preferring something else would put config where they are
/// not looking.
pub fn home_root() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| {
            cfg!(windows)
                .then(|| std::env::var_os("USERPROFILE"))
                .flatten()
        })
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_directory_sits_directly_under_the_root() {
        assert_eq!(
            project(Path::new("/work/repo")),
            Path::new("/work/repo/.koteli")
        );
    }

    #[test]
    fn the_project_endpoint_sits_inside_the_project_directory() {
        assert_eq!(
            project_endpoint(Path::new("/work/repo")),
            Path::new("/work/repo/.koteli/daemon.json")
        );
    }

    #[test]
    fn the_user_endpoint_follows_the_home_directory() {
        // Absent home is the documented "no user level" case, not a failure.
        match (home(), user_endpoint()) {
            (Some(dir), Some(path)) => assert_eq!(path, dir.join(ENDPOINT_FILE)),
            (None, path) => assert_eq!(path, None),
            (Some(dir), None) => panic!("home {} yielded no endpoint path", dir.display()),
        }
    }

    #[test]
    fn config_files_put_the_project_last_so_it_wins() {
        let files = config_files(Path::new("/work/repo"));

        assert_eq!(
            files.last().unwrap(),
            &PathBuf::from("/work/repo/.koteli/koteli.toml")
        );
        // Home is only listed when there is a home directory to list.
        assert_eq!(files.len(), if home().is_some() { 2 } else { 1 });
    }

    #[test]
    fn resolve_prefers_the_project_copy_over_home() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agents.toml"), "").unwrap();

        assert_eq!(
            resolve(root.path(), "agents.toml"),
            Some(dir.join("agents.toml"))
        );
    }

    #[test]
    fn resolve_returns_nothing_when_neither_level_has_the_file() {
        let root = tempfile::tempdir().unwrap();

        assert_eq!(resolve(root.path(), "nothing-here.toml"), None);
    }
}
