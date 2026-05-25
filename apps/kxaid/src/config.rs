use std::path::{Path, PathBuf};

use kxai_infrastructure::sandbox::SandboxConfig;
use serde::Deserialize;

/// Optional TOML config file at `.kxai/kxai.toml` (project root).
/// CLI flags override these values.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DaemonConfig {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<SandboxConfig>,
}

impl DaemonConfig {
    pub fn load(project_root: &Path) -> Self {
        let path = project_root.join(".kxai/kxai.toml");
        match std::fs::read_to_string(&path) {
            Ok(contents) => toml::from_str(&contents).unwrap_or_else(|e| {
                eprintln!("warning: failed to parse {}: {e}", path.display());
                DaemonConfig::default()
            }),
            Err(_) => DaemonConfig::default(),
        }
    }
}
