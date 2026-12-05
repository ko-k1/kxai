//! Which tests a failed `cargo test --quiet --no-fail-fast` run failed, by
//! the target cargo names to run them again (I-085 S2).
//!
//! WHY by target: two crates of one workspace can each hold a test of the
//! same path (`tests::checks_value`), and only the target tells a test the
//! change broke from one that was failing before it. Cargo prints each
//! failing test binary's `failures:` list on stdout and, in the same order,
//! one `error: test failed, to rerun pass `<target>`` line on stderr; the
//! two are paired by position.

use std::collections::BTreeSet;

/// Most failed tests one listing names before it counts the rest.
const MAX_LISTED: usize = 12;

/// One failed test: the target cargo names (`-p corpus --lib`) and the
/// test's path within it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FailedTest {
    pub(super) target: String,
    pub(super) name: String,
}

/// The tests one failed run failed, in the order cargo printed them, each
/// with the lines it printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TestFailures {
    tests: Vec<(FailedTest, Vec<String>)>,
}

impl TestFailures {
    /// Read a failed run's output, or `None` when it does not say which
    /// tests alone failed it: a build error, a test binary that crashed
    /// before its summary, or output cut off. Such a run cannot be compared
    /// with another, so it keeps its verdict.
    pub(super) fn parse(stdout: &str, stderr: &str) -> Option<Self> {
        let targets = rerun_targets(stderr)?;
        let sections = failed_sections(stdout);
        if targets.is_empty() || sections.len() != targets.len() {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut tests = Vec::new();
        for (target, section) in targets.into_iter().zip(sections) {
            if section.is_empty() {
                return None;
            }
            for (name, lines) in section {
                let test = FailedTest {
                    target: target.clone(),
                    name,
                };
                if seen.insert(test.clone()) {
                    tests.push((test, lines));
                }
            }
        }
        Some(Self { tests })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }

    /// Each failed test's path, for the `test:` criteria.
    pub(super) fn names(&self) -> Vec<String> {
        self.tests
            .iter()
            .map(|(test, _)| test.name.clone())
            .collect()
    }

    /// These failures split into the ones `base` does not have (the
    /// change's) and the ones it has too (there before the change).
    pub(super) fn split_by(&self, base: &Self) -> (Self, Self) {
        let before: BTreeSet<&FailedTest> = base.tests.iter().map(|(test, _)| test).collect();
        let (old, new): (Vec<_>, Vec<_>) = self
            .tests
            .iter()
            .cloned()
            .partition(|(test, _)| before.contains(test));
        (Self { tests: new }, Self { tests: old })
    }

    /// The failed tests by target, as one line: `a, b (`-p x --lib`); c
    /// (`-p y --lib`)`, past [`MAX_LISTED`] counted.
    pub(super) fn listing(&self) -> String {
        let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
        for (test, _) in self.tests.iter().take(MAX_LISTED) {
            match groups.last_mut() {
                Some((target, names)) if *target == test.target => names.push(&test.name),
                _ => groups.push((&test.target, vec![&test.name])),
            }
        }
        let mut listing = groups
            .iter()
            .map(|(target, names)| format!("{} (`{target}`)", names.join(", ")))
            .collect::<Vec<_>>()
            .join("; ");
        if self.tests.len() > MAX_LISTED {
            listing.push_str(&format!("; and {} more", self.tests.len() - MAX_LISTED));
        }
        listing
    }

    /// What the failed tests printed (each one's `---- <name> stdout ----`
    /// block), at most `max` lines.
    pub(super) fn printed(&self, max: usize) -> Vec<String> {
        self.tests
            .iter()
            .flat_map(|(_, lines)| lines.iter().cloned())
            .take(max)
            .collect()
    }
}

/// The target of each `to rerun pass` line on `stderr`, in order, or `None`
/// when stderr holds any other error (the build failed, or cargo could not
/// run the tests).
fn rerun_targets(stderr: &str) -> Option<Vec<String>> {
    let mut targets = Vec::new();
    let mut in_summary = false;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if let Some(target) = rerun_target(trimmed) {
            targets.push(target.to_owned());
            in_summary = false;
            continue;
        }
        if trimmed.starts_with("error: ")
            && (trimmed.ends_with(" targets failed:") || trimmed.ends_with(" target failed:"))
        {
            in_summary = true;
            continue;
        }
        // WHY skipped: `--no-fail-fast`'s summary repeats the targets.
        if in_summary && trimmed.starts_with('`') {
            continue;
        }
        in_summary = false;
        if trimmed.starts_with("error") {
            return None;
        }
    }
    Some(targets)
}

fn rerun_target(line: &str) -> Option<&str> {
    [
        "error: test failed, to rerun pass `",
        "error: doctest failed, to rerun pass `",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))
    .and_then(|rest| rest.strip_suffix('`'))
}

/// Each failed test binary's section of `stdout`, in order: its failed
/// tests, each with what it printed.
fn failed_sections(stdout: &str) -> Vec<Vec<(String, Vec<String>)>> {
    let mut sections = Vec::new();
    let mut section: Vec<&str> = Vec::new();
    for line in stdout.lines() {
        if line.starts_with("test result: ") {
            if line.starts_with("test result: FAILED") {
                sections.push(failed_tests_of(&section));
            }
            section.clear();
        } else {
            section.push(line);
        }
    }
    sections
}

/// The failed tests one binary's `section` lists after its last
/// `failures:`, each with its `---- <name> stdout ----` block.
fn failed_tests_of(section: &[&str]) -> Vec<(String, Vec<String>)> {
    let Some(list) = section.iter().rposition(|line| line.trim() == "failures:") else {
        return Vec::new();
    };
    section[list + 1..]
        .iter()
        .map(|line| line.trim())
        .filter(|name| !name.is_empty())
        .map(|name| (name.to_owned(), printed_by(&section[..list], name)))
        .collect()
}

/// The lines `name` printed: its `---- <name> stdout ----` header and what
/// follows up to the next header or the list of failures.
fn printed_by(section: &[&str], name: &str) -> Vec<String> {
    let header = format!("---- {name} stdout ----");
    let Some(start) = section.iter().position(|line| line.trim() == header) else {
        return Vec::new();
    };
    std::iter::once(header.clone())
        .chain(
            section[start + 1..]
                .iter()
                .take_while(|line| !line.starts_with("---- ") && line.trim() != "failures:")
                .filter(|line| !line.trim().is_empty() && !line.starts_with("note: run with"))
                .map(|line| (*line).to_owned()),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured 2026-12-05 from `cargo test --workspace --quiet
    /// --no-fail-fast` (cargo 1.100): crates `a` and `b` each fail
    /// `tests::same_name`, and `b`'s integration test `it` fails too.
    const STDOUT: &str = "\nrunning 2 tests\n. 1/2\ntests::same_name --- FAILED\n\nfailures:\n\n\
        ---- tests::same_name stdout ----\n\nthread 'tests::same_name' (1111189) panicked at \
        crates/a/src/lib.rs:4:30:\nassertion `left == right` failed\n  left: 1\n right: 2\n\
        note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\n\
        failures:\n    tests::same_name\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; \
        0 measured; 0 filtered out; finished in 0.00s\n\n\nrunning 0 tests\n\ntest result: ok. \
        0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n\n\
        running 2 tests\n. 1/2\ntests::same_name --- FAILED\n\nfailures:\n\n\
        ---- tests::same_name stdout ----\n\nthread 'tests::same_name' (1111193) panicked at \
        crates/b/src/lib.rs:4:30:\nassertion `left == right` failed\n  left: 1\n right: 2\n\
        note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\n\
        failures:\n    tests::same_name\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; \
        0 measured; 0 filtered out; finished in 0.02s\n\n\nrunning 1 test\n\
        integration_fails --- FAILED\n\nfailures:\n\n---- integration_fails stdout ----\n\n\
        thread 'integration_fails' (1111195) panicked at crates/b/tests/it.rs:1:34:\nboom\n\
        note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\n\
        failures:\n    integration_fails\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; \
        0 measured; 0 filtered out; finished in 0.00s\n";
    const STDERR: &str = "error: test failed, to rerun pass `-p a --lib`\n\
        error: test failed, to rerun pass `-p b --lib`\n\
        error: test failed, to rerun pass `-p b --test it`\n\
        error: 3 targets failed:\n    `-p a --lib`\n    `-p b --lib`\n    `-p b --test it`\n";

    fn test(target: &str, name: &str) -> FailedTest {
        FailedTest {
            target: target.into(),
            name: name.into(),
        }
    }

    fn tests_of(failures: &TestFailures) -> Vec<FailedTest> {
        failures
            .tests
            .iter()
            .map(|(test, _)| test.clone())
            .collect()
    }

    #[test]
    fn each_failed_test_is_named_with_its_target() {
        let failures = TestFailures::parse(STDOUT, STDERR).expect("comparable");

        assert_eq!(
            tests_of(&failures),
            [
                test("-p a --lib", "tests::same_name"),
                test("-p b --lib", "tests::same_name"),
                test("-p b --test it", "integration_fails"),
            ]
        );
        assert_eq!(
            failures.listing(),
            "tests::same_name (`-p a --lib`); tests::same_name (`-p b --lib`); \
             integration_fails (`-p b --test it`)"
        );
        assert_eq!(
            failures.printed(3),
            [
                "---- tests::same_name stdout ----",
                "thread 'tests::same_name' (1111189) panicked at crates/a/src/lib.rs:4:30:",
                "assertion `left == right` failed",
            ]
        );
    }

    #[test]
    fn a_test_of_the_same_name_in_another_crate_is_a_new_failure() {
        let with_change = TestFailures::parse(STDOUT, STDERR).unwrap();
        // Without the change only `a` failed.
        let base_stderr = "error: test failed, to rerun pass `-p a --lib`\n";
        let base_stdout = STDOUT.split("running 0 tests").next().unwrap();
        let base = TestFailures::parse(base_stdout, base_stderr).unwrap();

        let (new, old) = with_change.split_by(&base);

        assert_eq!(
            tests_of(&new),
            [
                test("-p b --lib", "tests::same_name"),
                test("-p b --test it", "integration_fails"),
            ]
        );
        assert_eq!(tests_of(&old), [test("-p a --lib", "tests::same_name")]);
        assert!(
            new.printed(20)
                .iter()
                .any(|line| line.contains("crates/b/src/lib.rs"))
        );
        assert!(
            !new.printed(20)
                .iter()
                .any(|line| line.contains("crates/a/"))
        );
    }

    #[test]
    fn a_run_that_does_not_say_which_tests_failed_is_not_comparable() {
        // A test target that did not compile.
        let compile = "error[E0308]: mismatched types\n --> crates/b/tests/it.rs:1:1\n\
            error: could not compile `b` (test \"it\") due to 1 previous error\n";
        assert_eq!(TestFailures::parse("", compile), None);
        // A test binary that crashed before its summary: one rerun line,
        // no failed section.
        let crashed = "error: test failed, to rerun pass `-p a --lib`\n\nCaused by:\n  \
            process didn't exit successfully: `deps/a-1` (signal: 6, SIGABRT)\n";
        assert_eq!(TestFailures::parse("\nrunning 2 tests\n", crashed), None);
        // Output that lost a section.
        let cut = STDOUT.split("running 0 tests").next().unwrap();
        assert_eq!(TestFailures::parse(cut, STDERR), None);
        // A failed command that ran no test.
        assert_eq!(
            TestFailures::parse("", "error: no such command: `tset`\n"),
            None
        );
        assert_eq!(TestFailures::parse("", ""), None);
    }

    #[test]
    fn a_long_listing_counts_what_it_leaves_out() {
        let names: Vec<String> = (0..15).map(|n| format!("t{n}")).collect();
        let stdout = format!(
            "failures:\n{}\n\ntest result: FAILED. 0 passed; 15 failed\n",
            names
                .iter()
                .map(|name| format!("    {name}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let failures =
            TestFailures::parse(&stdout, "error: test failed, to rerun pass `--lib`\n").unwrap();

        assert_eq!(failures.names().len(), 15);
        assert!(
            failures.listing().ends_with("t11 (`--lib`); and 3 more"),
            "{}",
            failures.listing()
        );
    }
}
