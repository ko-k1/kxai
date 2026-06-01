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

/// Path to the port file within a project root.
pub fn daemon_port_path(project_root: &Path) -> PathBuf {
    project_root.join(PORT_FILE)
}

/// Write (or update) the daemon port file.
pub fn write_port_file(project_root: &Path, info: &DaemonInfo) -> Result<(), ClientError> {
    let dir = project_root.join(".kxai");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("daemon.json");
    let contents = serde_json::to_string_pretty(info)?;
    std::fs::write(&path, contents)?;
    Ok(())
}

/// Remove the daemon port file.
pub fn remove_port_file(project_root: &Path) {
    let path = project_root.join(PORT_FILE);
    let _ = std::fs::remove_file(&path);
}

/// Read `daemon.json` from a specific path (used by manual connect).
pub fn read_port_file(path: &Path) -> Result<DaemonInfo, ClientError> {
    let contents = std::fs::read_to_string(path)?;
    let info = serde_json::from_str(&contents)?;
    Ok(info)
}

/// Return a default `DaemonInfo` at the default port (used as fallback).
pub fn default_daemon_info() -> DaemonInfo {
    DaemonInfo {
        port: DEFAULT_DAEMON_PORT,
        pid: 0,
        version: "unknown".into(),
    }
}
