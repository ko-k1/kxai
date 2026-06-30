use std::path::PathBuf;

use kxai_infrastructure::repository::Repository;
use kxai_shared::task::Task;

use super::prompt::is_binary_target;

pub async fn assemble_context(task: &Task, repo: &dyn Repository) -> String {
    let mut context_parts = vec![format!("task: {}", task.description)];

    for path in task.target_paths() {
        match repo.read_file(&path).await {
            Ok(bytes) => {
                let content = String::from_utf8_lossy(&bytes);
                if is_binary_target(&path) {
                    context_parts.push(format!(
                        "file: {} (binary crate entry point -- requires fn main())\n{}",
                        path.display(),
                        content
                    ));
                } else {
                    context_parts.push(format!("file: {}\n{}", path.display(), content));
                }
            }
            Err(e) => {
                tracing::warn!(
                    task = %task.id,
                    path = %path.display(),
                    "failed to read target file, skipping: {e} (target may be a directory or missing)"
                );
            }
        }
    }

    if let Ok(bytes) = repo.read_file(&PathBuf::from("Cargo.toml")).await {
        let content = String::from_utf8_lossy(&bytes);
        context_parts.push(format!("file: Cargo.toml\n{}", content));
    } else {
        tracing::debug!(
            task = %task.id,
            "no Cargo.toml found, agent may be working in a non-Rust project"
        );
    }

    context_parts.join("\n\n")
}
