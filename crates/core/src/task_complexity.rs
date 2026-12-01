//! Rule-based complexity score of a task, and the model tier it selects.
//!
//! The model router's complexity scoring
//! ([model router](../../../docs/operations/model-router.md#complexity-scoring)):
//! weighted factors known before the change exists — how much the task may
//! change, what depends on it, how its targets couple, what its risk
//! factors put at stake, how many areas it spans, whether it is new work,
//! how many files of other packages use it, how many of its targets no
//! test covers, and, for a retry, what the rejected attempt changed. No model is involved, so the same task and structure always get
//! the same score.

use std::collections::BTreeSet;
use std::fmt;

use koteli_shared::task::{RiskFactor, Task};

/// The model class a score selects (the design's thresholds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelTier {
    /// Below 0.30: simple work for the cheapest model.
    Fast,
    /// Below 0.60: normal coding work.
    Balanced,
    /// 0.60 and above: complex reasoning.
    Powerful,
}

impl ModelTier {
    /// The lowercase name used in reports, logs, and profile names.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Powerful => "powerful",
        }
    }

    /// The tier a score in thousandths selects.
    pub fn for_score(thousandths: u16) -> Self {
        match thousandths {
            0..300 => Self::Fast,
            300..600 => Self::Balanced,
            _ => Self::Powerful,
        }
    }
}

/// Structure the system found around a task's targets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComplexityInputs {
    /// Files outside the targets that depend on one of them.
    pub dependents: usize,
    /// Distinct target pairs found calling or naming each other.
    pub coupled_pairs: usize,
    /// Files outside a target's package that name one: the public API at
    /// stake.
    pub public_api: usize,
    /// Target files no test covers.
    pub untested: usize,
    /// Lines added plus removed by the task's last rejected attempt; 0 on a
    /// first attempt.
    pub lines_changed: usize,
    /// `Public` items the last rejected attempt removed or re-signed.
    pub public_api_break: usize,
}

/// What one factor measured and what it added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplexityFactor {
    /// A short label for reports: `files`, `dependents`, ….
    pub name: &'static str,
    /// What was measured: a count, or 1 for a present yes/no factor.
    pub measured: usize,
    /// What the factor added to the score, in thousandths.
    pub thousandths: u16,
}

impl fmt::Display for ComplexityFactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} (+{})",
            self.name,
            self.measured,
            Thousandths(self.thousandths)
        )
    }
}

/// A task's complexity: its score, tier, and the factors that raised it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Complexity {
    /// The score from 0 to 1000; integer so equal inputs give equal output.
    pub thousandths: u16,
    pub tier: ModelTier,
    /// Every factor that added to the score, in table order.
    pub factors: Vec<ComplexityFactor>,
}

impl Complexity {
    /// The score as a two-decimal number, `0.42`.
    pub fn score(&self) -> String {
        Thousandths(self.thousandths).to_string()
    }
}

/// Thousandths shown as a two-decimal fraction, truncated.
struct Thousandths(u16);

impl fmt::Display for Thousandths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}", self.0 / 1000, (self.0 % 1000) / 10)
    }
}

/// Writable targets at which the files factor is full.
const FULL_FILES: usize = 8;
/// Dependent files at which the dependents factor is full.
const FULL_DEPENDENTS: usize = 10;
/// Coupled target pairs at which the coupling factor is full.
const FULL_COUPLING: usize = 5;
/// Areas beyond the first at which the cross-area factor is full.
const FULL_EXTRA_AREAS: usize = 3;
/// Files of other packages naming a target at which the public API factor
/// is full.
const FULL_PUBLIC_API: usize = 5;
/// Untested target files at which the coverage gap factor is full.
const FULL_UNTESTED: usize = 4;
/// Lines a rejected attempt changed at which the lines changed factor is
/// full.
const FULL_LINES_CHANGED: usize = 400;
/// Kinds that change what exists rather than add to it.
const MAINTENANCE_KINDS: &[&str] = &["docs", "fix", "review", "test"];

/// Score `task` with the structure found around its targets.
///
/// Weights, in thousandths: files 175, dependents 150, coupling 100,
/// security 125, persisted or build 75, cross-area 75, new work 50, public
/// API 125, coverage gap 75, lines changed 50. They sum to 1000, so a task
/// at every cap scores 1.00. Lines changed and a public API break (the rest
/// of the public API weight) measure the task's last rejected attempt, so
/// only a retry has them
/// ([design](../../../docs/operations/model-router.md#measuring-the-missing-factors-design)).
pub fn score(task: &Task, inputs: &ComplexityInputs) -> Complexity {
    let targets: Vec<String> = task
        .writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let broad = targets.iter().any(|target| is_broad(target));
    let factors = &task.brief.risk.factors;
    let security = factors
        .iter()
        .any(|factor| matches!(factor, RiskFactor::SecuritySensitive(_)));
    let persisted_or_build = factors.iter().any(|factor| {
        matches!(
            factor,
            RiskFactor::PersistedFormat(_) | RiskFactor::BuildOrRelease(_)
        )
    });
    let areas = targets
        .iter()
        .map(|target| area(target))
        .collect::<BTreeSet<_>>()
        .len();
    let new_work = !MAINTENANCE_KINDS.contains(&task.kind.as_str());

    let files = if broad { FULL_FILES } else { targets.len() };
    let public_api = share(125, inputs.public_api, FULL_PUBLIC_API);
    // WHY the remainder: a removed or re-signed public item puts the whole
    // public API at stake, however few files name it today.
    let public_api_break = if inputs.public_api_break > 0 {
        125 - public_api
    } else {
        0
    };
    let candidates = [
        ("files", targets.len(), share(175, files, FULL_FILES)),
        (
            "dependents",
            inputs.dependents,
            share(150, inputs.dependents, FULL_DEPENDENTS),
        ),
        (
            "coupling",
            inputs.coupled_pairs,
            share(100, inputs.coupled_pairs, FULL_COUPLING),
        ),
        ("security", usize::from(security), flag(125, security)),
        (
            "persisted or build",
            usize::from(persisted_or_build),
            flag(75, persisted_or_build),
        ),
        (
            "areas",
            areas,
            share(75, areas.saturating_sub(1), FULL_EXTRA_AREAS),
        ),
        ("new work", usize::from(new_work), flag(50, new_work)),
        ("public API", inputs.public_api, public_api),
        (
            "coverage gap",
            inputs.untested,
            share(75, inputs.untested, FULL_UNTESTED),
        ),
        (
            "lines changed",
            inputs.lines_changed,
            share(50, inputs.lines_changed, FULL_LINES_CHANGED),
        ),
        (
            "public API break",
            inputs.public_api_break,
            public_api_break,
        ),
    ];
    let factors: Vec<ComplexityFactor> = candidates
        .into_iter()
        .filter(|(_, _, thousandths)| *thousandths > 0)
        .map(|(name, measured, thousandths)| ComplexityFactor {
            name,
            measured,
            thousandths,
        })
        .collect();
    let thousandths = factors.iter().map(|factor| factor.thousandths).sum();
    Complexity {
        thousandths,
        tier: ModelTier::for_score(thousandths),
        factors,
    }
}

/// `weight × min(count, full) ÷ full`, rounded down.
fn share(weight: u16, count: usize, full: usize) -> u16 {
    let capped = count.min(full) as u64;
    (u64::from(weight) * capped / full as u64) as u16
}

fn flag(weight: u16, present: bool) -> u16 {
    if present { weight } else { 0 }
}

/// A directory or the whole workspace rather than one named file.
fn is_broad(target: &str) -> bool {
    target == "." || target.is_empty() || target.ends_with('/')
}

/// The part of the workspace a target belongs to: `crates/<x>` or
/// `apps/<x>`, else its first path component.
fn area(target: &str) -> String {
    let mut parts = target
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".");
    match (parts.next(), parts.next()) {
        (Some(root @ ("crates" | "apps")), Some(member)) => format!("{root}/{member}"),
        (Some(first), _) => first.to_owned(),
        (None, _) => ".".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, RiskAssessment, Scope, TaskBrief, TaskBudget, TaskState,
        ToolPermissions,
    };

    use super::*;
    use crate::task_risk;

    fn task(kind: &str, targets: &[&str]) -> Task {
        let mut task = Task {
            id: TaskId::new(),
            description: "work".into(),
            kind: kind.into(),
            state: TaskState::Pending,
            priority: 100,
            dependencies: Vec::new(),
            owner: None,
            context_refs: targets
                .iter()
                .map(|target| ContextRef {
                    kind: ContextKind::File,
                    id: (*target).into(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            session: None,
            parent: None,
            resumes: None,
            brief: TaskBrief {
                acceptance_criteria: Vec::new(),
                constraints: Vec::new(),
                risk: RiskAssessment::default(),
                handoff: None,
            },
        };
        task.brief.risk = task_risk::assess(&task);
        task
    }

    fn inputs(dependents: usize, coupled_pairs: usize) -> ComplexityInputs {
        ComplexityInputs {
            dependents,
            coupled_pairs,
            public_api: 0,
            untested: 0,
            lines_changed: 0,
            public_api_break: 0,
        }
    }

    fn after_rejection(
        inputs: ComplexityInputs,
        lines_changed: usize,
        public_api_break: usize,
    ) -> ComplexityInputs {
        ComplexityInputs {
            lines_changed,
            public_api_break,
            ..inputs
        }
    }

    fn with_untested(inputs: ComplexityInputs, untested: usize) -> ComplexityInputs {
        ComplexityInputs { untested, ..inputs }
    }

    fn with_public_api(inputs: ComplexityInputs, public_api: usize) -> ComplexityInputs {
        ComplexityInputs {
            public_api,
            ..inputs
        }
    }

    fn names(complexity: &Complexity) -> Vec<&'static str> {
        complexity
            .factors
            .iter()
            .map(|factor| factor.name)
            .collect()
    }

    #[test]
    fn a_one_file_change_runs_on_the_fast_tier() {
        let complexity = score(&task("implement", &["src/a.rs"]), &inputs(0, 0));

        assert_eq!(complexity.thousandths, 21 + 50);
        assert_eq!(complexity.tier, ModelTier::Fast);
        assert_eq!(complexity.score(), "0.07");
        assert_eq!(names(&complexity), ["files", "new work"]);
    }

    #[test]
    fn a_fix_adds_no_new_work() {
        let complexity = score(&task("fix", &["src/a.rs"]), &inputs(0, 0));

        assert_eq!(complexity.thousandths, 21);
        assert_eq!(names(&complexity), ["files"]);
    }

    #[test]
    fn coupled_targets_across_crates_with_dependents_run_balanced() {
        let targets = [
            "crates/core/src/a.rs",
            "crates/core/src/b.rs",
            "crates/shared/src/c.rs",
            "crates/shared/src/d.rs",
        ];
        let complexity = score(
            &task("implement", &targets),
            &with_public_api(inputs(5, 3), 1),
        );

        // files 4/8, dependents 5/10, coupling 3/5, one extra area of 3,
        // one file of another package naming a target.
        assert_eq!(complexity.thousandths, 87 + 75 + 60 + 25 + 50 + 25);
        assert_eq!(complexity.tier, ModelTier::Balanced);
        assert_eq!(
            names(&complexity),
            [
                "files",
                "dependents",
                "coupling",
                "areas",
                "new work",
                "public API"
            ]
        );
    }

    #[test]
    fn without_public_api_the_same_targets_run_fast() {
        let targets = [
            "crates/core/src/a.rs",
            "crates/core/src/b.rs",
            "crates/shared/src/c.rs",
            "crates/shared/src/d.rs",
        ];
        let complexity = score(&task("implement", &targets), &inputs(5, 3));

        assert_eq!(complexity.thousandths, 87 + 75 + 60 + 25 + 50);
        assert_eq!(complexity.tier, ModelTier::Fast);
        assert!(!names(&complexity).contains(&"public API"));
    }

    #[test]
    fn files_other_packages_use_raise_a_small_change() {
        // The design's worked example without its coverage gap: two
        // targets in one crate, 6 dependents, 1 coupled pair, named by 3
        // files of other crates.
        let targets = ["crates/core/src/a.rs", "crates/core/src/b.rs"];
        let complexity = score(
            &task("implement", &targets),
            &with_public_api(inputs(6, 1), 3),
        );

        assert_eq!(complexity.thousandths, 43 + 90 + 20 + 50 + 75);
        let public_api = complexity
            .factors
            .iter()
            .find(|factor| factor.name == "public API")
            .unwrap();
        assert_eq!(public_api.to_string(), "public API 3 (+0.07)");
    }

    #[test]
    fn untested_targets_lift_the_design_example_to_balanced() {
        // The design's worked example: the same two targets, neither tested.
        let targets = ["crates/core/src/a.rs", "crates/core/src/b.rs"];
        let complexity = score(
            &task("implement", &targets),
            &with_untested(with_public_api(inputs(6, 1), 3), 2),
        );

        assert_eq!(complexity.thousandths, 43 + 90 + 20 + 50 + 75 + 37);
        assert_eq!(complexity.score(), "0.31");
        assert_eq!(complexity.tier, ModelTier::Balanced);
        assert_eq!(
            complexity
                .factors
                .last()
                .map(ToString::to_string)
                .as_deref(),
            Some("coverage gap 2 (+0.03)")
        );
    }

    #[test]
    fn a_rejected_300_line_change_raises_the_design_examples_retry() {
        // The design's worked example: its retry after a rejected 300-line
        // change.
        let targets = ["crates/core/src/a.rs", "crates/core/src/b.rs"];
        let complexity = score(
            &task("implement", &targets),
            &after_rejection(with_untested(with_public_api(inputs(6, 1), 3), 2), 300, 0),
        );

        assert_eq!(complexity.thousandths, 43 + 90 + 20 + 50 + 75 + 37 + 37);
        assert_eq!(complexity.score(), "0.35");
        assert_eq!(
            complexity
                .factors
                .last()
                .map(ToString::to_string)
                .as_deref(),
            Some("lines changed 300 (+0.03)")
        );
    }

    #[test]
    fn a_public_api_break_fills_the_public_api_weight() {
        let targets = ["crates/core/src/a.rs"];
        let used = score(
            &task("fix", &targets),
            &after_rejection(with_public_api(inputs(0, 0), 3), 0, 1),
        );
        // 3 files of other packages give 75 of 125; the break adds the rest.
        assert_eq!(
            used.factors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![
                "files 1 (+0.02)",
                "public API 3 (+0.07)",
                "public API break 1 (+0.05)"
            ]
        );
        assert_eq!(used.thousandths, 21 + 75 + 50);

        let unused = score(&task("fix", &targets), &after_rejection(inputs(0, 0), 0, 2));
        assert_eq!(
            unused.factors.last().map(ToString::to_string).as_deref(),
            Some("public API break 2 (+0.12)")
        );
    }

    #[test]
    fn a_first_attempt_has_no_retry_factors() {
        let complexity = score(&task("implement", &["src/a.rs"]), &inputs(0, 0));

        let names = names(&complexity);
        assert!(!names.contains(&"lines changed"), "{names:?}");
        assert!(!names.contains(&"public API break"), "{names:?}");
    }

    #[test]
    fn tested_targets_add_no_coverage_gap() {
        let complexity = score(&task("implement", &["src/a.rs"]), &inputs(0, 0));

        assert!(!names(&complexity).contains(&"coverage gap"));
    }

    #[test]
    fn a_security_directory_with_dependents_runs_powerful() {
        let complexity = score(
            &task("implement", &["src/auth/"]),
            &with_public_api(inputs(10, 0), 5),
        );

        // A directory fills the files factor; the risk is security-sensitive.
        assert_eq!(complexity.thousandths, 175 + 150 + 125 + 50 + 125);
        assert_eq!(complexity.tier, ModelTier::Powerful);
        assert_eq!(
            complexity.factors[0].measured, 1,
            "one target, counted full"
        );
    }

    #[test]
    fn persisted_or_build_targets_add_their_weight_once() {
        let complexity = score(
            &task("fix", &["migrations/001.sql", "Cargo.toml"]),
            &inputs(0, 0),
        );

        let added = complexity
            .factors
            .iter()
            .find(|factor| factor.name == "persisted or build")
            .map(|factor| factor.thousandths);
        assert_eq!(added, Some(75));
    }

    #[test]
    fn every_factor_stops_at_its_cap() {
        let targets: Vec<String> = (0..20).map(|n| format!("area{n}/f.rs")).collect();
        let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
        let complexity = score(
            &task("implement", &targets),
            &after_rejection(
                with_untested(with_public_api(inputs(99, 99), 99), 99),
                9999,
                99,
            ),
        );

        // A break adds nothing once other packages fill the public API.
        assert_eq!(
            complexity.thousandths,
            175 + 150 + 100 + 75 + 50 + 125 + 75 + 50
        );
    }

    #[test]
    fn the_design_thresholds_pick_the_tier() {
        assert_eq!(ModelTier::for_score(0), ModelTier::Fast);
        assert_eq!(ModelTier::for_score(299), ModelTier::Fast);
        assert_eq!(ModelTier::for_score(300), ModelTier::Balanced);
        assert_eq!(ModelTier::for_score(599), ModelTier::Balanced);
        assert_eq!(ModelTier::for_score(600), ModelTier::Powerful);
        assert_eq!(ModelTier::for_score(1000), ModelTier::Powerful);
    }

    #[test]
    fn a_factor_reads_as_its_measure_and_share() {
        let complexity = score(&task("fix", &["src/a.rs", "src/b.rs"]), &inputs(0, 0));

        assert_eq!(complexity.factors[0].to_string(), "files 2 (+0.04)");
    }

    #[test]
    fn areas_group_workspace_members_and_top_level_paths() {
        assert_eq!(area("crates/core/src/a.rs"), "crates/core");
        assert_eq!(area("apps/cli/src/main.rs"), "apps/cli");
        assert_eq!(area("docs/a.md"), "docs");
        assert_eq!(area("./src/a.rs"), "src");
        assert_eq!(area("."), ".");
    }
}
