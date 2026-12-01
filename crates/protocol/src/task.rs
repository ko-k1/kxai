//! Task request and result DTOs.

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_summary_without_session_or_parent_keeps_its_old_shape() {
        let old = serde_json::json!({
            "id": "task-1", "description": "work", "kind": "implement",
            "state": "Running", "created_at": "2026-10-22T00:00:00Z",
        });
        let summary: TaskSummary = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(summary.session, None);
        assert_eq!(summary.parent_id, None);
        assert_eq!(serde_json::to_value(&summary).unwrap(), old);

        let owned = TaskSummary {
            session: Some("conversation-1".into()),
            parent_id: Some("task-0".into()),
            ..summary.clone()
        };
        let value = serde_json::to_value(&owned).unwrap();
        assert_eq!(value["session"], "conversation-1");
        assert_eq!(value["parent_id"], "task-0");
        assert_eq!(owned.session_label(), "conversa");
        assert_eq!(summary.risk, None);
        assert_eq!(summary.verification, None);
        assert!(summary.checks.is_empty());
        assert_eq!(summary.verification_label(), "-");
        assert_eq!(summary.timing, None);
    }

    fn retried_attempt() -> TaskAttempt {
        let check = |name: &str, status: &str, duration_ms, timed_out| TaskCheckRun {
            name: name.into(),
            status: status.into(),
            duration_ms,
            timed_out,
        };
        TaskAttempt {
            outcome: "retried".into(),
            world_version: None,
            failure: None,
            agent_ms: Some(41_230),
            human_wait_ms: 0,
            workflow_ms: Some(203_400),
            checks: vec![
                check("UTF-8", "passed", None, false),
                check("TypeCheck", "passed", Some(63_100), false),
                check("Lint", "failed", Some(20_050), false),
                check("Tests", "failed", Some(120_000), true),
            ],
            change_checks: None,
            usage: None,
            cost: None,
            stale: Vec::new(),
            questions: Vec::new(),
            assumptions: Vec::new(),
            steers: Vec::new(),
            chat_stale: Vec::new(),
        }
    }

    #[test]
    fn a_retry_from_an_older_client_or_daemon_still_decodes() {
        let params: RetryTaskParams =
            serde_json::from_value(serde_json::json!({"task_id": "task-1"})).unwrap();
        assert!(!params.fresh);
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            serde_json::json!({"task_id": "task-1"})
        );
        let result: TaskRetriedResult = serde_json::from_value(
            serde_json::json!({"retried": "task-1", "new_task_id": "task-2"}),
        )
        .unwrap();
        assert_eq!(result.resume, None);
        let resumed = TaskRetriedResult {
            resume: Some("resuming from turn 4 with 1 restored file".into()),
            ..result
        };
        assert_eq!(
            serde_json::to_value(&resumed).unwrap()["resume"],
            "resuming from turn 4 with 1 restored file"
        );
    }

    #[test]
    fn timing_field_names_are_pinned_and_empty_parts_are_left_out() {
        let timing = TaskTiming {
            queued_ms: Some(350),
            attempts: vec![retried_attempt()],
            ..TaskTiming::default()
        };
        let value = serde_json::to_value(&timing).unwrap();
        assert_eq!(value["queued_ms"], 350);
        let attempt = &value["attempts"][0];
        assert_eq!(attempt["outcome"], "retried");
        assert_eq!(attempt["agent_ms"], 41_230);
        assert_eq!(attempt["workflow_ms"], 203_400);
        assert!(attempt.get("failure").is_none());
        assert!(attempt.get("human_wait_ms").is_none());
        assert!(attempt["checks"][0].get("duration_ms").is_none());
        assert!(attempt["checks"][0].get("timed_out").is_none());
        assert_eq!(attempt["checks"][3]["timed_out"], true);
        assert_eq!(serde_json::from_value::<TaskTiming>(value).unwrap(), timing);
    }

    #[test]
    fn an_attempt_names_what_its_worker_asked_and_older_daemons_send_no_questions() {
        let attempt = TaskAttempt {
            outcome: "committed".into(),
            agent_ms: Some(95_000),
            human_wait_ms: 40_000,
            questions: vec![
                TaskQuestion {
                    question: "Store the timeout in seconds or milliseconds?".into(),
                    reply: "answered".into(),
                    answer: Some("seconds".into()),
                    waited_ms: 40_000,
                },
                TaskQuestion {
                    question: "Keep the old constant?".into(),
                    reply: "unanswered".into(),
                    answer: None,
                    waited_ms: 300_000,
                },
            ],
            ..TaskAttempt::default()
        };
        let line = attempt.line();
        assert!(
            line.contains(
                "asked \"Store the timeout in seconds or milliseconds?\": answered \"seconds\" after 40.0s"
            ),
            "{line}"
        );
        assert!(
            line.contains("asked \"Keep the old constant?\": unanswered after"),
            "{line}"
        );
        let value = serde_json::to_value(&attempt).unwrap();
        assert_eq!(value["questions"][0]["waited_ms"], 40_000);
        assert!(value["questions"][1].get("answer").is_none());
        assert_eq!(
            serde_json::from_value::<TaskAttempt>(value).unwrap(),
            attempt
        );

        let older: TaskAttempt =
            serde_json::from_value(serde_json::json!({"outcome": "running"})).unwrap();
        assert!(older.questions.is_empty());
        let bare = serde_json::to_value(&older).unwrap();
        assert!(bare.get("questions").is_none(), "{bare}");
    }

    #[test]
    fn a_handoff_and_an_inherited_assumption_read_as_one_line_each() {
        let handoff = TaskHandoff {
            from: "task-p".into(),
            intent: Some("rework src".into()),
            unknowns: vec!["whether run is public".into(), "who calls it".into()],
            assumptions: vec!["task-p-a1".into()],
        };
        assert_eq!(
            handoff.line(),
            "from task-p; intent \"rework src\"; unknowns: whether run is public; who calls it; 1 assumption"
        );
        assert_eq!(
            TaskHandoff {
                from: "task-p".into(),
                ..TaskHandoff::default()
            }
            .line(),
            "from task-p"
        );
        let inherited = TaskAssumption {
            id: "task-p-a1".into(),
            entity: "rust:src/a.rs::run#function".into(),
            statement: "returns 0".into(),
            world_version: 3,
            state: "open".into(),
            invalidated_at: None,
            invalidated_by: None,
            from_task: Some("task-p".into()),
            from_step: None,
        };
        assert_eq!(
            inherited.label(),
            "assumed src/a.rs::run#function at world v3: \"returns 0\" (open, inherited from task-p)"
        );
        let summary = TaskSummary {
            handoff: Some(handoff),
            ..TaskSummary::default()
        };
        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(value["handoff"]["from"], "task-p");
        let older: TaskSummary = serde_json::from_value(serde_json::json!({
            "id": "t", "description": "d", "kind": "k", "state": "Merged", "created_at": "now"
        }))
        .unwrap();
        assert_eq!(older.handoff, None);
    }

    #[test]
    fn an_attempt_shows_each_assumption_and_where_it_stands() {
        let attempt = TaskAttempt {
            outcome: "committed".into(),
            assumptions: vec![
                TaskAssumption {
                    id: "t-a1".into(),
                    entity: "rust:src/config.rs::parse_config#function".into(),
                    statement: "returns Result<Config>".into(),
                    world_version: 12,
                    state: "open".into(),
                    invalidated_at: None,
                    invalidated_by: None,
                    from_task: None,
                    from_step: None,
                },
                TaskAssumption {
                    id: "t-a2".into(),
                    entity: "file:src/flags.rs".into(),
                    statement: "nothing reads VERBOSE".into(),
                    world_version: 12,
                    state: "invalidated".into(),
                    invalidated_at: Some(14),
                    invalidated_by: Some("task t2".into()),
                    from_task: None,
                    from_step: None,
                },
            ],
            ..TaskAttempt::default()
        };
        let line = attempt.line();
        assert!(
            line.contains(
                "assumed src/config.rs::parse_config#function at world v12: \"returns Result<Config>\" (open)"
            ),
            "{line}"
        );
        assert!(
            line.contains("assumed src/flags.rs at world v12: \"nothing reads VERBOSE\" (invalidated by world v14, task t2)"),
            "{line}"
        );
        let value = serde_json::to_value(&attempt).unwrap();
        assert_eq!(
            value["assumptions"][0],
            serde_json::json!({"id": "t-a1", "entity": "rust:src/config.rs::parse_config#function",
                "statement": "returns Result<Config>", "world_version": 12, "state": "open"})
        );
        assert_eq!(value["assumptions"][1]["invalidated_at"], 14);
        assert_eq!(value["assumptions"][1]["invalidated_by"], "task t2");
        assert_eq!(
            serde_json::from_value::<TaskAttempt>(value).unwrap(),
            attempt
        );

        let older: TaskAttempt =
            serde_json::from_value(serde_json::json!({"outcome": "running"})).unwrap();
        assert!(older.assumptions.is_empty());
        let bare = serde_json::to_value(&older).unwrap();
        assert!(bare.get("assumptions").is_none(), "{bare}");
    }

    #[test]
    fn an_attempt_names_the_files_chat_turns_made_stale_after_other_tasks() {
        let attempt = TaskAttempt {
            outcome: "running".into(),
            stale: vec![TaskStaleRead {
                by_task: "task-a".into(),
                paths: vec!["src/a.rs".into()],
                affected: Vec::new(),
            }],
            chat_stale: vec![TaskChatStaleRead {
                by_session: "chat-1".into(),
                paths: vec!["src/b.rs".into()],
                affected: Vec::new(),
            }],
            ..TaskAttempt::default()
        };
        assert_eq!(
            attempt.line(),
            "running; stale: src/a.rs (changed by task task-a); \
             stale: src/b.rs (changed by chat chat-1)"
        );
        let value = serde_json::to_value(&attempt).unwrap();
        assert_eq!(
            value["chat_stale"],
            serde_json::json!([{"by_session": "chat-1", "paths": ["src/b.rs"]}])
        );
        assert_eq!(
            serde_json::from_value::<TaskAttempt>(value).unwrap(),
            attempt
        );
        let older = serde_json::json!({"outcome": "running"});
        assert!(
            serde_json::from_value::<TaskAttempt>(older)
                .unwrap()
                .chat_stale
                .is_empty()
        );
        assert!(
            serde_json::to_value(retried_attempt())
                .unwrap()
                .get("chat_stale")
                .is_none(),
            "absent when no chat turn made a read stale"
        );
    }

    #[test]
    fn an_attempt_names_the_files_other_commits_made_stale() {
        let attempt = TaskAttempt {
            outcome: "running".into(),
            stale: vec![
                TaskStaleRead {
                    by_task: "task-a".into(),
                    paths: vec!["src/a.rs".into(), "src/b.rs".into()],
                    affected: Vec::new(),
                },
                TaskStaleRead {
                    by_task: "task-b".into(),
                    paths: vec!["src/c.rs".into()],
                    affected: vec![
                        TaskReadDependency {
                            path: "src/d.rs".into(),
                            depends_on: "src/c.rs".into(),
                            line: 4,
                            via: None,
                        },
                        TaskReadDependency {
                            path: "src/e.rs".into(),
                            depends_on: "src/c.rs".into(),
                            line: 9,
                            via: Some("src/d.rs".into()),
                        },
                    ],
                },
                TaskStaleRead {
                    by_task: "task-c".into(),
                    paths: Vec::new(),
                    affected: vec![TaskReadDependency {
                        path: "src/e.rs".into(),
                        depends_on: "src/f.rs".into(),
                        line: 1,
                        via: None,
                    }],
                },
            ],
            ..TaskAttempt::default()
        };
        assert_eq!(
            attempt.line(),
            "running; stale: src/a.rs, src/b.rs (changed by task task-a); \
             stale: src/c.rs (changed by task task-b); \
             affected: src/d.rs:4 uses src/c.rs, src/e.rs:9 uses src/d.rs → src/c.rs (changed by task task-b); \
             affected: src/e.rs:1 uses src/f.rs (changed by task task-c)"
        );
        let value = serde_json::to_value(&attempt).unwrap();
        assert_eq!(value["stale"][0]["by_task"], "task-a");
        assert_eq!(value["stale"][0]["paths"][1], "src/b.rs");
        assert!(value["stale"][0].get("affected").is_none());
        assert_eq!(value["stale"][1]["affected"][0]["depends_on"], "src/c.rs");
        assert_eq!(
            serde_json::from_value::<TaskAttempt>(value).unwrap(),
            attempt
        );

        let older = serde_json::json!({"outcome": "running"});
        assert!(
            serde_json::from_value::<TaskAttempt>(older)
                .unwrap()
                .stale
                .is_empty()
        );
        assert!(
            serde_json::to_value(retried_attempt())
                .unwrap()
                .get("stale")
                .is_none(),
            "absent when nothing went stale"
        );
    }

    #[test]
    fn an_attempt_names_what_it_spent_and_older_daemons_send_no_usage() {
        let spent = TaskAttempt {
            outcome: "committed".into(),
            usage: Some(TaskUsage {
                model: Some("deepseek-chat".into()),
                model_calls: 4,
                estimated_calls: 1,
                input_tokens: 9_040,
                cached_input_tokens: 6_000,
                output_tokens: 830,
                first_call_input_tokens: Some(1_900),
                gateway_tokens: 300,
                review_tokens: 1_250_000,
                ..TaskUsage::default()
            }),
            ..TaskAttempt::default()
        };
        assert_eq!(
            spent.line(),
            "applied to the working tree; deepseek-chat 4 calls: 9.0k in (6.0k cached), 830 out, 1 estimated; \
             gateway 300; review 1.2M"
        );
        let value = serde_json::to_value(&spent).unwrap();
        assert_eq!(value["usage"]["input_tokens"], 9_040);
        assert_eq!(value["usage"]["first_call_input_tokens"], 1_900);
        assert!(value["usage"].get("reasoning_tokens").is_none());
        assert!(value["usage"].get("fallback_calls").is_none());
        assert_eq!(serde_json::from_value::<TaskAttempt>(value).unwrap(), spent);

        let old: TaskAttempt =
            serde_json::from_value(serde_json::json!({"outcome": "committed"})).unwrap();
        assert_eq!(old.usage, None);
        assert_eq!(TaskUsage::default().label(), None);
    }

    #[test]
    fn calls_a_fallback_answered_are_named_with_their_model() {
        let usage = TaskUsage {
            model: Some("deepseek-chat".into()),
            model_calls: 5,
            input_tokens: 4_000,
            output_tokens: 300,
            fallback_calls: vec![TaskFallbackCalls {
                model: "backup-model".into(),
                calls: 3,
                input_tokens: 2_500,
                output_tokens: 200,
                ..TaskFallbackCalls::default()
            }],
            ..TaskUsage::default()
        };
        assert_eq!(
            usage.label().as_deref(),
            Some("deepseek-chat 5 calls: 4.0k in, 300 out, 3 by backup-model")
        );
        let value = serde_json::to_value(&usage).unwrap();
        assert_eq!(
            value["fallback_calls"],
            serde_json::json!([{"model": "backup-model", "calls": 3, "input_tokens": 2_500,
                "output_tokens": 200}])
        );
        assert_eq!(serde_json::from_value::<TaskUsage>(value).unwrap(), usage);
    }

    #[test]
    fn a_cost_reads_in_dollars_with_its_unpriced_tokens_and_price_date() {
        let cost = TaskCost {
            micro_usd: 183_049,
            unpriced_tokens: 1_000,
        };
        assert_eq!(cost.label(), "$0.1830 + 1.0k tokens unpriced");
        assert_eq!(
            TaskCost {
                micro_usd: 12_345_678,
                unpriced_tokens: 0
            }
            .label(),
            "$12.3457"
        );
        let attempt = TaskAttempt {
            outcome: "committed".into(),
            usage: Some(TaskUsage {
                model: Some("deepseek-chat".into()),
                model_calls: 1,
                input_tokens: 900,
                output_tokens: 10,
                ..TaskUsage::default()
            }),
            cost: Some(TaskCost {
                micro_usd: 254,
                unpriced_tokens: 0,
            }),
            ..TaskAttempt::default()
        };
        assert_eq!(
            attempt.line(),
            "applied to the working tree; deepseek-chat 1 call: 900 in, 10 out; $0.0003"
        );
        let timing = TaskTiming {
            attempts: vec![attempt],
            cost: Some(TaskCost {
                micro_usd: 254,
                unpriced_tokens: 0,
            }),
            prices_as_of: Some("2026-11-03".into()),
            ..TaskTiming::default()
        };
        assert_eq!(
            timing.cost_label().as_deref(),
            Some("$0.0003 (prices as of 2026-11-03)")
        );
        let value = serde_json::to_value(&timing).unwrap();
        assert_eq!(value["cost"]["micro_usd"], 254);
        assert!(value["cost"].get("unpriced_tokens").is_none());
        assert!(value.get("tree_cost").is_none(), "absent without sub-tasks");
        assert_eq!(serde_json::from_value::<TaskTiming>(value).unwrap(), timing);
        assert_eq!(TaskTiming::default().cost_label(), None);
        assert!(
            timing
                .rows()
                .iter()
                .all(|(field, _)| field != "Cost with sub-tasks")
        );

        let tree = TaskTiming {
            tree_cost: Some(TaskCost {
                micro_usd: 600_000,
                unpriced_tokens: 40,
            }),
            ..timing
        };
        let rows = tree.rows();
        assert_eq!(
            rows.last(),
            Some(&(
                "Cost with sub-tasks".to_owned(),
                "$0.6000 + 40 tokens unpriced".to_owned()
            ))
        );
        let value = serde_json::to_value(&tree).unwrap();
        assert_eq!(value["tree_cost"]["micro_usd"], 600_000);
        assert_eq!(serde_json::from_value::<TaskTiming>(value).unwrap(), tree);
    }

    #[test]
    fn waits_keep_their_wire_shape() {
        let result = TaskWaitsResult {
            waits: vec![TaskWait {
                task_id: "task-b".into(),
                waits_on: "task-a".into(),
                kind: "write".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({"waits": [{"task_id": "task-b", "waits_on": "task-a", "kind": "write"}]})
        );
    }

    #[test]
    fn a_queued_task_s_score_reads_as_its_parts() {
        let score = TaskScore {
            total: 155_062,
            parts: vec![
                TaskScorePart {
                    name: "priority".into(),
                    value: 155_000,
                },
                TaskScorePart {
                    name: "waited".into(),
                    value: 12,
                },
                TaskScorePart {
                    name: "depth".into(),
                    value: 50,
                },
            ],
        };
        assert_eq!(score.line(), "155062: priority 155000, waited 12, depth 50");
        assert_eq!(
            serde_json::to_value(&score).unwrap(),
            serde_json::json!({"total": 155062, "parts": [
                {"name": "priority", "value": 155000},
                {"name": "waited", "value": 12},
                {"name": "depth", "value": 50}]})
        );
    }

    #[test]
    fn an_attempt_names_the_world_version_it_read() {
        let mut attempt = retried_attempt();
        attempt.world_version = Some(3);
        assert!(
            attempt.line().ends_with("; read at world v3"),
            "{}",
            attempt.line()
        );
        assert_eq!(serde_json::to_value(&attempt).unwrap()["world_version"], 3);
        let older = serde_json::to_value(retried_attempt()).unwrap();
        assert!(
            older.get("world_version").is_none(),
            "absent without a world"
        );
    }

    #[test]
    fn an_attempt_reads_as_one_line_naming_timed_checks() {
        assert_eq!(
            retried_attempt().line(),
            "retried; agent 41.2s; workflow 203.4s: TypeCheck 63.1s, Lint 20.0s failed, \
             Tests 120.0s timed out"
        );
        let waited = TaskAttempt {
            outcome: "failed".into(),
            failure: Some("deadline".into()),
            agent_ms: Some(900),
            human_wait_ms: 12_000,
            ..TaskAttempt::default()
        };
        assert_eq!(
            waited.line(),
            "failed (deadline); agent 900ms (12.0s waiting for a human)"
        );
        assert_eq!(TaskTiming::default().queued_label(), "-");
        let checked = TaskAttempt {
            outcome: "committed".into(),
            change_checks: Some(TaskChangeChecks {
                calls: 3,
                passed: 1,
                failed: 2,
            }),
            ..TaskAttempt::default()
        };
        assert_eq!(
            checked.line(),
            "applied to the working tree; check_change 3: 1 passed, 2 failed"
        );
        let value = serde_json::to_value(&checked).unwrap();
        assert_eq!(value["change_checks"]["calls"], 3);
        assert!(
            serde_json::to_value(&waited)
                .unwrap()
                .get("change_checks")
                .is_none()
        );
    }

    #[test]
    fn a_check_reads_as_one_line_its_message_cut() {
        let check = |message: Option<&str>| TaskCheck {
            name: "TypeCheck".into(),
            status: "failed".into(),
            message: message.map(Into::into),
        };

        assert_eq!(check(None).line(), "failed");
        assert_eq!(
            check(Some("error[E0425]\n --> src/a.rs:2:15")).line(),
            "failed (error[E0425]  --> src/a.rs:2:15)"
        );
        let long = check(Some(&"x".repeat(CHECK_MESSAGE_MAX_CHARS + 1))).line();
        assert_eq!(
            long,
            format!("failed ({}…)", "x".repeat(CHECK_MESSAGE_MAX_CHARS))
        );
        assert_eq!(summary("task-1", None).risk_label(), "low");
    }

    /// F8: a merged attempt reads as applied to the working tree, since no
    /// git commit is made; the wire word and every other outcome stay.
    #[test]
    fn a_merged_attempt_reads_applied_to_the_working_tree() {
        let attempt = |outcome: &str| TaskAttempt {
            outcome: outcome.into(),
            ..retried_attempt()
        };

        let merged = attempt("committed");
        assert_eq!(merged.outcome_words(), "applied to the working tree");
        assert!(
            merged.line().starts_with("applied to the working tree"),
            "{}",
            merged.line()
        );
        assert!(!merged.line().contains("committed"), "{}", merged.line());
        assert_eq!(
            serde_json::to_value(&merged).unwrap()["outcome"],
            "committed"
        );
        assert_eq!(attempt("cancelled").outcome_words(), "cancelled");
    }

    /// F7: a claims check judges nothing, so it reads as recorded with its
    /// claims counted, never as passed; any other check keeps its status.
    #[test]
    fn a_claims_check_reads_recorded_with_its_claims_counted() {
        let claims = TaskCheck {
            name: CLAIMS_CHECK_NAME.into(),
            status: "passed".into(),
            message: Some(
                "1. proven (src/a.rs::criterion_1_adds): adds sub\n2. unchecked: nothing else changes"
                    .into(),
            ),
        };

        assert_eq!(claims.status_word(), "recorded");
        assert_eq!(
            claims.line(),
            "recorded (1 proven, 1 unchecked): 1. proven (src/a.rs::criterion_1_adds): adds sub; 2. unchecked: nothing else changes"
        );
        assert!(!claims.line().contains("passed"), "{}", claims.line());
        let tests = TaskCheck {
            name: "Tests".into(),
            ..claims.clone()
        };
        assert_eq!(tests.status_word(), "passed");
        assert!(
            tests.line().starts_with("passed (1. proven"),
            "{}",
            tests.line()
        );
    }

    #[test]
    fn a_plan_line_names_what_each_waiting_step_waits_for() {
        let plan = TaskPlan {
            mode: "small-multi-agent".into(),
            runs_as: "coordinator".into(),
            steps: vec![vec!["src/defs.rs".into()], vec!["src/user.rs".into()]],
            after: vec![vec![], vec![0]],
            reasons: vec!["2 ordered steps".into()],
            ..Default::default()
        };

        assert_eq!(
            plan.line(),
            "small-multi-agent (coordinator), 2 steps: [src/defs.rs] [src/user.rs] after 1; \
             because: 2 ordered steps"
        );
        let wire = serde_json::to_value(&plan).unwrap();
        assert_eq!(wire["after"], serde_json::json!([[], [0]]));
        let unordered = TaskPlan {
            after: vec![vec![], vec![]],
            ..plan
        };
        assert!(
            serde_json::to_value(&unordered)
                .unwrap()
                .get("after")
                .is_none(),
            "left out when no step waits"
        );
    }

    #[test]
    fn a_plan_reads_as_one_line_and_is_optional_on_the_wire() {
        let single = TaskPlan {
            mode: "single".into(),
            runs_as: "worker".into(),
            steps: vec![vec!["src/a.rs".into()]],
            reasons: vec!["one writable target".into()],
            unresolved: Vec::new(),
            complexity: None,
            routed: None,
            after: Vec::new(),
        };
        assert_eq!(
            single.line(),
            "single (worker), 1 step: [src/a.rs]; because: one writable target"
        );
        let split = TaskPlan {
            mode: "small-multi-agent".into(),
            runs_as: "coordinator".into(),
            steps: vec![
                vec!["docs/a.md".into(), "docs/b.md".into()],
                vec!["src/c.rs".into()],
            ],
            reasons: vec!["2 coupling groups".into(), "low risk".into()],
            unresolved: vec!["docs coupling".into()],
            complexity: Some(TaskComplexity {
                score: "0.40".into(),
                tier: "balanced".into(),
                factors: vec!["files 3 (+0.09)".into(), "coupling 1 (+0.03)".into()],
            }),
            routed: Some(TaskRoute {
                profile: "fast".into(),
                from: "powerful".into(),
                reason: "$0.2500 left: 25000 tokens on powerful-model, 200000 on fast-model".into(),
            }),
            after: Vec::new(),
        };
        assert_eq!(
            split.line(),
            "small-multi-agent (coordinator), 2 steps: [docs/a.md, docs/b.md] [src/c.rs]; \
             because: 2 coupling groups, low risk; unresolved: docs coupling"
        );

        let without = summary("task-1", None);
        let value = serde_json::to_value(&without).unwrap();
        assert!(value.get("plan").is_none(), "{value}");
        let unscored = serde_json::to_value(&single).unwrap();
        assert!(unscored.get("complexity").is_none(), "{unscored}");
        assert!(unscored.get("routed").is_none(), "{unscored}");
        let planned = TaskSummary {
            plan: Some(split),
            ..without
        };
        let value = serde_json::to_value(&planned).unwrap();
        assert_eq!(value["plan"]["mode"], "small-multi-agent");
        assert_eq!(value["plan"]["steps"][1][0], "src/c.rs");
        assert_eq!(value["plan"]["complexity"]["tier"], "balanced");
        assert_eq!(value["plan"]["routed"]["from"], "powerful");
        assert_eq!(
            serde_json::from_value::<TaskSummary>(value).unwrap(),
            planned
        );
    }

    #[test]
    fn a_route_reads_as_its_profile_the_one_it_left_and_why() {
        let route = TaskRoute {
            profile: "fast".into(),
            from: "powerful".into(),
            reason: "$0.2500 left: 25000 tokens on powerful-model, 200000 on fast-model".into(),
        };
        assert_eq!(
            route.line(),
            "fast, routed from powerful: $0.2500 left: 25000 tokens on powerful-model, 200000 on \
             fast-model"
        );
    }

    #[test]
    fn a_complexity_reads_as_its_score_tier_and_factors() {
        let scored = TaskComplexity {
            score: "0.08".into(),
            tier: "fast".into(),
            factors: vec!["files 1 (+0.03)".into(), "new work 1 (+0.05)".into()],
        };
        assert_eq!(
            scored.line(),
            "0.08 fast: files 1 (+0.03), new work 1 (+0.05)"
        );
        let bare = TaskComplexity {
            factors: Vec::new(),
            ..scored
        };
        assert_eq!(bare.line(), "0.08 fast");
    }

    #[test]
    fn a_task_summary_carries_the_system_evidence() {
        let summary = TaskSummary {
            risk: Some("high".into()),
            verification: Some("PARTIAL".into()),
            checks: vec![TaskCheck {
                name: "TypeCheck".into(),
                status: "skipped".into(),
                message: Some("no materialized project checkout".into()),
            }],
            ..summary("task-1", None)
        };

        let value = serde_json::to_value(&summary).unwrap();
        assert!(value.get("verification_detail").is_none(), "{value}");
        assert_eq!(value["risk"], "high");
        assert_eq!(value["verification"], "PARTIAL");
        assert_eq!(value["checks"][0]["status"], "skipped");
        assert_eq!(
            serde_json::from_value::<TaskSummary>(value).unwrap(),
            summary
        );
        assert_eq!(summary.verification_label(), "PARTIAL");
    }

    #[test]
    fn a_stale_summary_carries_what_changed_and_older_summaries_decode() {
        let stale = TaskSummary {
            verification: Some("STALE".into()),
            verification_detail: Some("was VERIFIED; changed since: src/a.rs".into()),
            ..summary("task-1", None)
        };
        let value = serde_json::to_value(&stale).unwrap();
        assert_eq!(value["verification"], "STALE");
        assert_eq!(
            value["verification_detail"],
            "was VERIFIED; changed since: src/a.rs"
        );
        assert_eq!(
            serde_json::from_value::<TaskSummary>(value.clone()).unwrap(),
            stale
        );

        let mut older = value;
        older.as_object_mut().unwrap().remove("verification_detail");
        let older = serde_json::from_value::<TaskSummary>(older).unwrap();
        assert_eq!(older.verification_detail, None);
        assert_eq!(older.verification_line(), "STALE");
        assert_eq!(
            stale.verification_line(),
            "STALE (was VERIFIED; changed since: src/a.rs)"
        );
        assert_eq!(
            stale.verification_label(),
            "STALE",
            "list columns stay short"
        );
    }

    fn summary(id: &str, parent: Option<&str>) -> TaskSummary {
        TaskSummary {
            id: id.into(),
            description: id.into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: String::new(),
            session: None,
            parent_id: parent.map(Into::into),
            ..TaskSummary::default()
        }
    }

    #[test]
    fn task_tree_nests_children_under_their_parent() {
        let tasks = vec![
            summary("a", None),
            summary("b", None),
            summary("a1", Some("a")),
            summary("a1x", Some("a1")),
            summary("orphan", Some("gone")),
            summary("a2", Some("a")),
        ];
        let tree: Vec<(usize, &str)> = task_tree(&tasks)
            .into_iter()
            .map(|(depth, task)| (depth, task.id.as_str()))
            .collect();
        assert_eq!(
            tree,
            vec![
                (0, "a"),
                (1, "a1"),
                (2, "a1x"),
                (1, "a2"),
                (0, "b"),
                (0, "orphan")
            ]
        );
        assert_eq!(summary("x", None).session_label(), "-");
    }

    #[test]
    fn task_tree_keeps_every_task_of_a_parent_cycle_once() {
        let tasks = vec![summary("p", Some("q")), summary("q", Some("p"))];
        let tree = task_tree(&tasks);
        assert_eq!(tree.len(), 2);
    }
}

/// Parameters for a task lookup, cancellation, or retry operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskIdParams {
    pub task_id: String,
}

/// Result returned after task cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCancelledResult {
    pub cancelled: String,
}

/// Parameters for a retry. Older clients send only `task_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryTaskParams {
    pub task_id: String,
    /// Start over even when the interrupted attempt could be resumed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
}

/// Parameters for answering the merge approval a task waits on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveTaskParams {
    pub task_id: String,
    /// Refuse the merge instead of allowing it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny: bool,
}

/// Result of answering a task's merge approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskApprovedResult {
    pub task_id: String,
    /// Whether the answer allowed the merge.
    pub approved: bool,
}

/// Result returned after task retry creates a fresh task identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRetriedResult {
    pub retried: String,
    pub new_task_id: String,
    /// What the retry does with an interrupted attempt, for the user:
    /// resuming it, or why it starts over. Absent when there was nothing to
    /// resume, or from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
}

/// Transport-safe immutable task summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    /// A queued task's scheduling score with its parts (I-057 S3); absent
    /// once it runs and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<TaskScore>,
    pub id: String,
    pub description: String,
    pub kind: String,
    pub state: String,
    pub created_at: String,
    /// The chat session whose agent created the task (ADR-0012).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The task this one was split from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// The system's risk level when above low (ADR-0013, AO1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    /// The system's verification state from the task's recorded checks
    /// (ADR-0013, AO6); absent when none were recorded, or the daemon
    /// restarted since and kept no record of the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
    /// Why `verification` reads as it does when the state alone does not
    /// say, such as `was VERIFIED; changed since: src/a.rs` for `STALE`
    /// (I-033 S4), or why a `FAILED` task's retries stopped early (I-034
    /// S2); absent otherwise. Older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_detail: Option<String>,
    /// The checks the system ran on the task's last attempt, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<TaskCheck>,
    /// The plan the system compiled for the task's last attempt (ADR-0013,
    /// AO2); absent when the daemon kept none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<TaskPlan>,
    /// Where the task's time went: its queue wait and each attempt. Absent
    /// before its first dispatch, or when the daemon restarted since and
    /// kept no record of the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<TaskTiming>,
    /// What the task's parent handed it (I-078); absent for a top-level
    /// task, one handed nothing, and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<TaskHandoff>,
}

/// What a parent task handed a child (I-078).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskHandoff {
    /// The parent task.
    pub from: String,
    /// The parent's own words, when the child's are different.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    /// What the parent's planning could not settle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknowns: Vec<String>,
    /// The ids of the parent worker's assumptions it was handed; the
    /// assumptions themselves are listed with each attempt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<String>,
}

impl TaskHandoff {
    /// `from T-…: intent "…"; unknowns: a; b; 2 assumptions`.
    pub fn line(&self) -> String {
        let mut parts = vec![format!("from {}", self.from)];
        if let Some(intent) = &self.intent {
            parts.push(format!(
                "intent {:?}",
                koteli_shared::context::truncate_chars(intent, QUESTION_LINE_CHARS)
            ));
        }
        if !self.unknowns.is_empty() {
            parts.push(format!("unknowns: {}", self.unknowns.join("; ")));
        }
        match self.assumptions.len() {
            0 => {}
            1 => parts.push("1 assumption".into()),
            n => parts.push(format!("{n} assumptions")),
        }
        parts.join("; ")
    }
}

/// What the system's policy decided for a task: no model output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPlan {
    /// `single`, `small-multi-agent`, or `full-orchestrated`.
    pub mode: String,
    /// `worker` or `coordinator`.
    pub runs_as: String,
    /// Each step's targets, in order.
    #[serde(default)]
    pub steps: Vec<Vec<String>>,
    /// For each step, the steps (indices into `steps`) it waits for (I-051
    /// S4b); absent when no step waits, and from older daemons.
    #[serde(default, skip_serializing_if = "no_step_waits")]
    pub after: Vec<Vec<usize>>,
    /// The rules that decided.
    #[serde(default)]
    pub reasons: Vec<String>,
    /// What the rules could not decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
    /// The rule-based complexity score of the task (model router); absent
    /// from daemons that do not score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<TaskComplexity>,
    /// The cheaper profile the latest attempt ran on because its spend
    /// budget capped the routed model; absent when it was not routed down,
    /// and from daemons that do not route by cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed: Option<TaskRoute>,
}

/// Why an attempt ran on a cheaper profile: the system's decision from
/// prices and budgets, no model output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRoute {
    /// The profile the attempt ran on.
    pub profile: String,
    /// The profile it was routed to before its budget was counted.
    pub from: String,
    /// What the budget had left and the token cap it buys on each model.
    pub reason: String,
}

impl TaskRoute {
    /// How every client shows the route: `fast, routed from powerful: …`.
    pub fn line(&self) -> String {
        format!(
            "{}, routed from {}: {}",
            self.profile, self.from, self.reason
        )
    }
}

/// A task's rule-based complexity: no model output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskComplexity {
    /// From `0.00` to `1.00`, two decimals.
    pub score: String,
    /// The tier the score selects: `fast`, `balanced`, or `powerful`.
    pub tier: String,
    /// Each factor that added to the score, as `files 2 (+0.06)`.
    #[serde(default)]
    pub factors: Vec<String>,
}

impl TaskComplexity {
    /// How every client shows the score: `0.08 fast: files 1 (+0.03), …`.
    pub fn line(&self) -> String {
        if self.factors.is_empty() {
            return format!("{} {}", self.score, self.tier);
        }
        format!("{} {}: {}", self.score, self.tier, self.factors.join(", "))
    }
}

/// Whether no step of a plan waits for another, so `after` is left out.
pub fn no_step_waits(after: &[Vec<usize>]) -> bool {
    after.iter().all(Vec::is_empty)
}

impl TaskPlan {
    /// How every client shows the plan, worded as the delegation report's
    /// plan line; a step that waits names the steps it waits for, counted
    /// from 1 (`[src/user.rs] after 1`).
    pub fn line(&self) -> String {
        let steps: Vec<String> = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let waits = self.after.get(index).filter(|after| !after.is_empty());
                match waits {
                    Some(after) => format!(
                        "[{}] after {}",
                        step.join(", "),
                        after
                            .iter()
                            .map(|earlier| (earlier + 1).to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    None => format!("[{}]", step.join(", ")),
                }
            })
            .collect();
        let mut line = format!(
            "{} ({}), {} {}: {}; because: {}",
            self.mode,
            self.runs_as,
            self.steps.len(),
            if self.steps.len() == 1 {
                "step"
            } else {
                "steps"
            },
            steps.join(" "),
            self.reasons.join(", ")
        );
        if !self.unresolved.is_empty() {
            line.push_str(&format!("; unresolved: {}", self.unresolved.join(", ")));
        }
        line
    }
}

/// One check the system recorded for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCheck {
    pub name: String,
    /// `passed`, `failed`, or `skipped`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The longest check message a client shows.
pub const CHECK_MESSAGE_MAX_CHARS: usize = 200;

/// The check that records a task's claims, one line per acceptance
/// criterion (`<n>. <state>…`); `koteli_core::claims::CLAIMS_CHECK` names it
/// on the daemon side.
pub const CLAIMS_CHECK_NAME: &str = "Claims";

/// The claim states a claims check records, in the order a client counts
/// them.
const CLAIM_STATES: [&str; 4] = ["proven", "reviewed", "unchecked", "refuted"];

/// The word a client shows for a claims check that records.
pub const CLAIMS_RECORDED: &str = "recorded";

impl TaskCheck {
    /// The word every client shows for the check's status.
    ///
    /// WHY not the stored status: a claims check is stored as `passed`
    /// because it judges nothing, but "passed" read as a pass for claims
    /// nothing checked (I-082 F7).
    pub fn status_word(&self) -> &str {
        if self.records_claims() {
            CLAIMS_RECORDED
        } else {
            &self.status
        }
    }

    fn records_claims(&self) -> bool {
        self.name == CLAIMS_CHECK_NAME && self.status == "passed"
    }

    /// How every client shows the check: its status and, when it has one,
    /// its message on one line, cut to [`CHECK_MESSAGE_MAX_CHARS`]. A
    /// claims check counts its claims by state first:
    /// `recorded (1 proven, 1 unchecked): 1. proven …; 2. unchecked …`.
    pub fn line(&self) -> String {
        let Some(message) = self.message.as_deref() else {
            return self.status_word().to_owned();
        };
        let (head, message) = if self.records_claims() {
            (
                format!("{CLAIMS_RECORDED} ({})", claim_counts(message)),
                message.lines().collect::<Vec<_>>().join("; "),
            )
        } else {
            (self.status.clone(), message.to_owned())
        };
        let mut cut: String = message.chars().take(CHECK_MESSAGE_MAX_CHARS).collect();
        if cut.len() < message.len() {
            cut.push('…');
        }
        let cut = cut.replace('\n', " ");
        if self.records_claims() {
            format!("{head}: {cut}")
        } else {
            format!("{head} ({cut})")
        }
    }
}

/// `1 proven, 1 unchecked`: how many of a claims check's lines are in each
/// state; lines it cannot read are left out.
fn claim_counts(message: &str) -> String {
    let states: Vec<&str> = message
        .lines()
        .filter_map(|line| {
            let (number, rest) = line.split_once(". ")?;
            number.parse::<usize>().ok()?;
            CLAIM_STATES.into_iter().find(|state| {
                rest.strip_prefix(state)
                    .is_some_and(|after| !after.starts_with(|c: char| c.is_ascii_lowercase()))
            })
        })
        .collect();
    let counts: Vec<String> = CLAIM_STATES
        .into_iter()
        .filter_map(|state| {
            let count = states.iter().filter(|seen| **seen == state).count();
            (count > 0).then(|| format!("{count} {state}"))
        })
        .collect();
    if counts.is_empty() {
        "no claims read".to_owned()
    } else {
        counts.join(", ")
    }
}

/// Where a task's time went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTiming {
    /// From the task's creation to its first dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_ms: Option<u64>,
    /// One per dispatch, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<TaskAttempt>,
    /// What every attempt cost together; absent when the daemon has no
    /// prices or is older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<TaskCost>,
    /// When the prices `cost` used were taken, as the user configured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prices_as_of: Option<String>,
    /// What the task and every sub-task under it cost together; absent for
    /// a task without sub-tasks, without prices, or from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_cost: Option<TaskCost>,
}

/// What usage cost at the daemon's configured prices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCost {
    /// Millionths of a US dollar.
    #[serde(default)]
    pub micro_usd: u64,
    /// Tokens no price covered: a model without a price, and the policy
    /// gateway's and the review's. Never counted as free.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unpriced_tokens: u64,
}

impl TaskCost {
    /// `$0.1830`, then any unpriced tokens.
    pub fn label(&self) -> String {
        let tenth_cents = self.micro_usd.saturating_add(50) / 100;
        let mut label = format!("${}.{:04}", tenth_cents / 10_000, tenth_cents % 10_000);
        if self.unpriced_tokens > 0 {
            label.push_str(&format!(
                " + {} tokens unpriced",
                tokens_label(self.unpriced_tokens)
            ));
        }
        label
    }
}

/// One dispatch of a task: its agent's run, then its workflow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAttempt {
    /// `running`, `committed`, `retried`, `failed`, or `cancelled`.
    pub outcome: String,
    /// The world version the attempt started at (I-056 S3); absent without
    /// a world and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_version: Option<u64>,
    /// Why a failed attempt failed: `checks`, `deadline`, `budget`,
    /// `agent`, `commit`, `interrupted` (the daemon stopped), `provider` (the
    /// model provider was unavailable for now), or `internal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The agent's run, human waits included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_ms: Option<u64>,
    /// The part of the agent's run spent waiting for a human.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub human_wait_ms: u64,
    /// Validation, the completion gate, and the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_ms: Option<u64>,
    /// The checks the workflow ran, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<TaskCheckRun>,
    /// How the agent used `check_change`; absent when it was not offered
    /// the tool, did not finish, or the daemon is older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_checks: Option<TaskChangeChecks>,
    /// What the attempt spent on models; absent before its agent ended, or
    /// when the daemon is older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TaskUsage>,
    /// What `usage` cost; absent without prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<TaskCost>,
    /// Files the attempt read that other tasks' commits then changed, one
    /// entry per commit in order; absent when none did or the daemon is
    /// older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<TaskStaleRead>,
    /// Files the attempt read that chat turns' commits then changed, one
    /// entry per commit in order; absent when none did or the daemon is
    /// older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_stale: Vec<TaskChatStaleRead>,
    /// What the attempt's worker asked the delegating human, in order;
    /// absent when it asked nothing or the daemon is older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<TaskQuestion>,
    /// What the attempt's worker assumed about definitions it relied on and
    /// did not change (`assume`, I-077), in the order first stated; absent
    /// when it assumed nothing or the daemon is older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<TaskAssumption>,
    /// How a human changed the attempt's course while it ran (I-079 S3),
    /// in order; absent when no one did or the daemon is older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steers: Vec<TaskSteer>,
}

/// One steer that changed an attempt's course (I-079 S3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSteer {
    /// `interrupt`, `take_control`, `ask`, or `deny`.
    pub action: String,
    /// An ask's words or a denial's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// RFC 3339.
    pub at: String,
}

impl TaskSteer {
    /// `steered: ask "use seconds"`.
    pub fn label(&self) -> String {
        match &self.text {
            Some(text) => format!(
                "steered: {} {:?}",
                self.action,
                koteli_shared::context::truncate_chars(text, QUESTION_LINE_CHARS)
            ),
            None => format!("steered: {}", self.action),
        }
    }
}

/// One assumption an attempt's worker stated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAssumption {
    /// `<task>-a<n>`.
    pub id: String,
    /// The entity it is about (`rust:<path>::<name>#<kind>` or
    /// `file:<path>`).
    pub entity: String,
    /// What the worker assumes.
    pub statement: String,
    /// The world version current when it was stated.
    pub world_version: u64,
    /// `open`, `invalidated`, or `withdrawn`.
    pub state: String,
    /// The world version whose change invalidated it, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalidated_at: Option<u64>,
    /// The parent task whose worker stated it, for one the attempt was
    /// handed (I-078).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_task: Option<String>,
    /// The step whose worker stated it, for one a staged step rolled up to
    /// this task (I-078 S3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_step: Option<String>,
    /// Who made that change (`task <id>`, `chat <session>`, `outside
    /// koteli`), when known (I-077 S3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalidated_by: Option<String>,
}

impl TaskAssumption {
    /// How an attempt's line shows the assumption: what it is about, when,
    /// what it says, and where it stands.
    pub fn label(&self) -> String {
        let entity = self
            .entity
            .strip_prefix("rust:")
            .or_else(|| self.entity.strip_prefix("file:"))
            .unwrap_or(&self.entity);
        let statement =
            koteli_shared::context::truncate_chars(&self.statement, QUESTION_LINE_CHARS);
        let state = match (self.invalidated_at, &self.invalidated_by) {
            (Some(version), Some(by)) => format!("{} by world v{version}, {by}", self.state),
            (Some(version), None) => format!("{} by world v{version}", self.state),
            (None, _) => self.state.clone(),
        };
        let inherited = match (&self.from_task, &self.from_step) {
            (Some(from), _) => format!(", inherited from {from}"),
            (None, Some(step)) => format!(", from step {step}"),
            (None, None) => String::new(),
        };
        format!(
            "assumed {entity} at world v{}: {statement:?} ({state}{inherited})",
            self.world_version
        )
    }
}

/// One question an attempt's worker asked the human whose chat delegated
/// the task (`ask_human`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskQuestion {
    /// The question as the worker asked it.
    pub question: String,
    /// `answered`, `declined`, `approved` (allowed with no text), or
    /// `unanswered` (expired, no client, or the turn ended).
    pub reply: String,
    /// The human's answer, when they wrote one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// How long the worker waited for the reply.
    pub waited_ms: u64,
}

/// Longest part of a question or an answer an attempt's line shows.
const QUESTION_LINE_CHARS: usize = 80;

impl TaskQuestion {
    /// How an attempt's line shows the question: what was asked, then the
    /// answer or what came instead, and the wait.
    pub fn label(&self) -> String {
        let question = koteli_shared::context::truncate_chars(&self.question, QUESTION_LINE_CHARS);
        let reply = match &self.answer {
            Some(answer) => format!(
                "answered {:?}",
                koteli_shared::context::truncate_chars(answer, QUESTION_LINE_CHARS)
            ),
            None => self.reply.clone(),
        };
        format!(
            "asked {question:?}: {reply} after {}",
            duration_label(self.waited_ms)
        )
    }
}

/// Files an attempt read that a chat turn's commit then changed, or that
/// depend on files it changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChatStaleRead {
    /// The chat session whose turn committed them.
    pub by_session: String,
    /// Repository-relative, `/`-separated, sorted; empty when only
    /// `affected` is set.
    pub paths: Vec<String>,
    /// Files the attempt read, unchanged, that name a changed file; absent
    /// when none did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<TaskReadDependency>,
}

/// Files an attempt read that another task's commit then changed, or that
/// depend on files it changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStaleRead {
    /// The task whose commit changed them.
    pub by_task: String,
    /// Repository-relative, `/`-separated, sorted; empty when only
    /// `affected` is set.
    pub paths: Vec<String>,
    /// Files the attempt read, unchanged, that name a changed file; absent
    /// when none did or the daemon is older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<TaskReadDependency>,
}

/// A code-graph edge: `path` names `depends_on` at `line`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReadDependency {
    /// The file that was read.
    pub path: String,
    /// The changed file it names.
    pub depends_on: String,
    /// The 1-based line in `path` of its first use of `depends_on`, or of
    /// `via` when the edge is a chain.
    pub line: usize,
    /// The file between them when `path` reaches `depends_on` through
    /// another file; absent for a direct edge and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl TaskReadDependency {
    /// `y.rs:3 uses x.rs`, or `c.rs:7 uses b.rs → a.rs` for a chain.
    pub fn short(&self) -> String {
        match &self.via {
            Some(via) => format!(
                "{}:{} uses {via} → {}",
                self.path, self.line, self.depends_on
            ),
            None => format!("{}:{} uses {}", self.path, self.line, self.depends_on),
        }
    }
}

/// What one attempt spent on models. `input_tokens` includes the cached
/// and cache-write tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub model_calls: u32,
    /// Calls whose provider reported no usage, so their tokens are estimates.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub estimated_calls: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub tool_calls: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached_input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
    /// The first call's input: about what the harness sends before any work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_call_input_tokens: Option<u64>,
    /// What the policy gateway spent planning the attempt.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gateway_tokens: u64,
    /// What the independent review of the attempt's change spent.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub review_tokens: u64,
    /// The agent's calls that fallback profiles' models answered, per model;
    /// they are in the totals above too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_calls: Vec<TaskFallbackCalls>,
}

/// The agent's calls one fallback model answered, and the tokens they spent.
/// `input_tokens` includes the cached and cache-write tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFallbackCalls {
    pub model: String,
    pub calls: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached_input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
}

impl TaskUsage {
    /// How clients show the usage: the agent's calls and tokens, then what
    /// the gateway and the review spent. `None` when nothing was spent.
    pub fn label(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.model_calls > 0 {
            let mut part = format!(
                "{}{} call{}: {} in",
                self.model
                    .as_deref()
                    .map(|model| format!("{model} "))
                    .unwrap_or_default(),
                self.model_calls,
                if self.model_calls == 1 { "" } else { "s" },
                tokens_label(self.input_tokens)
            );
            if self.cached_input_tokens > 0 {
                part.push_str(&format!(
                    " ({} cached)",
                    tokens_label(self.cached_input_tokens)
                ));
            }
            part.push_str(&format!(", {} out", tokens_label(self.output_tokens)));
            if self.estimated_calls > 0 {
                part.push_str(&format!(", {} estimated", self.estimated_calls));
            }
            for fallback in &self.fallback_calls {
                part.push_str(&format!(", {} by {}", fallback.calls, fallback.model));
            }
            parts.push(part);
        }
        if self.gateway_tokens > 0 {
            parts.push(format!("gateway {}", tokens_label(self.gateway_tokens)));
        }
        if self.review_tokens > 0 {
            parts.push(format!("review {}", tokens_label(self.review_tokens)));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// How one attempt's agent compiled its change before finishing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChangeChecks {
    /// Checks that ran.
    pub calls: u32,
    /// Checks that built the project.
    pub passed: u32,
    /// Checks that found compile errors.
    pub failed: u32,
}

/// One check of an attempt and how it ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCheckRun {
    pub name: String,
    /// `passed`, `failed`, or `skipped`.
    pub status: String,
    /// Absent for checks computed in memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Stopped at its time limit: the status says nothing about the change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// A token count as clients show it: `830`, `9.0k`, `1.2M`.
pub fn tokens_label(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}.{}k", tokens / 1_000, tokens % 1_000 / 100),
        _ => format!("{}.{}M", tokens / 1_000_000, tokens % 1_000_000 / 100_000),
    }
}

/// A duration as clients show it: milliseconds below a second, else
/// seconds with one decimal.
pub fn duration_label(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{}.{}s", ms / 1000, ms % 1000 / 100)
    }
}

impl TaskTiming {
    /// The queue wait for a status row, or `-` without one.
    pub fn queued_label(&self) -> String {
        self.queued_ms.map_or_else(|| "-".into(), duration_label)
    }

    /// The task's cost for a status row, with the date of its prices;
    /// `None` without prices.
    pub fn cost_label(&self) -> Option<String> {
        let mut label = self.cost?.label();
        if let Some(as_of) = &self.prices_as_of {
            label.push_str(&format!(" (prices as of {as_of})"));
        }
        Some(label)
    }

    /// The rows every client shows for the timing, as (field, value):
    /// `Queued`, one `Attempt n` per attempt in order, then `Cost` when
    /// priced and `Cost with sub-tasks` when it has any.
    pub fn rows(&self) -> Vec<(String, String)> {
        let mut rows = vec![("Queued".to_owned(), self.queued_label())];
        rows.extend(
            self.attempts
                .iter()
                .enumerate()
                .map(|(index, attempt)| (format!("Attempt {}", index + 1), attempt.line())),
        );
        if let Some(cost) = self.cost_label() {
            rows.push(("Cost".to_owned(), cost));
        }
        if let Some(tree) = self.tree_cost {
            rows.push(("Cost with sub-tasks".to_owned(), tree.label()));
        }
        rows
    }
}

/// One wait of a queued task (I-057 S4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWait {
    pub task_id: String,
    pub waits_on: String,
    /// `write`, `domain`, or `dependency`.
    pub kind: String,
}

/// The result of `task.waits`: every queued task's waits, sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWaitsResult {
    pub waits: Vec<TaskWait>,
}

/// What orders a queued task (I-057 S3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskScore {
    pub total: u64,
    /// Each non-zero part by name (`priority`, `waited`, `depth`,
    /// `dependents`, `risk`, `deadline`).
    pub parts: Vec<TaskScorePart>,
}

/// One part of a [`TaskScore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskScorePart {
    pub name: String,
    pub value: u64,
}

impl TaskScore {
    /// `155062: priority 155000, waited 12, depth 50`.
    pub fn line(&self) -> String {
        let parts: Vec<String> = self
            .parts
            .iter()
            .map(|part| format!("{} {}", part.name, part.value))
            .collect();
        format!("{}: {}", self.total, parts.join(", "))
    }
}

/// The words every client shows for an attempt whose change merged.
pub const APPLIED_OUTCOME: &str = "applied to the working tree";

impl TaskAttempt {
    /// The words every client shows for the attempt's outcome.
    ///
    /// WHY not the wire word: a merged change is written to the working
    /// tree, not to a git commit, and "committed" read as one (I-082 F8).
    /// The wire keeps `committed` for compatibility.
    pub fn outcome_words(&self) -> &str {
        match self.outcome.as_str() {
            "committed" => APPLIED_OUTCOME,
            other => other,
        }
    }

    /// How every client shows the attempt: its outcome, then where its time
    /// went, naming each timed check and any that did not pass.
    pub fn line(&self) -> String {
        let mut parts = vec![match &self.failure {
            Some(failure) => format!("{} ({failure})", self.outcome),
            None => self.outcome_words().to_owned(),
        }];
        if let Some(agent) = self.agent_ms {
            let mut part = format!("agent {}", duration_label(agent));
            if self.human_wait_ms > 0 {
                part.push_str(&format!(
                    " ({} waiting for a human)",
                    duration_label(self.human_wait_ms)
                ));
            }
            parts.push(part);
        }
        if let Some(workflow) = self.workflow_ms {
            let checks: Vec<String> = self
                .checks
                .iter()
                .filter_map(|check| {
                    let duration = duration_label(check.duration_ms?);
                    Some(if check.timed_out {
                        format!("{} {duration} timed out", check.name)
                    } else if check.status == "passed" {
                        format!("{} {duration}", check.name)
                    } else {
                        format!("{} {duration} {}", check.name, check.status)
                    })
                })
                .collect();
            let mut part = format!("workflow {}", duration_label(workflow));
            if !checks.is_empty() {
                part.push_str(&format!(": {}", checks.join(", ")));
            }
            parts.push(part);
        }
        let stale_by_task = self.stale.iter().map(|stale| {
            (
                format!("task {}", stale.by_task),
                &stale.paths,
                &stale.affected,
            )
        });
        let stale_by_chat = self.chat_stale.iter().map(|stale| {
            (
                format!("chat {}", stale.by_session),
                &stale.paths,
                &stale.affected,
            )
        });
        for (by, paths, affected) in stale_by_task.chain(stale_by_chat) {
            if !paths.is_empty() {
                parts.push(format!("stale: {} (changed by {by})", paths.join(", ")));
            }
            if !affected.is_empty() {
                let edges: Vec<String> = affected.iter().map(TaskReadDependency::short).collect();
                parts.push(format!("affected: {} (changed by {by})", edges.join(", ")));
            }
        }
        parts.extend(self.questions.iter().map(TaskQuestion::label));
        parts.extend(self.assumptions.iter().map(TaskAssumption::label));
        parts.extend(self.steers.iter().map(TaskSteer::label));
        if let Some(used) = self.change_checks.filter(|used| used.calls > 0) {
            parts.push(format!(
                "check_change {}: {} passed, {} failed",
                used.calls, used.passed, used.failed
            ));
        }
        if let Some(usage) = self.usage.as_ref().and_then(TaskUsage::label) {
            parts.push(match self.cost {
                Some(cost) => format!("{usage}; {}", cost.label()),
                None => usage,
            });
        }
        if let Some(version) = self.world_version {
            parts.push(format!("read at world v{version}"));
        }
        parts.join("; ")
    }
}

impl TaskSummary {
    /// The risk level, `low` when the daemon named none (it names only
    /// higher ones).
    pub fn risk_label(&self) -> &str {
        self.risk.as_deref().unwrap_or("low")
    }

    /// Display category of [`Self::state`].
    pub fn state_category(&self) -> TaskStateCategory {
        TaskStateCategory::from_state(&self.state)
    }

    /// The verification state for a list column, or `-` without one.
    pub fn verification_label(&self) -> &str {
        self.verification.as_deref().unwrap_or("-")
    }

    /// The verification state for a task detail: the label, then its
    /// detail in parentheses when there is one, such as
    /// `STALE (was VERIFIED; changed since: src/a.rs)`.
    pub fn verification_line(&self) -> String {
        match &self.verification_detail {
            Some(detail) => format!("{} ({detail})", self.verification_label()),
            None => self.verification_label().to_owned(),
        }
    }

    /// The task's session for a list column: its first eight characters,
    /// or `-` for a task no session owns.
    /// The task's short id, `…` and its last 8 characters.
    ///
    /// WHY the end: task ids are UUIDv7, whose leading digits are the
    /// creation time, so tasks made within a minute (a task and its retry)
    /// share them and their short ids read alike (I-082 F26); the end is
    /// what `ask`'s progress lines name too.
    pub fn id_label(&self) -> String {
        let tail = self
            .id
            .get(self.id.len().saturating_sub(8)..)
            .unwrap_or(&self.id);
        format!("…{tail}")
    }

    pub fn session_label(&self) -> String {
        self.session
            .as_deref()
            .map(|session| session.chars().take(8).collect())
            .unwrap_or_else(|| "-".into())
    }
}

/// Orders tasks so each child follows its parent, paired with its depth.
/// A task whose parent is not in the list is a root; otherwise the given
/// order is kept.
pub fn task_tree(tasks: &[TaskSummary]) -> Vec<(usize, &TaskSummary)> {
    use std::collections::{HashMap, HashSet};

    let ids: HashSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&TaskSummary>> = HashMap::new();
    let mut roots = Vec::new();
    for task in tasks {
        match task.parent_id.as_deref() {
            Some(parent) if parent != task.id && ids.contains(parent) => {
                children.entry(parent).or_default().push(task);
            }
            _ => roots.push(task),
        }
    }
    let mut ordered = Vec::with_capacity(tasks.len());
    let mut seen = HashSet::new();
    let mut stack: Vec<(usize, &TaskSummary)> =
        roots.into_iter().rev().map(|task| (0, task)).collect();
    while let Some((depth, task)) = stack.pop() {
        if !seen.insert(task.id.as_str()) {
            continue;
        }
        ordered.push((depth, task));
        if let Some(kids) = children.get(task.id.as_str()) {
            stack.extend(kids.iter().rev().map(|kid| (depth + 1, *kid)));
        }
    }
    // Members of a parent cycle are reachable from no root; keep them.
    for task in tasks {
        if seen.insert(task.id.as_str()) {
            ordered.push((0, task));
        }
    }
    ordered
}

/// Coarse display category of a task state string.
///
/// WHY: `TaskSummary::state` is the daemon's `TaskState` name (`"Running"`,
/// `"Passed"`, ...). Clients colour and count by category; matching the raw
/// string in each client drifted (lowercase literals that never matched), so
/// the mapping lives once, beside the DTO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStateCategory {
    /// Not started yet, or parked: pending, queued, retry, suspended.
    Waiting,
    /// An agent is working on it.
    Active,
    /// Finished and accepted: passed or merged.
    Succeeded,
    /// Finished without an accepted result.
    Failed,
    /// Stopped by a client or shutdown.
    Cancelled,
    /// A state this client does not know (a newer daemon).
    Unknown,
}

impl TaskStateCategory {
    /// Classify a state string case-insensitively, ignoring `_` separators,
    /// so legacy lowercase spellings (`in_progress`, `completed`) still map.
    pub fn from_state(state: &str) -> Self {
        let normalized: String = state
            .chars()
            .filter(|character| *character != '_')
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "pending" | "queued" | "retry" | "suspended" => Self::Waiting,
            "running" | "inprogress" => Self::Active,
            "passed" | "merged" | "completed" | "success" => Self::Succeeded,
            "failed" | "retryexhausted" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod state_category_tests {
    use koteli_shared::task::TaskState;

    use super::TaskStateCategory;

    #[test]
    fn every_daemon_task_state_has_a_known_category() {
        // INVARIANT: the daemon formats `TaskState` with `{:?}`; each variant
        // must classify, or clients silently fall back to "unknown".
        let cases = [
            (TaskState::Pending, TaskStateCategory::Waiting),
            (TaskState::Queued, TaskStateCategory::Waiting),
            (TaskState::Running, TaskStateCategory::Active),
            (TaskState::Passed, TaskStateCategory::Succeeded),
            (TaskState::Failed, TaskStateCategory::Failed),
            (TaskState::Retry, TaskStateCategory::Waiting),
            (TaskState::RetryExhausted, TaskStateCategory::Failed),
            (TaskState::Suspended, TaskStateCategory::Waiting),
            (TaskState::Cancelled, TaskStateCategory::Cancelled),
            (TaskState::Merged, TaskStateCategory::Succeeded),
        ];
        for (state, expected) in cases {
            assert_eq!(
                TaskStateCategory::from_state(&format!("{state:?}")),
                expected,
                "{state:?}"
            );
        }
    }

    #[test]
    fn legacy_spellings_map_and_unknown_states_do_not_guess() {
        assert_eq!(
            TaskStateCategory::from_state("in_progress"),
            TaskStateCategory::Active
        );
        assert_eq!(
            TaskStateCategory::from_state("completed"),
            TaskStateCategory::Succeeded
        );
        assert_eq!(
            TaskStateCategory::from_state("Exploded"),
            TaskStateCategory::Unknown
        );
        assert_eq!(
            TaskStateCategory::from_state(""),
            TaskStateCategory::Unknown
        );
    }
}
