use std::path::PathBuf;

use kxai_infrastructure::sandbox::SandboxConfig;
use serde::Deserialize;

/// Optional TOML config file at `kxai.toml` (project root).
/// CLI flags override these values.
#[derive(Debug, Clone, Deserialize)]
pub struct DaemonConfig {
    #[allow(dead_code)]
    pub port: Option<u16>,
    #[allow(dead_code)]
    pub workers: Option<usize>,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    #[allow(dead_code)]
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<SandboxConfig>,
}

impl DaemonConfig {
    pub fn load(project_root: &PathBuf) -> Self {
        let path = project_root.join("kxai.toml");
        match std::fs::read_to_string(&path) {
            Ok(contents) => toml::from_str(&contents).unwrap_or_else(|e| {
                eprintln!("warning: failed to parse {}: {e}", path.display());
                DaemonConfig::default()
            }),
            Err(_) => DaemonConfig::default(),
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            port: None,
            workers: None,
            llm_provider: None,
            llm_model: None,
            llm_base_url: None,
            llm_temperature: None,
            repo_path: None,
            http_port: None,
            sandbox: None,
        }
    }
}
