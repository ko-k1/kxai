//! Rule-based risk assessment of a task from its writable targets.
//!
//! The risk step of adaptive orchestration's decision sequence (ADR-0013,
//! slice AO1): deterministic rules over what a task may change, so policy
//! sees the same answer for the same task every time. File counts are not a
//! factor — a one-line change can cross an authentication boundary.

use koteli_shared::task::{RiskAssessment, RiskFactor, Task};

/// Words in a path that mark authentication, authorization, or secrets.
const SECURITY_WORDS: &[&str] = &[
    "acl",
    "auth",
    "authentication",
    "authn",
    "authorization",
    "authz",
    "credential",
    "credentials",
    "crypto",
    "jwt",
    "oauth",
    "password",
    "passwords",
    "permission",
    "permissions",
    "secret",
    "secrets",
    "security",
];

/// Extensions of key and certificate material.
const KEY_EXTENSIONS: &[&str] = &["crt", "key", "p12", "pem", "pfx"];

/// File names of build, dependency, and toolchain configuration.
const BUILD_FILES: &[&str] = &[
    "build.rs",
    "cargo.lock",
    "cargo.toml",
    "dockerfile",
    "go.mod",
    "go.sum",
    "makefile",
    "package-lock.json",
    "package.json",
    "pnpm-lock.yaml",
    "pyproject.toml",
    "requirements.txt",
    "rust-toolchain",
    "rust-toolchain.toml",
    "yarn.lock",
];

/// Assess the risk of `task` from its writable targets.
///
/// Each target raises each kind of factor at most once; the level is the
/// highest any factor raises.
pub fn assess(task: &Task) -> RiskAssessment {
    let factors = task
        .writable_paths()
        .iter()
        .flat_map(|path| target_factors(&path.to_string_lossy()))
        .collect();
    RiskAssessment::from_factors(factors)
}

/// Re-assess `task`'s declared risk with the paths its change wrote.
///
/// WHY: a directory target is only a broad scope, but the file a change
/// writes under it can cross an authentication boundary or a persisted
/// format (ADR-0013, AO6: new risks re-evaluate). Each changed path adds
/// the factors it raises on its own; the level never drops below the
/// declared one, and each factor appears once.
pub fn assess_changes<'a>(
    task: &Task,
    changed: impl IntoIterator<Item = &'a str>,
) -> RiskAssessment {
    let mut factors = task.brief.risk.factors.clone();
    for factor in changed.into_iter().flat_map(target_factors) {
        if !factors.contains(&factor) {
            factors.push(factor);
        }
    }
    let mut assessment = RiskAssessment::from_factors(factors);
    assessment.level = assessment.level.max(task.brief.risk.level);
    assessment
}

fn target_factors(target: &str) -> Vec<RiskFactor> {
    let unified = target.replace('\\', "/").to_lowercase();
    let components: Vec<&str> = unified.split('/').filter(|part| !part.is_empty()).collect();
    let file_name = if unified.ends_with('/') {
        None
    } else {
        components.last().copied()
    };
    let mut factors = Vec::new();

    if components.iter().any(|part| names_security(part)) || file_name.is_some_and(is_secret_file) {
        factors.push(RiskFactor::SecuritySensitive(target.to_owned()));
    }
    if components
        .iter()
        .any(|part| matches!(*part, "migration" | "migrations"))
        || file_name.is_some_and(is_schema_file)
    {
        factors.push(RiskFactor::PersistedFormat(target.to_owned()));
    }
    if unified.contains(".github/workflows/")
        || unified.starts_with(".github/workflows")
        || file_name.is_some_and(is_build_file)
    {
        factors.push(RiskFactor::BuildOrRelease(target.to_owned()));
    }
    if target == "." || unified.ends_with('/') {
        factors.push(RiskFactor::BroadScope(target.to_owned()));
    }
    factors
}

/// Whether a path component holds a security word as a whole word, so
/// `auth_service.rs` counts and `author.rs` does not.
fn names_security(component: &str) -> bool {
    component
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| SECURITY_WORDS.contains(&word))
}

fn is_secret_file(name: &str) -> bool {
    name == ".env"
        || name.starts_with(".env.")
        || extension(name).is_some_and(|ext| KEY_EXTENSIONS.contains(&ext))
}

fn is_schema_file(name: &str) -> bool {
    extension(name) == Some("sql")
        || name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "schema")
}

fn is_build_file(name: &str) -> bool {
    BUILD_FILES.contains(&name) || name.ends_with(".gradle") || name.ends_with(".gradle.kts")
}

fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| !ext.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{assess, assess_changes};
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, RiskAssessment, RiskFactor, RiskLevel, Scope, Task, TaskBudget,
        TaskState, ToolPermissions,
    };

    fn task(targets: &[(&str, Scope)]) -> Task {
        Task {
            id: TaskId::new(),
            description: "change".into(),
            kind: "implement".into(),
            state: TaskState::Pending,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: targets
                .iter()
                .map(|(id, scope)| ContextRef {
                    kind: ContextKind::File,
                    id: (*id).into(),
                    scope: *scope,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            session: None,
            parent: None,
            resumes: None,
            brief: Default::default(),
        }
    }

    fn level_of(target: &str) -> RiskLevel {
        assess(&task(&[(target, Scope::ReadWrite)])).level
    }

    #[test]
    fn each_rule_sets_its_level() {
        let cases = [
            ("src/lib.rs", RiskLevel::Low),
            ("src/author.rs", RiskLevel::Low),
            ("docs/tokenizer.md", RiskLevel::Low),
            ("src/auth/session.rs", RiskLevel::High),
            ("src/auth_service.rs", RiskLevel::High),
            ("config/Secrets.yaml", RiskLevel::High),
            (".env", RiskLevel::High),
            (".env.production", RiskLevel::High),
            ("certs/server.pem", RiskLevel::High),
            ("db/migrations/0001_init.rs", RiskLevel::High),
            ("db/init.sql", RiskLevel::High),
            ("api/schema.json", RiskLevel::High),
            ("Cargo.toml", RiskLevel::Elevated),
            ("crates/core/Cargo.toml", RiskLevel::Elevated),
            ("build.rs", RiskLevel::Elevated),
            (".github/workflows/ci.yml", RiskLevel::Elevated),
            ("app/build.gradle.kts", RiskLevel::Elevated),
            ("src/", RiskLevel::Elevated),
            (".", RiskLevel::Elevated),
            ("src/security/", RiskLevel::High),
        ];
        for (target, expected) in cases {
            assert_eq!(level_of(target), expected, "target {target}");
        }
    }

    #[test]
    fn factors_name_the_target_that_raised_them() {
        let assessment = assess(&task(&[
            ("src/auth/", Scope::ReadWrite),
            ("Cargo.toml", Scope::ReadWrite),
        ]));

        assert_eq!(assessment.level, RiskLevel::High);
        assert_eq!(
            assessment.factors,
            vec![
                RiskFactor::SecuritySensitive("src/auth/".into()),
                RiskFactor::BroadScope("src/auth/".into()),
                RiskFactor::BuildOrRelease("Cargo.toml".into()),
            ]
        );
    }

    #[test]
    fn changed_paths_add_the_factors_they_raise() {
        let mut broad = task(&[("src/", Scope::ReadWrite)]);
        broad.brief.risk = assess(&broad);

        let plain = assess_changes(&broad, ["src/lib.rs", "src/main.rs"]);
        assert_eq!(plain, broad.brief.risk);

        let raised = assess_changes(
            &broad,
            ["src/lib.rs", "src/auth/session.rs", "src/auth/session.rs"],
        );
        assert_eq!(raised.level, RiskLevel::High);
        assert_eq!(
            raised.factors,
            vec![
                RiskFactor::BroadScope("src/".into()),
                RiskFactor::SecuritySensitive("src/auth/session.rs".into()),
            ]
        );
    }

    #[test]
    fn a_declared_level_never_drops() {
        let mut declared = task(&[("src/lib.rs", Scope::ReadWrite)]);
        declared.brief.risk = RiskAssessment {
            level: RiskLevel::High,
            factors: Vec::new(),
        };

        assert_eq!(
            assess_changes(&declared, ["src/lib.rs"]).level,
            RiskLevel::High
        );
    }

    #[test]
    fn read_only_context_raises_nothing() {
        let assessment = assess(&task(&[
            ("src/auth/session.rs", Scope::ReadOnly),
            ("src/lib.rs", Scope::ReadWrite),
        ]));

        assert_eq!(assessment.level, RiskLevel::Low);
        assert!(assessment.factors.is_empty());
    }
}
