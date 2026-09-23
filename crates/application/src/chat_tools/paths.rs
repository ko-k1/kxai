//! Paths as a turn names them versus as an enclosing root names them.
//!
//! WHY: a turn may be rooted in a subdirectory of the project, while the task
//! repository and the code index name files from the project root. Tools
//! translate at their boundary so the model only ever sees its own paths.

use std::path::Path;

/// Where `inner` sits inside `outer`, as a `/`-joined prefix that is empty
/// when they are the same directory. Both sides are canonicalized, so `..`
/// segments and symlinks cannot place `inner` outside `outer`.
pub(crate) fn root_prefix(outer: &Path, inner: &Path) -> Result<String, String> {
    let canonical = |path: &Path| {
        std::fs::canonicalize(path)
            .map_err(|error| format!("{} is unavailable: {error}", path.display()))
    };
    let outer = canonical(outer)?;
    let inner = canonical(inner)?;
    let relative = inner
        .strip_prefix(&outer)
        .map_err(|_| format!("{} is outside {}", inner.display(), outer.display()))?;
    Ok(relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/"))
}

/// `target`, relative to the inner root, as the outer root names it. A
/// trailing `/` survives, and `.` becomes the prefix's directory form.
pub(crate) fn to_outer(prefix: &str, target: &str) -> String {
    match (prefix.is_empty(), target) {
        (true, _) => target.to_owned(),
        (false, ".") => format!("{prefix}/"),
        (false, _) => format!("{prefix}/{target}"),
    }
}

/// An outer-relative `path` as the inner root names it, or `None` when it
/// lies outside the inner root.
pub(crate) fn to_inner<'a>(prefix: &str, path: &'a str) -> Option<&'a str> {
    if prefix.is_empty() {
        return Some(path);
    }
    match path.strip_prefix(prefix)?.strip_prefix('/')? {
        "" => Some("."),
        rest => Some(rest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_map_between_an_inner_root_and_its_outer_root() {
        let cases = [
            ("", "src/lib.rs", "src/lib.rs"),
            ("", ".", "."),
            ("", "src/", "src/"),
            ("crate", "src/lib.rs", "crate/src/lib.rs"),
            ("crate", ".", "crate/"),
            ("crate", "src/", "crate/src/"),
            ("a/b", "x.rs", "a/b/x.rs"),
        ];
        for (prefix, inner, outer) in cases {
            assert_eq!(to_outer(prefix, inner), outer, "{prefix}: {inner}");
            assert_eq!(to_inner(prefix, outer), Some(inner), "{prefix}: {outer}");
        }
        // A shared text prefix is not a shared directory.
        assert_eq!(to_inner("crate", "crates/x.rs"), None);
        assert_eq!(to_inner("crate", "elsewhere/x.rs"), None);
    }

    #[test]
    fn a_prefix_is_found_only_for_a_root_inside_the_other() {
        let base = tempfile::tempdir().unwrap();
        let outer = base.path().join("project");
        std::fs::create_dir_all(outer.join("crate/src")).unwrap();
        std::fs::create_dir_all(base.path().join("elsewhere")).unwrap();

        assert_eq!(root_prefix(&outer, &outer).as_deref(), Ok(""));
        assert_eq!(
            root_prefix(&outer, &outer.join("crate").join("src")).as_deref(),
            Ok("crate/src")
        );
        // `..` cannot step out once both sides are canonical.
        assert!(root_prefix(&outer, &outer.join("..").join("elsewhere")).is_err());
        assert!(root_prefix(&outer, &base.path().join("elsewhere")).is_err());
        assert!(root_prefix(&outer, &outer.join("missing")).is_err());
    }
}
