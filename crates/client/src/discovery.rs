use std::path::{Path, PathBuf};

use kxai_shared::protocol::DaemonInfo;

use crate::error::ClientError;

const PORT_FILE: &str = ".kxai/daemon.json";
const CONFIG_FILE: &str = "kxai.toml";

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
        if path.exists() {
            match std::fs::read_to_string(&path) {
                Ok(contents) => match serde_json::from_str::<DaemonInfo>(&contents) {
                    Ok(info) => return Some(info),
                    Err(_) => {}
                },
                Err(_) => {}
            }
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
