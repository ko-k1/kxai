//! Statistics over the tasks a daemon lists, for `koteli-cli task stats`
//! ([design](../../../docs/core/adaptive-orchestration.md#statistics-over-recorded-tasks-design)).
//!
//! A pure computation over `task.list`: no daemon, store, or I/O, so every
//! client can show the same numbers.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::task::TaskSummary;

/// What the listed tasks add up to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TaskStats {
    /// Every listed task.
    pub tasks: usize,
    /// Tasks with no parent in the list.
    pub top_level: usize,
    pub sub_tasks: usize,
    /// Tasks by state (`Merged`, `Failed`, `RetryExhausted`, …).
    pub by_state: BTreeMap<String, usize>,
    /// Top-level tasks by the mode their plan chose.
    pub by_mode: BTreeMap<String, usize>,
    /// Top-level tasks with no plan: the daemon keeps plans only until it
    /// restarts.
    pub plan_not_kept: usize,
    pub attempts: AttemptStats,
    pub split: SplitStats,
    pub failed_after_sub_task: FailedAfterSubTask,
    pub time: TimeStats,
    pub cost: CostStats,
}

/// Dispatches and why they failed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AttemptStats {
    pub total: usize,
    /// Tasks dispatched more than once.
    pub retried_tasks: usize,
    /// Failed or retried attempts by failure class (`checks`, `deadline`, …).
    pub failed_by_class: BTreeMap<String, usize>,
    /// Failed check runs by check name.
    pub failed_checks: BTreeMap<String, usize>,
}

/// Tasks a coordinator split into steps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SplitStats {
    pub coordinators: usize,
    /// Steps across their plans.
    pub steps: usize,
    pub most_steps: usize,
    /// Steps that joined two or more coupled targets.
    pub coupled_steps: usize,
    pub most_targets_in_a_step: usize,
    /// Coordinators that started more sub-tasks than their plan had steps:
    /// a re-plan joined steps after one failed.
    pub re_planned: usize,
}

/// Parents that failed although a sub-task of theirs had passed: on a
/// retry, those sub-tasks run again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FailedAfterSubTask {
    pub parents: usize,
    /// Of all parents that had sub-tasks.
    pub of_parents: usize,
    /// What the passed sub-tasks cost, in millionths of a dollar.
    pub passed_sub_task_micro_usd: u64,
}

/// Where time went, summed over every attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TimeStats {
    pub queued_ms: u64,
    pub agent_ms: u64,
    /// The part of `agent_ms` spent waiting for a human.
    pub human_wait_ms: u64,
    pub workflow_ms: u64,
    /// Each check's total duration by name.
    pub checks_ms: BTreeMap<String, u64>,
}

/// What the top-level tasks cost with their sub-tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CostStats {
    pub micro_usd: u64,
    /// Tokens no price covered.
    pub unpriced_tokens: u64,
}

const FAILED_STATES: [&str; 2] = ["Failed", "RetryExhausted"];

impl TaskStats {
    /// Compute the statistics of `tasks`, as `task.list` returns them.
    pub fn from_tasks(tasks: &[TaskSummary]) -> Self {
        let ids: HashSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
        let mut children: HashMap<&str, Vec<&TaskSummary>> = HashMap::new();
        for task in tasks {
            if let Some(parent) = task.parent_id.as_deref().filter(|id| ids.contains(id)) {
                children.entry(parent).or_default().push(task);
            }
        }
        let mut stats = Self {
            tasks: tasks.len(),
            ..Self::default()
        };
        for task in tasks {
            *stats.by_state.entry(task.state.clone()).or_default() += 1;
            let top_level = !task.parent_id.as_deref().is_some_and(|id| ids.contains(id));
            if top_level {
                stats.top_level += 1;
                match &task.plan {
                    Some(plan) => *stats.by_mode.entry(plan.mode.clone()).or_default() += 1,
                    None => stats.plan_not_kept += 1,
                }
                if let Some(cost) = task
                    .timing
                    .as_ref()
                    .and_then(|timing| timing.tree_cost.or(timing.cost))
                {
                    stats.cost.micro_usd += cost.micro_usd;
                    stats.cost.unpriced_tokens += cost.unpriced_tokens;
                }
            } else {
                stats.sub_tasks += 1;
            }
            stats.add_attempts(task);
            let own = children
                .get(task.id.as_str())
                .map_or(&[][..], Vec::as_slice);
            stats.add_split(task, own.len());
            stats.add_failed_after_sub_task(task, own);
        }
        stats
    }

    fn add_attempts(&mut self, task: &TaskSummary) {
        let Some(timing) = &task.timing else {
            return;
        };
        self.time.queued_ms += timing.queued_ms.unwrap_or(0);
        self.attempts.total += timing.attempts.len();
        if timing.attempts.len() > 1 {
            self.attempts.retried_tasks += 1;
        }
        for attempt in &timing.attempts {
            if let Some(class) = &attempt.failure {
                *self
                    .attempts
                    .failed_by_class
                    .entry(class.clone())
                    .or_default() += 1;
            }
            self.time.agent_ms += attempt.agent_ms.unwrap_or(0);
            self.time.human_wait_ms += attempt.human_wait_ms;
            self.time.workflow_ms += attempt.workflow_ms.unwrap_or(0);
            for check in &attempt.checks {
                if check.status == "failed" {
                    *self
                        .attempts
                        .failed_checks
                        .entry(check.name.clone())
                        .or_default() += 1;
                }
                if let Some(duration) = check.duration_ms {
                    *self.time.checks_ms.entry(check.name.clone()).or_default() += duration;
                }
            }
        }
    }

    fn add_split(&mut self, task: &TaskSummary, sub_tasks: usize) {
        let Some(plan) = task
            .plan
            .as_ref()
            .filter(|plan| plan.runs_as == "coordinator")
        else {
            return;
        };
        self.split.coordinators += 1;
        self.split.steps += plan.steps.len();
        self.split.most_steps = self.split.most_steps.max(plan.steps.len());
        for step in &plan.steps {
            if step.len() >= 2 {
                self.split.coupled_steps += 1;
            }
            self.split.most_targets_in_a_step = self.split.most_targets_in_a_step.max(step.len());
        }
        // WHY from the count: a re-plan is logged, not recorded; its joined
        // step is one sub-task more than the plan's steps.
        if sub_tasks > plan.steps.len() {
            self.split.re_planned += 1;
        }
    }

    fn add_failed_after_sub_task(&mut self, task: &TaskSummary, sub_tasks: &[&TaskSummary]) {
        if sub_tasks.is_empty() {
            return;
        }
        self.failed_after_sub_task.of_parents += 1;
        if !FAILED_STATES.contains(&task.state.as_str()) {
            return;
        }
        let passed: Vec<_> = sub_tasks
            .iter()
            .filter(|sub_task| sub_task.state == "Merged")
            .collect();
        if passed.is_empty() {
            return;
        }
        self.failed_after_sub_task.parents += 1;
        self.failed_after_sub_task.passed_sub_task_micro_usd += passed
            .iter()
            .filter_map(|sub_task| {
                sub_task
                    .timing
                    .as_ref()
                    .and_then(|timing| timing.tree_cost.or(timing.cost))
            })
            .map(|cost| cost.micro_usd)
            .sum::<u64>();
    }

    /// How every client shows the statistics, one line each.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Tasks: {} ({} top-level, {} sub-tasks); {}",
            self.tasks,
            self.top_level,
            self.sub_tasks,
            counts(&self.by_state)
        )];
        let mut modes = counts(&self.by_mode);
        if self.plan_not_kept > 0 {
            if !modes.is_empty() {
                modes.push_str(", ");
            }
            modes.push_str(&format!(
                "{} plan not kept (from before a daemon restart)",
                self.plan_not_kept
            ));
        }
        lines.push(format!("Modes: {}", or_none(modes)));
        lines.push(format!(
            "Attempts: {} ({} tasks retried); failed by class: {}; failed checks: {}",
            self.attempts.total,
            self.attempts.retried_tasks,
            or_none(counts(&self.attempts.failed_by_class)),
            or_none(counts(&self.attempts.failed_checks)),
        ));
        lines.push(format!(
            "Split tasks: {} coordinators, {} steps (most {}), {} coupled steps (most {} targets), {} re-planned (counted from sub-tasks)",
            self.split.coordinators,
            self.split.steps,
            self.split.most_steps,
            self.split.coupled_steps,
            self.split.most_targets_in_a_step,
            self.split.re_planned,
        ));
        lines.push(format!(
            "Failed after a sub-task passed: {} of {} parents; passed sub-tasks cost {}",
            self.failed_after_sub_task.parents,
            self.failed_after_sub_task.of_parents,
            usd(self.failed_after_sub_task.passed_sub_task_micro_usd),
        ));
        let checks: Vec<String> = self
            .time
            .checks_ms
            .iter()
            .map(|(name, ms)| format!("{name} {}", seconds(*ms)))
            .collect();
        lines.push(format!(
            "Time: queued {}, agent {} (human wait {}), workflow {}; checks: {}",
            seconds(self.time.queued_ms),
            seconds(self.time.agent_ms),
            seconds(self.time.human_wait_ms),
            seconds(self.time.workflow_ms),
            or_none(checks.join(", ")),
        ));
        let mut cost = format!("Cost: {}", usd(self.cost.micro_usd));
        if self.cost.unpriced_tokens > 0 {
            cost.push_str(&format!(
                " (+{} unpriced tokens)",
                self.cost.unpriced_tokens
            ));
        }
        lines.push(cost);
        lines
    }
}

fn counts(map: &BTreeMap<String, usize>) -> String {
    map.iter()
        .map(|(name, count)| format!("{count} {name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn or_none(text: String) -> String {
    if text.is_empty() { "none".into() } else { text }
}

fn seconds(ms: u64) -> String {
    format!("{:.1}s", ms as f64 / 1000.0)
}

fn usd(micro_usd: u64) -> String {
    format!("${:.4}", micro_usd as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::{TaskAttempt, TaskCheckRun, TaskCost, TaskPlan, TaskTiming};

    fn task(id: &str, parent: Option<&str>, state: &str) -> TaskSummary {
        TaskSummary {
            id: id.into(),
            parent_id: parent.map(str::to_owned),
            state: state.into(),
            ..TaskSummary::default()
        }
    }

    fn plan(mode: &str, runs_as: &str, steps: &[&[&str]]) -> Option<TaskPlan> {
        Some(TaskPlan {
            mode: mode.into(),
            runs_as: runs_as.into(),
            steps: steps
                .iter()
                .map(|step| step.iter().map(|target| (*target).to_owned()).collect())
                .collect(),
            ..TaskPlan::default()
        })
    }

    fn attempt(
        outcome: &str,
        failure: Option<&str>,
        check: Option<(&str, &str, u64)>,
    ) -> TaskAttempt {
        TaskAttempt {
            outcome: outcome.into(),
            failure: failure.map(str::to_owned),
            agent_ms: Some(1_000),
            human_wait_ms: 100,
            workflow_ms: Some(500),
            checks: check
                .map(|(name, status, ms)| TaskCheckRun {
                    name: name.into(),
                    status: status.into(),
                    duration_ms: Some(ms),
                    timed_out: false,
                })
                .into_iter()
                .collect(),
            ..TaskAttempt::default()
        }
    }

    fn timing(attempts: Vec<TaskAttempt>, micro_usd: u64) -> Option<TaskTiming> {
        Some(TaskTiming {
            queued_ms: Some(10),
            attempts,
            tree_cost: Some(TaskCost {
                micro_usd,
                ..TaskCost::default()
            }),
            ..TaskTiming::default()
        })
    }

    /// The five shapes the design names: a single-file task, a split task
    /// with a coupled step, a re-planned split task, a parent that failed
    /// after a sub-task merged, and a task rejected once then committed.
    fn fixture() -> Vec<TaskSummary> {
        let mut single = task("single", None, "Merged");
        single.plan = plan("single", "worker", &[&["a.rs"]]);
        single.timing = timing(
            vec![attempt(
                "committed",
                None,
                Some(("TypeCheck", "passed", 200)),
            )],
            1_000,
        );

        let mut split = task("split", None, "Merged");
        split.plan = plan(
            "small-multi-agent",
            "coordinator",
            &[&["a.rs", "b.rs"], &["c.rs"]],
        );
        split.timing = timing(vec![attempt("committed", None, None)], 3_000);
        let split_steps = [
            task("split-1", Some("split"), "Merged"),
            task("split-2", Some("split"), "Merged"),
        ];

        let mut replanned = task("replanned", None, "Merged");
        replanned.plan = plan("small-multi-agent", "coordinator", &[&["d.rs"], &["e.rs"]]);
        let replanned_steps = [
            task("replanned-1", Some("replanned"), "Failed"),
            task("replanned-2", Some("replanned"), "Cancelled"),
            task("replanned-joined", Some("replanned"), "Merged"),
        ];

        let mut failed_parent = task("failed-parent", None, "RetryExhausted");
        failed_parent.plan = plan("single", "worker", &[&["src/"]]);
        let mut passed_child = task("passed-child", Some("failed-parent"), "Merged");
        passed_child.timing = timing(vec![attempt("committed", None, None)], 2_500);

        let mut retried = task("retried", None, "Merged");
        retried.plan = None;
        retried.timing = timing(
            vec![
                attempt("retried", Some("checks"), Some(("Tests", "failed", 4_000))),
                attempt("committed", None, Some(("Tests", "passed", 3_000))),
            ],
            5_000,
        );

        let mut tasks = vec![
            single,
            split,
            replanned,
            failed_parent,
            passed_child,
            retried,
        ];
        tasks.extend(split_steps);
        tasks.extend(replanned_steps);
        tasks
    }

    #[test]
    fn counts_each_shape_the_design_names() {
        let stats = TaskStats::from_tasks(&fixture());

        assert_eq!((stats.tasks, stats.top_level, stats.sub_tasks), (11, 5, 6));
        assert_eq!(stats.by_state["Merged"], 8);
        assert_eq!(stats.by_state["RetryExhausted"], 1);
        assert_eq!(stats.by_mode["single"], 2);
        assert_eq!(stats.by_mode["small-multi-agent"], 2);
        assert_eq!(stats.plan_not_kept, 1);

        assert_eq!(stats.attempts.total, 5);
        assert_eq!(stats.attempts.retried_tasks, 1);
        assert_eq!(stats.attempts.failed_by_class["checks"], 1);
        assert_eq!(stats.attempts.failed_checks["Tests"], 1);
        assert!(!stats.attempts.failed_checks.contains_key("TypeCheck"));

        assert_eq!(
            stats.split,
            SplitStats {
                coordinators: 2,
                steps: 4,
                most_steps: 2,
                coupled_steps: 1,
                most_targets_in_a_step: 2,
                re_planned: 1,
            }
        );
        assert_eq!(
            stats.failed_after_sub_task,
            FailedAfterSubTask {
                parents: 1,
                of_parents: 3,
                passed_sub_task_micro_usd: 2_500,
            }
        );

        assert_eq!(stats.time.queued_ms, 40);
        assert_eq!(stats.time.agent_ms, 5_000);
        assert_eq!(stats.time.human_wait_ms, 500);
        assert_eq!(stats.time.workflow_ms, 2_500);
        assert_eq!(stats.time.checks_ms["Tests"], 7_000);
        assert_eq!(stats.time.checks_ms["TypeCheck"], 200);
        // Top-level only: the passed child's cost is inside its parent's.
        assert_eq!(stats.cost.micro_usd, 9_000);
    }

    #[test]
    fn a_task_whose_parent_is_not_listed_is_top_level_and_nothing_is_counted_twice() {
        let orphan = task("orphan", Some("gone"), "Merged");
        let stats = TaskStats::from_tasks(&[orphan]);
        assert_eq!((stats.top_level, stats.sub_tasks), (1, 0));
        assert_eq!(stats.failed_after_sub_task.of_parents, 0);
        assert_eq!(TaskStats::from_tasks(&[]), TaskStats::default());
    }

    #[test]
    fn lines_name_each_number_and_the_limits() {
        let lines = TaskStats::from_tasks(&fixture()).lines();
        assert_eq!(
            lines[0],
            "Tasks: 11 (5 top-level, 6 sub-tasks); 1 Cancelled, 1 Failed, 8 Merged, 1 RetryExhausted"
        );
        assert_eq!(
            lines[1],
            "Modes: 2 single, 2 small-multi-agent, 1 plan not kept (from before a daemon restart)"
        );
        assert_eq!(
            lines[2],
            "Attempts: 5 (1 tasks retried); failed by class: 1 checks; failed checks: 1 Tests"
        );
        assert_eq!(
            lines[3],
            "Split tasks: 2 coordinators, 4 steps (most 2), 1 coupled steps (most 2 targets), 1 re-planned (counted from sub-tasks)"
        );
        assert_eq!(
            lines[4],
            "Failed after a sub-task passed: 1 of 3 parents; passed sub-tasks cost $0.0025"
        );
        assert_eq!(
            lines[5],
            "Time: queued 0.0s, agent 5.0s (human wait 0.5s), workflow 2.5s; checks: Tests 7.0s, TypeCheck 0.2s"
        );
        assert_eq!(lines[6], "Cost: $0.0090");
    }
}
