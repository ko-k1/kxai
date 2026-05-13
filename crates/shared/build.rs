use std::env;
use std::path::Path;

fn main() {
    const VAR: &str = "KXAI_LIB_SEARCH_PATH";
    let path_str = env::var(VAR).unwrap_or_default().trim().to_string();

    if path_str.is_empty() {
        eprintln!(
            "error: {} must be set to a valid native library search path before building",
            VAR
        );
        std::process::exit(1);
    }

    let path = Path::new(&path_str);
    if !path.exists() {
        eprintln!(
            "error: {} is set to '{}' but that path does not exist",
            VAR,
            path.display()
        );
        std::process::exit(1);
    }

    println!("cargo:rustc-link-search=native={}", path.display());
}
