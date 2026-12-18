use koteli_protocol::TaskSummary;
use koteli_shared::id::TaskId;

use crate::error::CliResult;
use crate::gateway::TaskGateway;
use crate::output::format::{self, OutputFormat};

pub(super) async fn list_tasks(
    gateway: &mut impl TaskGateway,
    output: OutputFormat,
) -> CliResult<String> {
    let tasks = gateway.list_tasks().await?;
    match output {
        OutputFormat::Text if tasks.is_empty() && gateway.runs_coding_tasks() == Some(false) => {
            Ok(format::no_coding_tasks())
        }
        OutputFormat::Text => render_task_list(tasks),
        OutputFormat::Json => format::render_json(&tasks),
    }
}

/// Statistics over the tasks the daemon serving this project lists
/// ([design](../../../../../docs/core/adaptive-orchestration.md#statistics-over-recorded-tasks-design)).
pub(super) async fn task_stats(
    gateway: &mut impl TaskGateway,
    output: OutputFormat,
) -> CliResult<String> {
    let tasks = gateway.list_tasks().await?;
    let stats = koteli_protocol::TaskStats::from_tasks(&tasks);
    match output {
        OutputFormat::Text if tasks.is_empty() && gateway.runs_coding_tasks() == Some(false) => {
            Ok(format::no_coding_tasks())
        }
        OutputFormat::Text if tasks.is_empty() => Ok("No tasks.\n".into()),
        OutputFormat::Text => Ok(stats.lines().into_iter().map(|line| line + "\n").collect()),
        OutputFormat::Json => format::render_json(&stats),
    }
}

fn render_task_list(tasks: Vec<TaskSummary>) -> CliResult<String> {
    if tasks.is_empty() {
        return Ok("No tasks.\n".into());
    }
    // Child tasks follow their parent, indented; the session column names
    // the chat session the task belongs to (ADR-0012).
    let rows = koteli_protocol::task_tree(&tasks)
        .into_iter()
        .map(|(depth, task)| {
            let description = if depth == 0 {
                task.description.clone()
            } else {
                format!("{}└ {}", "  ".repeat(depth - 1), task.description)
            };
            vec![
                task.id.clone(),
                task.session_label(),
                description,
                task.kind.clone(),
                task.state.clone(),
                task.verification_label().to_owned(),
            ]
        })
        .collect::<Vec<_>>();
    Ok(format::render_table(
        &[
            "ID",
            "Session",
            "Description",
            "Kind",
            "State",
            "Verification",
        ],
        &rows,
    ))
}

pub(super) async fn task_status(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    let summary = gateway.get_task(task_id).await?;
    if output == OutputFormat::Json {
        return format::render_json(&summary);
    }
    let risk = summary.risk_label().to_owned();
    let verification = summary.verification_line();
    let plan = summary
        .plan
        .as_ref()
        .map_or_else(|| "-".into(), |plan| plan.line());
    let complexity = summary
        .plan
        .as_ref()
        .and_then(|plan| plan.complexity.as_ref())
        .map_or_else(|| "-".into(), |complexity| complexity.line());
    let routed = summary
        .plan
        .as_ref()
        .and_then(|plan| plan.routed.as_ref())
        .map_or_else(|| "-".into(), |route| route.line());
    let score = summary.score.as_ref().map(koteli_protocol::TaskScore::line);
    let mut rows = vec![
        vec!["Task ID".into(), summary.id],
        vec!["Description".into(), summary.description],
        vec!["Kind".into(), summary.kind],
        vec!["State".into(), summary.state],
        vec![
            "Session".into(),
            summary.session.unwrap_or_else(|| "-".into()),
        ],
        vec![
            "Parent".into(),
            summary.parent_id.unwrap_or_else(|| "-".into()),
        ],
        vec![
            "Handoff".into(),
            summary
                .handoff
                .as_ref()
                .map_or_else(|| "-".into(), koteli_protocol::TaskHandoff::line),
        ],
        vec!["Risk".into(), risk],
        vec!["Verification".into(), verification],
        vec!["Plan".into(), plan],
        vec!["Complexity".into(), complexity],
        vec!["Routed".into(), routed],
    ];
    // WHY only while queued: a running task's order is settled.
    if let Some(score) = score {
        rows.insert(4, vec!["Score".into(), score]);
    }
    rows.extend(
        summary
            .checks
            .iter()
            .map(|check| vec![format!("Check {}", check.name), check.line()]),
    );
    if let Some(timing) = &summary.timing {
        rows.extend(
            timing
                .rows()
                .into_iter()
                .map(|(field, value)| vec![field, value]),
        );
    }
    Ok(format::render_table(&["Field", "Value"], &rows))
}

/// `task cost <id>`: one task's cost and where its time went, from the same
/// record `task status` reads (I-082 F9).
pub(super) async fn task_cost_of(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    let summary = gateway.get_task(task_id).await?;
    if output == OutputFormat::Json {
        return format::render_json(&serde_json::json!({
            "task_id": summary.id,
            "description": summary.description,
            "state": summary.state,
            "timing": summary.timing,
        }));
    }
    let mut rows = vec![
        vec!["Task ID".into(), summary.id],
        vec!["Description".into(), summary.description],
        vec!["State".into(), summary.state],
    ];
    match &summary.timing {
        Some(timing) => {
            rows.extend(
                timing
                    .rows()
                    .into_iter()
                    .map(|(field, value)| vec![field, value]),
            );
            // WHY said: no Cost row read as a task that cost nothing.
            if timing.cost.is_none() {
                rows.push(vec![
                    "Cost".into(),
                    "- (no [prices] in ~/.koteli/koteli.toml)".into(),
                ]);
            }
        }
        // WHY said: an empty table reads as a task that cost nothing.
        None => rows.push(vec![
            "Cost".into(),
            "- (the daemon keeps no timing for this task)".into(),
        ]),
    }
    Ok(format::render_table(&["Field", "Value"], &rows))
}

pub(super) async fn cancel_task(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    gateway.cancel_task(task_id).await?;
    match output {
        OutputFormat::Text => Ok(format!("Cancellation request sent for task {task_id}\n")),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "action": "cancellation_requested"
        })),
    }
}

pub(super) async fn approve_task(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    deny: bool,
    output: OutputFormat,
) -> CliResult<String> {
    let approved = gateway.approve_task(task_id, deny).await?;
    match output {
        OutputFormat::Text => Ok(if approved {
            format!("Approved the merge of task {task_id}\n")
        } else {
            format!("Refused the merge of task {task_id}\n")
        }),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "action": if approved { "merge_approved" } else { "merge_refused" },
        })),
    }
}

pub(super) async fn retry_task(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    fresh: bool,
    output: OutputFormat,
) -> CliResult<String> {
    // WHY print the new id: a retry is a new task, and only its id lets you
    // follow it with `trace` or `task status`.
    let retry = gateway.retry_task(task_id, fresh).await?;
    let new_task_id = retry.new_task_id;
    match output {
        OutputFormat::Text => Ok(match &retry.resume {
            Some(resume) => format!("Retried task {task_id} as {new_task_id}, {resume}\n"),
            None => format!("Retried task {task_id} as {new_task_id}\n"),
        }),
        OutputFormat::Json => {
            let mut json = serde_json::json!({
                "task_id": task_id.to_string(),
                "action": "retry_requested",
                "new_task_id": new_task_id.to_string(),
            });
            if let Some(resume) = retry.resume {
                json["resume"] = resume.into();
            }
            format::render_json(&json)
        }
    }
}

/// Who each queued task waits on, one line each (I-057 S4).
pub async fn task_waits(
    gateway: &mut impl crate::gateway::WaitsGateway,
    output: OutputFormat,
) -> CliResult<String> {
    let result = gateway.task_waits().await?;
    if output == OutputFormat::Json {
        return serde_json::to_string(&result)
            .map(|json| format!("{json}\n"))
            .map_err(crate::error::CliError::internal);
    }
    if result.waits.is_empty() {
        return Ok("No task waits.\n".into());
    }
    Ok(result
        .waits
        .iter()
        .map(|wait| {
            format!(
                "{} waits on {} ({})\n",
                wait.task_id, wait.waits_on, wait.kind
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    struct Waiting(Vec<koteli_protocol::TaskWait>);

    #[async_trait::async_trait]
    impl crate::gateway::WaitsGateway for Waiting {
        async fn task_waits(&mut self) -> CliResult<koteli_protocol::TaskWaitsResult> {
            Ok(koteli_protocol::TaskWaitsResult {
                waits: self.0.clone(),
            })
        }
    }

    #[tokio::test]
    async fn waits_read_one_per_line_or_say_none() {
        let mut gateway = Waiting(vec![koteli_protocol::TaskWait {
            task_id: "task-b".into(),
            waits_on: "task-a".into(),
            kind: "domain".into(),
        }]);
        assert_eq!(
            task_waits(&mut gateway, OutputFormat::Text).await.unwrap(),
            "task-b waits on task-a (domain)\n"
        );
        assert_eq!(
            task_waits(&mut Waiting(Vec::new()), OutputFormat::Text)
                .await
                .unwrap(),
            "No task waits.\n"
        );
    }

    use async_trait::async_trait;
    use koteli_protocol::{
        TaskAttempt, TaskCheck, TaskCheckRun, TaskComplexity, TaskPlan, TaskRoute, TaskTiming,
    };

    use crate::error::CliError;

    use super::*;

    struct FakeTaskGateway {
        tasks: Vec<TaskSummary>,
        cancelled: Vec<TaskId>,
        retried: Vec<TaskId>,
        retry_as: TaskId,
        approved: Vec<(TaskId, bool)>,
    }

    struct FailingTaskGateway;

    /// A daemon that lists no task and says whether it runs coding tasks.
    struct NoTasks(Option<bool>);

    #[async_trait]
    impl TaskGateway for NoTasks {
        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Ok(Vec::new())
        }

        async fn get_task(&mut self, _: &TaskId) -> CliResult<TaskSummary> {
            unreachable!("the test lists tasks only")
        }

        async fn cancel_task(&mut self, _: &TaskId) -> CliResult<()> {
            unreachable!("the test lists tasks only")
        }

        async fn retry_task(&mut self, _: &TaskId, _: bool) -> CliResult<crate::gateway::Retry> {
            unreachable!("the test lists tasks only")
        }

        async fn approve_task(&mut self, _: &TaskId, _: bool) -> CliResult<bool> {
            unreachable!("the test lists tasks only")
        }

        fn runs_coding_tasks(&self) -> Option<bool> {
            self.0
        }
    }

    /// I-101 M2: a daemon without coding tasks says why it lists none, in
    /// the sentence it refuses one with; the JSON stays the empty list.
    #[tokio::test]
    async fn a_daemon_without_coding_tasks_says_why_it_lists_none() {
        let sentence = "This daemon runs no coding tasks, so it keeps no tasks, agents, or world: start it with `[subagents] run_coding_task = true` in koteli.toml to run them.\n";
        let off = Some(false);
        assert_eq!(
            list_tasks(&mut NoTasks(off), OutputFormat::Text)
                .await
                .unwrap(),
            sentence
        );
        assert_eq!(
            task_stats(&mut NoTasks(off), OutputFormat::Text)
                .await
                .unwrap(),
            sentence
        );
        for said in [Some(true), None] {
            let listed = list_tasks(&mut NoTasks(said), OutputFormat::Text).await;
            assert_eq!(listed.unwrap(), "No tasks.\n");
            let stats = task_stats(&mut NoTasks(said), OutputFormat::Text).await;
            assert_eq!(stats.unwrap(), "No tasks.\n");
        }
        for json in [
            list_tasks(&mut NoTasks(off), OutputFormat::Json)
                .await
                .unwrap(),
            task_stats(&mut NoTasks(off), OutputFormat::Json)
                .await
                .unwrap(),
        ] {
            assert!(!json.contains("coding"), "{json}");
        }
        assert_eq!(
            list_tasks(&mut NoTasks(off), OutputFormat::Json)
                .await
                .unwrap(),
            list_tasks(&mut NoTasks(None), OutputFormat::Json)
                .await
                .unwrap()
        );
    }

    #[async_trait]
    impl TaskGateway for FakeTaskGateway {
        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Ok(self.tasks.clone())
        }

        async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary> {
            self.tasks
                .iter()
                .find(|task| task.id == task_id.to_string())
                .cloned()
                .ok_or_else(|| CliError::InvalidInput(format!("task {task_id} not found")))
        }

        async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()> {
            self.cancelled.push(*task_id);
            Ok(())
        }

        async fn retry_task(
            &mut self,
            task_id: &TaskId,
            fresh: bool,
        ) -> CliResult<crate::gateway::Retry> {
            self.retried.push(*task_id);
            Ok(crate::gateway::Retry {
                new_task_id: self.retry_as,
                resume: (!fresh).then(|| "resuming from turn 4 with 1 restored file".into()),
            })
        }

        async fn approve_task(&mut self, task_id: &TaskId, deny: bool) -> CliResult<bool> {
            self.approved.push((*task_id, deny));
            Ok(!deny)
        }
    }

    #[async_trait]
    impl TaskGateway for FailingTaskGateway {
        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn get_task(&mut self, _task_id: &TaskId) -> CliResult<TaskSummary> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn cancel_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn retry_task(
            &mut self,
            _task_id: &TaskId,
            _fresh: bool,
        ) -> CliResult<crate::gateway::Retry> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn approve_task(&mut self, task_id: &TaskId, _deny: bool) -> CliResult<bool> {
            Err(CliError::InvalidInput(format!(
                "task {task_id} is not waiting for a merge approval"
            )))
        }
    }

    fn fake_gateway(task_id: TaskId) -> FakeTaskGateway {
        FakeTaskGateway {
            tasks: vec![TaskSummary {
                score: None,
                id: task_id.to_string(),
                description: "Refactor CLI".into(),
                kind: "refactor".into(),
                state: "Running".into(),
                created_at: "2026-07-26T00:00:00Z".into(),
                session: None,
                parent_id: None,
                handoff: None,
                risk: Some("high".into()),
                verification: Some("PARTIAL".into()),
                verification_detail: None,
                checks: vec![
                    TaskCheck {
                        name: "Syntax".into(),
                        status: "passed".into(),
                        message: None,
                    },
                    TaskCheck {
                        name: "TypeCheck".into(),
                        status: "skipped".into(),
                        message: Some(format!("no checkout\n{}", "x".repeat(300))),
                    },
                ],
                plan: Some(TaskPlan {
                    mode: "single".into(),
                    runs_as: "worker".into(),
                    steps: vec![vec!["src/cli.rs".into()]],
                    reasons: vec!["one writable target".into()],
                    unresolved: Vec::new(),
                    complexity: Some(TaskComplexity {
                        score: "0.23".into(),
                        tier: "fast".into(),
                        factors: vec!["files 1 (+0.03)".into(), "security 1 (+0.15)".into()],
                    }),
                    routed: Some(TaskRoute {
                        profile: "fast".into(),
                        from: "powerful".into(),
                        reason: "$0.2500 left of $0.2500: 25000 tokens on powerful-model, \
                                 625000 tokens on fast-model"
                            .into(),
                    }),
                    after: Vec::new(),
                }),
                timing: Some(TaskTiming {
                    queued_ms: Some(350),
                    attempts: vec![TaskAttempt {
                        outcome: "retried".into(),
                        agent_ms: Some(41_230),
                        workflow_ms: Some(203_400),
                        checks: vec![TaskCheckRun {
                            name: "Tests".into(),
                            status: "failed".into(),
                            duration_ms: Some(120_000),
                            timed_out: true,
                        }],
                        ..TaskAttempt::default()
                    }],
                    cost: Some(koteli_protocol::TaskCost {
                        micro_usd: 183_000,
                        unpriced_tokens: 0,
                    }),
                    prices_as_of: Some("2026-11-03".into()),
                    tree_cost: Some(koteli_protocol::TaskCost {
                        micro_usd: 600_000,
                        unpriced_tokens: 0,
                    }),
                }),
            }],
            cancelled: Vec::new(),
            retried: Vec::new(),
            retry_as: TaskId::new(),
            approved: Vec::new(),
        }
    }

    #[test]
    fn the_list_nests_child_tasks_and_names_their_session() {
        let task = |id: &str, description: &str, parent: Option<&str>| TaskSummary {
            id: id.into(),
            description: description.into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: String::new(),
            session: Some("0123456789abcdef".into()),
            parent_id: parent.map(Into::into),
            ..Default::default()
        };
        let list = render_task_list(vec![
            task("task-a", "touch both files", None),
            task("task-b", "touch both files — src/b.rs", Some("task-a")),
        ])
        .unwrap();
        let lines: Vec<&str> = list.lines().collect();
        let parent = lines
            .iter()
            .position(|line| line.contains("task-a"))
            .unwrap();
        assert!(
            lines[parent + 1].contains("└ touch both files — src/b.rs"),
            "{list}"
        );
        assert!(lines[parent].contains("01234567"), "{list}");
        assert!(
            lines.iter().any(|line| line.contains("| Session ")),
            "{list}"
        );
    }

    #[tokio::test]
    async fn task_status_shows_a_stale_task_with_what_changed_and_the_list_keeps_the_label() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);
        gateway.tasks[0].verification = Some("STALE".into());
        gateway.tasks[0].verification_detail =
            Some("was VERIFIED; changed since: src/cli.rs".into());

        let status = task_status(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        let list = list_tasks(&mut gateway, OutputFormat::Text).await.unwrap();

        let verification = status
            .lines()
            .find(|line| line.trim_start().starts_with("Verification "))
            .unwrap_or_else(|| panic!("no Verification row: {status}"));
        assert!(
            verification.contains("STALE (was VERIFIED; changed since: src/cli.rs)"),
            "{status}"
        );
        assert!(
            list.lines()
                .any(|line| line.contains("Refactor CLI") && line.contains("STALE")),
            "{list}"
        );
        assert!(
            !list.contains("changed since"),
            "the list column stays short: {list}"
        );
    }

    #[tokio::test]
    async fn approve_answers_a_waiting_merge_and_says_which_way() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);

        let allowed = approve_task(&mut gateway, &task_id, false, OutputFormat::Text)
            .await
            .unwrap();
        let refused = approve_task(&mut gateway, &task_id, true, OutputFormat::Json)
            .await
            .unwrap();

        assert_eq!(allowed, format!("Approved the merge of task {task_id}\n"));
        let json: serde_json::Value = serde_json::from_str(&refused).unwrap();
        assert_eq!(json["action"], "merge_refused");
        assert_eq!(gateway.approved, [(task_id, false), (task_id, true)]);

        let error = approve_task(&mut FailingTaskGateway, &task_id, false, OutputFormat::Text)
            .await
            .unwrap_err();
        assert_eq!(error.exit_status(), 2, "nothing waits: invalid input");
    }

    #[tokio::test]
    async fn one_tasks_cost_names_its_attempts_and_cost_and_an_unknown_id_fails() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);

        let text = task_cost_of(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();

        let row = |field: &str| {
            text.lines()
                .find(|line| line.trim_start().starts_with(field))
                .unwrap_or_else(|| panic!("no {field} row: {text}"))
                .to_owned()
        };
        assert!(row("Task ID").contains(&task_id.to_string()), "{text}");
        assert!(row("Attempt 1").contains("retried; agent 41.2s"), "{text}");
        assert!(
            row("Cost ").contains("$0.1830 (prices as of 2026-11-03)"),
            "{text}"
        );
        assert!(row("Cost with sub-tasks").contains("$0.6000"), "{text}");
        assert!(!text.contains("Check "), "only the cost: {text}");
        let json = task_cost_of(&mut gateway, &task_id, OutputFormat::Json)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["timing"]["cost"]["micro_usd"], 183_000);

        gateway.tasks[0].timing.as_mut().unwrap().cost = None;
        let unpriced = task_cost_of(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        assert!(
            unpriced.contains("- (no [prices] in ~/.koteli/koteli.toml)"),
            "{unpriced}"
        );

        let unknown = task_cost_of(&mut gateway, &TaskId::new(), OutputFormat::Text).await;
        assert!(
            matches!(unknown, Err(CliError::InvalidInput(_))),
            "{unknown:?}"
        );
    }

    #[tokio::test]
    async fn fake_gateway_drives_list_status_cancel_and_retry_use_cases() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);

        let list = list_tasks(&mut gateway, OutputFormat::Text).await.unwrap();
        let status = task_status(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        let cancel = cancel_task(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        let retry = retry_task(&mut gateway, &task_id, true, OutputFormat::Text)
            .await
            .unwrap();

        assert!(list.contains("Refactor CLI"));
        assert!(
            list.lines().any(|line| line.contains("| Verification")),
            "{list}"
        );
        assert!(
            list.lines()
                .any(|line| line.contains("Refactor CLI") && line.contains("PARTIAL")),
            "{list}"
        );
        assert!(status.contains("Running"));
        let row = |field: &str| {
            status
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{field} ")))
                .unwrap_or_else(|| panic!("no {field} row: {status}"))
                .to_owned()
        };
        assert!(row("Risk").contains("high"), "{status}");
        assert!(row("Verification").contains("PARTIAL"), "{status}");
        assert!(
            row("Plan").contains("single (worker), 1 step: [src/cli.rs]"),
            "{status}"
        );
        assert!(
            row("Complexity").contains("0.23 fast: files 1 (+0.03), security 1 (+0.15)"),
            "{status}"
        );
        assert!(
            row("Routed").contains(
                "fast, routed from powerful: $0.2500 left of $0.2500: 25000 tokens on \
                 powerful-model, 625000 tokens on fast-model"
            ),
            "{status}"
        );
        assert!(row("Check Syntax").contains("passed"), "{status}");
        let type_check = row("Check TypeCheck");
        assert!(
            type_check.contains("skipped (no checkout xxx") && type_check.contains("…)"),
            "the message is on one line and cut: {type_check}"
        );
        assert!(row("Queued").contains("350ms"), "{status}");
        assert!(
            row("Attempt 1")
                .contains("retried; agent 41.2s; workflow 203.4s: Tests 120.0s timed out"),
            "{status}"
        );
        assert!(
            row("Cost").contains("$0.1830 (prices as of 2026-11-03)"),
            "{status}"
        );
        assert!(row("Cost with sub-tasks").contains("$0.6000"), "{status}");
        let status_json = task_status(&mut gateway, &task_id, OutputFormat::Json)
            .await
            .unwrap();
        let status_json: serde_json::Value = serde_json::from_str(&status_json).unwrap();
        assert_eq!(status_json["timing"]["attempts"][0]["outcome"], "retried");
        assert_eq!(
            status_json["timing"]["attempts"][0]["checks"][0]["timed_out"],
            true
        );
        assert_eq!(
            cancel,
            format!("Cancellation request sent for task {task_id}\n")
        );
        assert_eq!(
            retry,
            format!("Retried task {task_id} as {}\n", gateway.retry_as)
        );
        assert_eq!(gateway.cancelled, [task_id]);
        assert_eq!(gateway.retried, [task_id]);

        let json = retry_task(&mut gateway, &task_id, true, OutputFormat::Json)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["task_id"], task_id.to_string());
        assert_eq!(json["action"], "retry_requested");
        assert_eq!(json["new_task_id"], gateway.retry_as.to_string());
        assert!(json.get("resume").is_none());

        let resumed = retry_task(&mut gateway, &task_id, false, OutputFormat::Text)
            .await
            .unwrap();
        assert_eq!(
            resumed,
            format!(
                "Retried task {task_id} as {}, resuming from turn 4 with 1 restored file\n",
                gateway.retry_as
            )
        );
    }

    #[tokio::test]
    async fn task_stats_counts_the_listed_tasks_as_text_and_json() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);

        let text = task_stats(&mut gateway, OutputFormat::Text).await.unwrap();
        let json = task_stats(&mut gateway, OutputFormat::Json).await.unwrap();

        assert!(
            text.starts_with("Tasks: 1 (1 top-level, 0 sub-tasks); 1 Running\n"),
            "{text}"
        );
        assert!(text.contains("\nCost: "), "{text}");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["tasks"], 1);
        assert_eq!(value["by_state"]["Running"], 1);

        gateway.tasks.clear();
        assert_eq!(
            task_stats(&mut gateway, OutputFormat::Text).await.unwrap(),
            "No tasks.\n"
        );
        assert!(matches!(
            task_stats(&mut FailingTaskGateway, OutputFormat::Text).await,
            Err(CliError::Unavailable(_))
        ));
    }

    #[tokio::test]
    async fn task_use_cases_preserve_unavailable_and_internal_failures() {
        let mut gateway = FailingTaskGateway;
        let task_id = TaskId::new();

        assert!(matches!(
            list_tasks(&mut gateway, OutputFormat::Text).await,
            Err(CliError::Unavailable(_))
        ));
        assert!(matches!(
            task_status(&mut gateway, &task_id, OutputFormat::Text).await,
            Err(CliError::Internal(_))
        ));
    }
}
