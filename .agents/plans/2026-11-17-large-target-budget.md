# I-027 — a large target's preload stops eating the token budget

Status: in progress — 2026-11-17

## Goal

A delegated task on a large target file stays inside its token budget for its
change. Initiative and queue: [now.md](../../dev/now.md). Design:
[worker agent](../../docs/agents/worker-agent.md#large-targets-and-the-token-budget-design).

## Progress log

- 2026-11-17 S1 (T-135): measured: preloaded targets are 62–92% of the
  tokens an attempt is billed, re-sent tool results 4–25%. Design written
  with four options; recommended Option 1 (a target above 32 KiB is preloaded
  as an outline). Waiting on the user's choice.
- 2026-11-17: the user accepted Option 1 as recommended.
- 2026-11-17 S2 (T-136, #285): built in `worker::outline`; this measurement
  rerun: A 332,021 → 60,533, B 402,444 → 169,740, C 616,786 → 87,892.
- 2026-11-17 S3 (T-137): the benchmark's large-target scenario merges at
  21,519 worker input tokens; preloaded whole it overflowed 32,000, or billed
  99,122 in a 1,000,000 window. Exit criteria evidenced except the user's
  feedback.

## Measurement

Append the module below to `crates/agents/src/worker/tests.rs`, run
`cargo test -q -p koteli-agents --lib rebill_measure -- --ignored --nocapture`,
then revert the file. S3 reruns it after S2 to compare.

```rust

// ---- I-027 S1 throwaway measurement: not to be committed ----
mod rebill_measure {
    use super::*;
    use koteli_core::tool::{ChatMessage as Msg, ChatRole};
    use koteli_shared::context::estimate_tokens;

    /// Bills each turn the estimated size of the prompt it was sent and
    /// plays a fixed script of tool calls.
    struct BillingBackend {
        script: Mutex<VecDeque<(String, Vec<ToolCall>)>>,
        fixed_bytes: usize,
        conversations: Mutex<Vec<Conversation>>,
    }

    fn msg_bytes(m: &Msg) -> usize {
        m.content.len()
            + m.reasoning.len()
            + serde_json::to_vec(&m.tool_calls).map(|v| v.len()).unwrap_or(0)
    }

    #[async_trait]
    impl SamplingBackend for BillingBackend {
        async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
            let bytes: usize = conversation.messages.iter().map(msg_bytes).sum::<usize>()
                + conversation.system_prompt.as_deref().map_or(0, str::len)
                + self.fixed_bytes;
            self.conversations.lock().unwrap().push(conversation);
            let (content, calls) = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(("done".into(), vec![]));
            let out = estimate_tokens(content.len() + serde_json::to_vec(&calls).unwrap().len());
            Ok(response(&content, estimate_tokens(bytes) + out, calls))
        }
    }

    fn unique_line(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        lines
            .iter()
            .skip(lines.len() / 2)
            .find(|l| l.trim().len() > 30 && text.matches(*l).count() == 1)
            .unwrap()
            .to_string()
    }

    async fn measure(name: &str, targets: &[&str], reads: &[(usize, Option<usize>, usize)]) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let repo = Arc::new(TestRepository::new());
        let mut first_text = String::new();
        let mut target_bytes = 0;
        for (i, t) in targets.iter().enumerate() {
            let text = std::fs::read_to_string(root.join(t)).unwrap();
            target_bytes += text.len();
            if i == 0 {
                first_text = text.clone();
            }
            repo.write_file(&PathBuf::from(t), text.as_bytes()).await.unwrap();
        }
        let cargo = std::fs::read(root.join("Cargo.toml")).unwrap();
        repo.write_file(&PathBuf::from("Cargo.toml"), &cargo).await.unwrap();

        let mut t = task(targets[0]);
        t.context_refs = targets
            .iter()
            .map(|p| ContextRef { kind: ContextKind::File, id: (*p).into(), scope: Scope::ReadWrite })
            .collect();
        t.tool_permissions.read = true;
        t.tool_permissions.write = true;
        t.budget.max_tokens = 100_000_000;

        // Script: one grep, the given read_file windows, one edit, then done.
        let mut script: VecDeque<(String, Vec<ToolCall>)> = VecDeque::new();
        script.push_back((
            "Looking for the function.".into(),
            vec![tool_call_with_id("g", "grep_code", json!({"pattern": "fn ", "path": targets[0]}))],
        ));
        for (i, (target, offset, limit)) in reads.iter().enumerate() {
            let mut args = json!({"path": targets[*target], "limit": limit});
            if let Some(o) = offset {
                args["offset"] = json!(o);
            }
            script.push_back((
                format!("Reading part {i}."),
                vec![tool_call_with_id(&format!("r{i}"), "read_file", args)],
            ));
        }
        let line = unique_line(&first_text);
        script.push_back((
            "Editing.".into(),
            vec![tool_call_with_id(
                "e",
                "edit_file",
                json!({"path": targets[0], "old_text": line, "new_text": format!("{line} // changed")}),
            )],
        ));
        script.push_back(("Done: changed one line.".into(), vec![]));

        let tools = code_repository_tools(
            Arc::new(WorkspaceRepository::new(repo.clone())),
            true,
            t.writable_paths(),
        );
        let fixed_bytes: usize = tools
            .iter()
            .map(|tool| serde_json::to_vec(&tool.def()).unwrap().len())
            .sum();
        let backend = Arc::new(BillingBackend {
            script: Mutex::new(script),
            fixed_bytes,
            conversations: Mutex::new(vec![]),
        });
        let (output, _) = run_worker(t, backend.clone(), repo).await;

        println!("\n== {name}: {} target(s), {} KB of targets", targets.len(), target_bytes / 1024);
        println!("turn | billed | system+tools | preloaded files | assistant | new tool results | re-sent tool results");
        let convs = backend.conversations.lock().unwrap();
        let (mut tot, mut tot_fixed, mut tot_pre, mut tot_asst, mut tot_new, mut tot_old) =
            (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        for (turn, c) in convs.iter().enumerate() {
            let first_asst = c
                .messages
                .iter()
                .position(|m| m.role == ChatRole::Assistant)
                .unwrap_or(c.messages.len());
            let last_asst = c.messages.iter().rposition(|m| m.role == ChatRole::Assistant);
            let (mut pre, mut asst, mut new, mut old) = (0, 0, 0, 0);
            for (i, m) in c.messages.iter().enumerate() {
                let b = msg_bytes(m);
                match m.role {
                    ChatRole::Assistant => asst += b,
                    ChatRole::Tool if last_asst.is_some_and(|l| i > l) => new += b,
                    ChatRole::Tool => old += b,
                    ChatRole::User if i < first_asst => pre += b,
                    ChatRole::User => new += b,
                }
            }
            let fixed = c.system_prompt.as_deref().map_or(0, str::len) + fixed_bytes;
            let (f, p, a, n, o) = (
                estimate_tokens(fixed),
                estimate_tokens(pre),
                estimate_tokens(asst),
                estimate_tokens(new),
                estimate_tokens(old),
            );
            let billed = f + p + a + n + o;
            println!("{turn:>4} | {billed:>6} | {f:>12} | {p:>15} | {a:>9} | {n:>16} | {o:>20}");
            tot += billed;
            tot_fixed += f;
            tot_pre += p;
            tot_asst += a;
            tot_new += n;
            tot_old += o;
        }
        let pct = |x: u64| x * 100 / tot.max(1);
        println!(
            "total {tot} input tokens over {} turns (worker reported {}): system+tools {}%, preloaded files {}%, assistant {}%, new tool results {}%, re-sent tool results {}%",
            convs.len(),
            output.token_usage,
            pct(tot_fixed),
            pct(tot_pre),
            pct(tot_asst),
            pct(tot_new),
            pct(tot_old)
        );
        let once = tot_fixed / convs.len() as u64 + tot_pre / convs.len() as u64 + tot_new + tot_asst / convs.len() as u64;
        println!(
            "billed once (each message paid on the turn it first appears): about {once} tokens, {}% of the total",
            pct(once)
        );
        println!("changes: {}", output.changes.len());
    }

    #[tokio::test]
    #[ignore = "I-027 S1 measurement"]
    async fn measure_rebilled_tokens() {
        measure(
            "A one large target, 200-line pages",
            &["crates/core/src/runtime/mod.rs"],
            &[(0, None, 200), (0, Some(1000), 200), (0, Some(2000), 200), (0, Some(3000), 200)],
        )
        .await;
        measure(
            "B one large target, 2000-line pages",
            &["crates/core/src/runtime/mod.rs"],
            &[(0, None, 2000), (0, Some(2001), 2000), (0, Some(4001), 2000)],
        )
        .await;
        measure(
            "C three targets, one 400-line read each",
            &[
                "crates/application/src/daemon/chat/coding_task.rs",
                "crates/application/src/agent/factory.rs",
                "crates/core/src/runtime/mod.rs",
            ],
            &[(0, None, 400), (1, None, 400), (2, None, 400)],
        )
        .await;
        measure(
            "D one medium target, 200-line pages",
            &["crates/agents/src/worker/context.rs"],
            &[(0, None, 200), (0, Some(200), 200)],
        )
        .await;
    }
}
```
