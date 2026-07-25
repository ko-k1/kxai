use std::path::{Path, PathBuf};

pub fn is_binary_target(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with("main.rs") || name.contains("/bin/") || name == "main.rs"
}

pub fn build_code_system_prompt(target_paths: &[PathBuf]) -> String {
    let mut parts: Vec<String> = vec![
        "You are a helpful AI assistant integrated into a development tool. \
You can have conversations, answer questions about code, and write or edit files as needed."
            .into(),
    ];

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

    parts.push(
        "When writing code:
- Follow the project's existing style and conventions.
- Use standard, idiomatic patterns for the language.
- Make sure the code would compile or run correctly given the project's setup."
            .into(),
    );

    parts.join("\n\n")
}
