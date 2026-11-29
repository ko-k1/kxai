//! The structure factors of non-Rust targets: dependents, public API, and
//! coverage gap, from the importers the reference scanner finds (I-053 S5,
//! I-076).

use std::collections::BTreeSet;

/// The non-Rust languages whose imports the reference scanner reads.
pub(super) const NON_RUST_EXTENSIONS: &[&str] = &[
    "py", "js", "jsx", "mjs", "ts", "tsx", "go", "c", "h", "cc", "cpp", "hpp", "java", "kt", "kts",
    "rb",
];

/// What the importers of a task's non-Rust targets add to its score.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct NonRustStructure {
    /// Files outside the task's targets that import one of them.
    pub(super) dependents: BTreeSet<String>,
    /// How many of [`Self::dependents`] sit in another package than the
    /// target they import, each file once.
    pub(super) public_api: usize,
    /// Targets that are not test files and that no test file imports.
    pub(super) untested: usize,
}

/// The manifest globs that root a package of `extension`'s ecosystem; none
/// for C and C++, whose files share the project's one package.
pub(super) fn manifest_globs(extension: &str) -> &'static [&'static str] {
    match extension {
        "js" | "jsx" | "mjs" | "ts" | "tsx" => &["**/package.json"],
        "py" => &["**/pyproject.toml", "**/setup.py", "**/setup.cfg"],
        "go" => &["**/go.mod"],
        "java" | "kt" | "kts" => &["**/pom.xml", "**/build.gradle", "**/build.gradle.kts"],
        "rb" => &["**/Gemfile", "**/*.gemspec"],
        _ => &[],
    }
}

/// The file name of a `/`-separated path.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The extension of a `/`-separated path, if its file name has one.
fn extension(path: &str) -> Option<&str> {
    file_name(path)
        .rsplit_once('.')
        .map(|(_, extension)| extension)
}

/// Whether `path` lies under a directory named `directory`.
fn under(path: &str, directory: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|component| component == directory)
}

/// Whether `path` is a test file by its language's convention (I-076
/// decision 4).
pub(super) fn is_test_file(path: &str) -> bool {
    let name = file_name(path);
    match extension(path) {
        Some("js" | "jsx" | "mjs" | "ts" | "tsx") => {
            name.contains(".test.") || name.contains(".spec.") || under(path, "__tests__")
        }
        Some("py") => {
            name.starts_with("test_") || name.ends_with("_test.py") || under(path, "tests")
        }
        Some("go") => name.ends_with("_test.go"),
        Some("java" | "kt" | "kts") => format!("/{path}").contains("/src/test/"),
        Some("rb") => {
            name.ends_with("_spec.rb")
                || name.ends_with("_test.rb")
                || under(path, "spec")
                || under(path, "test")
        }
        _ => false,
    }
}

/// The package of `file`: the deepest directory of `manifests` above it
/// whose manifest belongs to `file`'s ecosystem, or the project root (`""`).
fn package_of<'a>(file: &str, manifests: &'a [String]) -> &'a str {
    let globs = extension(file).map_or(&[][..], manifest_globs);
    manifests
        .iter()
        .filter(|manifest| {
            globs.iter().any(|glob| {
                let wanted = glob.trim_start_matches("**/");
                let name = file_name(manifest);
                match wanted.strip_prefix('*') {
                    Some(suffix) => name.ends_with(suffix),
                    None => name == wanted,
                }
            })
        })
        .map(|manifest| &manifest[..manifest.len() - file_name(manifest).len()])
        .filter(|directory| file.starts_with(directory))
        .max_by_key(|directory| directory.len())
        .unwrap_or("")
}

/// The factors of `targets` from the scanner's `(importer, imported)`
/// pairs, over the project's package `manifests`.
///
/// WHY every pair, targets' own imports included: a test the task writes
/// beside its target covers it, though it is no dependent.
pub(super) fn measure(
    imports: &[(String, String)],
    targets: &[String],
    manifests: &[String],
) -> NonRustStructure {
    let outside: Vec<&(String, String)> = imports
        .iter()
        .filter(|(importer, imported)| importer != imported && !targets.contains(importer))
        .collect();
    let dependents: BTreeSet<String> = outside
        .iter()
        .map(|(importer, _)| importer.clone())
        .collect();
    let public_api = outside
        .iter()
        .filter(|(importer, imported)| {
            package_of(importer, manifests) != package_of(imported, manifests)
        })
        .map(|(importer, _)| importer)
        .collect::<BTreeSet<_>>()
        .len();
    let untested = targets
        .iter()
        .filter(|target| extension(target).is_some_and(|ext| NON_RUST_EXTENSIONS.contains(&ext)))
        .filter(|target| !is_test_file(target))
        .filter(|target| {
            !imports.iter().any(|(importer, imported)| {
                imported == *target && importer != imported && is_test_file(importer)
            })
        })
        .count();
    NonRustStructure {
        dependents,
        public_api,
        untested,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(importer, imported)| ((*importer).to_owned(), (*imported).to_owned()))
            .collect()
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn test_files_follow_each_languages_convention() {
        for (path, test) in [
            ("web/src/price.test.ts", true),
            ("web/src/price.spec.tsx", true),
            ("web/src/__tests__/price.js", true),
            ("web/src/price.ts", false),
            ("web/src/testing.ts", false),
            ("app/test_price.py", true),
            ("app/price_test.py", true),
            ("tests/price.py", true),
            ("app/price.py", false),
            ("app/tests.py", false),
            ("pkg/price_test.go", true),
            ("pkg/price.go", false),
            ("core/src/test/java/PriceTest.java", true),
            ("core/src/main/java/Price.java", false),
            ("spec/price_spec.rb", true),
            ("lib/price_test.rb", true),
            ("test/price.rb", true),
            ("lib/price.rb", false),
            ("src/price_test.c", false),
            ("README.md", false),
        ] {
            assert_eq!(is_test_file(path), test, "{path}");
        }
    }

    #[test]
    fn a_file_belongs_to_the_deepest_manifest_of_its_ecosystem() {
        let manifests = strings(&[
            "package.json",
            "web/package.json",
            "web/ui/package.json",
            "py/pyproject.toml",
            "gems/shop.gemspec",
        ]);
        for (file, package) in [
            ("web/ui/button.ts", "web/ui/"),
            ("web/api.ts", "web/"),
            ("tools/build.js", ""),
            ("web/helper.py", ""),
            ("py/app/main.py", "py/"),
            ("gems/lib/shop.rb", "gems/"),
            ("src/main.c", ""),
        ] {
            assert_eq!(package_of(file, &manifests), package, "{file}");
        }
    }

    #[test]
    fn only_importers_of_another_package_count_as_public_api() {
        let manifests = strings(&["web/package.json", "api/package.json"]);
        let imports = pairs(&[
            ("api/server.ts", "web/price.ts"),
            ("api/client.ts", "web/price.ts"),
            ("api/client.ts", "web/cart.ts"),
            ("web/cart.ts", "web/price.ts"),
        ]);

        let measured = measure(&imports, &strings(&["web/price.ts"]), &manifests);
        assert_eq!(measured.dependents.len(), 3);
        assert_eq!(measured.public_api, 2, "each file once");

        let local = measure(&imports, &strings(&["web/price.ts"]), &[]);
        assert_eq!(local.public_api, 0, "without manifests, one package");
    }

    #[test]
    fn a_target_no_test_imports_is_untested() {
        let imports = pairs(&[
            ("web/price.test.ts", "web/price.ts"),
            ("web/cart.ts", "web/tax.ts"),
        ]);
        let targets = strings(&[
            "web/price.ts",
            "web/tax.ts",
            "web/order.test.ts",
            "src/lib.rs",
            "notes.md",
        ]);

        let measured = measure(&imports, &targets, &[]);
        assert_eq!(measured.untested, 1, "only web/tax.ts");
    }

    #[test]
    fn a_test_the_task_writes_covers_its_target_without_being_its_dependent() {
        let imports = pairs(&[("web/price.test.ts", "web/price.ts")]);
        let targets = strings(&["web/price.ts", "web/price.test.ts"]);

        let measured = measure(&imports, &targets, &[]);
        assert_eq!(measured.untested, 0);
        assert!(measured.dependents.is_empty());
    }
}
