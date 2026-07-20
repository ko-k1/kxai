use std::path::{Path, PathBuf};

use kxai_shared::protocol::DaemonInfo;

use crate::error::ClientError;

const PORT_FILE: &str = ".kxai/daemon.json";
const CONFIG_FILE: &str = ".kxai/kxai.toml";

pub const DEFAULT_DAEMON_PORT: u16 = 42137;

/// Walk up from `start_dir` looking for `kxai.toml`.
/// Returns the directory containing the file, or None.
pub fn find_project_root(start_dir: &Path) -> Option<PathBuf> {
    let mut current = Some(start_dir.to_path_buf());
    while let Some(dir) = current {
        if dir.join(CONFIG_FILE).exists() {
            return Some(dir);
        }
        current = dir.parent().map(|p| p.to_path_buf());
    }
    None
}

/// Walk up from `start_dir` looking for `.kxai/daemon.json`.
pub fn find_daemon(start_dir: &Path) -> Option<DaemonInfo> {
    let mut current = Some(start_dir.to_path_buf());
    while let Some(dir) = current {
        let path = dir.join(PORT_FILE);
        if path.exists()
            && let Ok(contents) = std::fs::read_to_string(&path)
            && let Ok(info) = serde_json::from_str::<DaemonInfo>(&contents)
        {
            return Some(info);
        }
        current = dir.parent().map(|p| p.to_path_buf());
    }
    None
}

/// Read the user-wide daemon endpoint used by clients outside a daemon project.
pub fn find_user_daemon() -> Option<DaemonInfo> {
    user_daemon_path().and_then(|path| read_info_file(&path))
}

/// Path to the user-wide daemon endpoint, when a user data directory is available.
pub fn user_daemon_path() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(|base| PathBuf::from(base).join("kxai").join("daemon.json"));
    }

    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|base| PathBuf::from(base).join("kxai").join("daemon.json"))
        .or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(|base| PathBuf::from(base).join("kxai").join("daemon.json"))
        })
        .or_else(|| {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("kxai")
                    .join("daemon.json")
            })
        })
}

/// Path to the port file within a project root.
pub fn daemon_port_path(project_root: &Path) -> PathBuf {
    project_root.join(PORT_FILE)
}

/// Write (or update) the daemon port file.
pub fn write_port_file(project_root: &Path, info: &DaemonInfo) -> Result<(), ClientError> {
    write_info_file(&daemon_port_path(project_root), info)
}

/// Write the user-wide daemon endpoint. Returns `None` when no user directory exists.
pub fn write_user_port_file(info: &DaemonInfo) -> Result<Option<PathBuf>, ClientError> {
    let Some(path) = user_daemon_path() else {
        return Ok(None);
    };
    write_info_file(&path, info)?;
    Ok(Some(path))
}

/// Remove the daemon port file.
pub fn remove_port_file(project_root: &Path) {
    let path = project_root.join(PORT_FILE);
    let _ = std::fs::remove_file(&path);
}

/// Remove a project endpoint only when it still describes this daemon.
pub fn remove_port_file_if_matches(project_root: &Path, info: &DaemonInfo) {
    remove_info_file_if_matches(&daemon_port_path(project_root), info);
}

/// Remove the user endpoint only when it still describes this daemon.
pub fn remove_user_port_file(info: &DaemonInfo) {
    if let Some(path) = user_daemon_path() {
        remove_info_file_if_matches(&path, info);
    }
}

/// Read `daemon.json` from a specific path (used by manual connect).
pub fn read_port_file(path: &Path) -> Result<DaemonInfo, ClientError> {
    let contents = std::fs::read_to_string(path)?;
    let info = serde_json::from_str(&contents)?;
    Ok(info)
}

fn read_info_file(path: &Path) -> Option<DaemonInfo> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|contents| serde_json::from_str(&contents).ok())
}

fn write_info_file(path: &Path, info: &DaemonInfo) -> Result<(), ClientError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(info)?)?;
    Ok(())
}

fn remove_info_file_if_matches(path: &Path, expected: &DaemonInfo) {
    if read_info_file(path)
        .is_some_and(|actual| actual.pid == expected.pid && actual.port == expected.port)
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Return a default `DaemonInfo` at the default port (used as fallback).
pub fn default_daemon_info() -> DaemonInfo {
    DaemonInfo {
        port: DEFAULT_DAEMON_PORT,
        pid: 0,
        version: "unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kxai-discovery-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    #[test]
    fn conditional_cleanup_does_not_remove_a_newer_endpoint() {
        let root = test_dir("cleanup");
        let old = DaemonInfo {
            pid: 1,
            port: 41001,
            version: "old".into(),
        };
        let new = DaemonInfo {
            pid: 2,
            port: 41002,
            version: "new".into(),
        };
        write_port_file(&root, &new).unwrap();

        remove_port_file_if_matches(&root, &old);
        assert_eq!(find_daemon(&root).unwrap().port, new.port);

        remove_port_file_if_matches(&root, &new);
        assert!(find_daemon(&root).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
