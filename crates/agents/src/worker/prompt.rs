use std::path::{Path, PathBuf};

pub fn is_binary_target(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with("main.rs") || name.contains("/bin/") || name == "main.rs"
}

/// Whether a target names Rust code, used to decide if a code hint applies.
///
/// WHY: non-code tasks (notes, reports, data) must not hear about Cargo,
/// binary crates, or compilation; Rust tasks keep the hint they rely on.
pub fn is_code_target(path: &Path) -> bool {
    if path == Path::new("Cargo.toml") {
        return true;
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
}

/// Language-neutral worker prompt: no Rust, Cargo, or binary-crate text.
///
/// WHY: Phase-1 generalization — the runtime is an orchestration cluster,
/// not a Rust-only tool. Code specifics move to an opt-in hint.
pub fn build_generic_system_prompt() -> String {
    [
        "You are a helpful AI assistant integrated into a work tool. \
You can have conversations, answer questions, and read or edit files as needed.",
        "When working:
- Follow the project's existing style and conventions.
- Use standard, idiomatic patterns for the kind of file you are editing.
- Make sure the result is complete and consistent with the project's setup.
- Describe non-file findings (analysis, research, reports) in your final answer.",
    ]
    .join("\n\n")
}

pub fn build_code_system_prompt(target_paths: &[PathBuf]) -> String {
    let mut parts = vec![build_generic_system_prompt()];
    // WHY: the generic prompt allows a findings-only answer, but a task's
    // result is its written targets; an attempt that writes none is
    // refused (I-025).
    parts.push(
        "Your task's result is the change written to its target files with the file tools. \
A description of a change is not a change: write it."
            .into(),
    );

    let has_code = target_paths.iter().any(|path| is_code_target(path));
    if has_code {
        parts.push(
            "When writing code:
- Match the surrounding language and toolchain.
- For Rust, make sure the code would compile given the project's setup."
                .into(),
        );
    }

    let has_binary = target_paths.iter().any(|path| is_binary_target(path));

    if has_binary {
        parts.push(
            "IMPORTANT: Some of the files you are editing are Rust binary crate entry points \
(files named `main.rs` or inside `src/bin/`). \
A binary crate MUST define a `fn main()` function -- the project will NOT compile without it. \
Never omit `fn main()` or replace it with a test harness. \
If you are generating a new binary crate, always include a working `main` function."
                .into(),
        );
    }

    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn generic_prompt_has_no_rust_specific_text() {
        let prompt = build_generic_system_prompt();

        assert!(prompt.contains("helpful AI assistant"));
        assert!(!prompt.contains("Rust"));
        assert!(!prompt.contains("Cargo.toml"));
        assert!(!prompt.contains("fn main"));
        assert!(!prompt.contains("binary crate"));
    }

    #[test]
    fn code_prompt_says_the_result_is_the_written_targets() {
        let prompt = build_code_system_prompt(&[PathBuf::from("notes.md")]);

        assert!(
            prompt.contains("result is the change written to its target files"),
            "{prompt}"
        );
    }

    #[test]
    fn code_prompt_omits_binary_hint_for_non_code_targets() {
        let prompt = build_code_system_prompt(&[PathBuf::from("notes.md")]);

        assert!(!prompt.contains("fn main"));
        assert!(!prompt.contains("binary crate"));
    }

    #[test]
    fn code_prompt_keeps_binary_hint_for_rust_binary() {
        let prompt = build_code_system_prompt(&[PathBuf::from("src/main.rs")]);

        assert!(prompt.contains("fn main"));
    }
}
