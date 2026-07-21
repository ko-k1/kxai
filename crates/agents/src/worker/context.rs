use std::path::PathBuf;

use kxai_core::tool::ChatMessage;
use kxai_infrastructure::repository::Repository;
use kxai_shared::task::Task;

use super::prompt::is_binary_target;

pub async fn assemble_context(task: &Task, repo: &dyn Repository) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::user_instruction(
        format!("task: {}", task.description),
        "worker_task_description",
    )];

    for path in task.target_paths() {
        match repo.read_file(&path).await {
            Ok(bytes) => {
                let content = String::from_utf8_lossy(&bytes);
                if is_binary_target(&path) {
                    messages.push(ChatMessage::untrusted_user(
                        format!(
                            "file: {} (binary crate entry point -- requires fn main())\n{}",
                            path.display(),
                            content
                        ),
                        format!("repository_file:{}", path.display()),
                    ));
                } else {
                    messages.push(ChatMessage::untrusted_user(
                        format!("file: {}\n{}", path.display(), content),
                        format!("repository_file:{}", path.display()),
                    ));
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
        messages.push(ChatMessage::untrusted_user(
            format!("file: Cargo.toml\n{}", content),
            "repository_file:Cargo.toml",
        ));
    } else {
        tracing::debug!(
            task = %task.id,
            "no Cargo.toml found, agent may be working in a non-Rust project"
        );
    }

    messages
}
