# I-029 — superseded read results stop eating the token budget

Status: complete — 2026-11-17

## Goal

A worker that reads a large target in many ranges stays inside its token
budget for its change. Initiative and queue: [now.md](../../dev/now.md).
Design: [worker agent](../../docs/agents/worker-agent.md#read-chains-and-re-sent-tool-results-design).

## Progress log

- 2026-11-17: the user approved I-029.
- 2026-11-17 S1 (T-143): measured 13-read chains on `factory.rs` at
  `6c44e97^`: re-sent tool results are 62–82% of what is billed; Option 2
  saves 0% on disjoint or sliding pages and 39–70% when windows are read
  again. Recommended Option 2, with each read's range recorded in the
  benchmark's signals (Option 6). Waiting on the user's choice.
- 2026-11-17: the user accepted Option 2 and Option 6 for S2.
- 2026-11-17 S2 (T-144): built `worker::superseded` through
  `ToolLoopObserver::shorten_tool_results`, and the benchmark's
  `outline_lines`, `outline_lines_again`, and `outline_ranges`. The new
  13-read scenario merges at 134,565 tokens; without stubs it overflowed
  32,000 after 8 reads.
- 2026-11-17 S3 (T-145): the design records the decision and the unknowns; I-029 closed on its exit criteria.

## Measurement

The targets are read from the change's parent, so write them out first,
then append the module below to `crates/agents/src/worker/tests.rs`, run
it, and revert the file:

```sh
T=$(mktemp -d)
git show 6c44e97^:crates/application/src/agent/factory.rs > "$T/factory.rs"
git show 6c44e97^:crates/application/src/agent/spend.rs > "$T/spend.rs"
git show 6c44e97^:Cargo.toml > "$T/Cargo.toml"
MEASURE_SRC="$T" cargo test -q -p koteli-agents --lib read_chain_measure -- --ignored --nocapture
```

```rust
// ---- I-029 S1 throwaway measurement: not to be committed ----
mod read_chain_measure {
    use super::*;
    use koteli_core::tool::{ChatMessage as Msg, ChatRole};
    use koteli_shared::context::estimate_tokens;
    use std::collections::HashMap;

    const STUB: &str = "[read_file crates/application/src/agent/factory.rs lines 1-200: superseded by a later read of the same lines]";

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

    fn src(name: &str) -> String {
        let dir = std::env::var("MEASURE_SRC").expect("MEASURE_SRC");
        std::fs::read_to_string(PathBuf::from(dir).join(name)).unwrap()
    }

    /// Range a read covers, clamped to the file.
    fn range(args: &serde_json::Value, lines: usize) -> (String, usize, usize) {
        let off = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
        let lim = args["limit"].as_u64().unwrap_or(200).clamp(1, 2000) as usize;
        let path = args["path"].as_str().unwrap_or_default().to_string();
        (path, off.min(lines), (off + lim - 1).min(lines))
    }

    async fn measure(name: &str, reads: &[(usize, usize)]) {
        let target = "crates/application/src/agent/factory.rs";
        let other = "crates/application/src/agent/spend.rs";
        let text = src("factory.rs");
        let lines = text.lines().count();
        let repo = Arc::new(TestRepository::new());
        repo.write_file(&PathBuf::from(target), text.as_bytes()).await.unwrap();
        repo.write_file(&PathBuf::from(other), src("spend.rs").as_bytes()).await.unwrap();
        repo.write_file(&PathBuf::from("Cargo.toml"), src("Cargo.toml").as_bytes())
            .await
            .unwrap();

        let mut t = task(target);
        t.context_refs = [target, other]
            .iter()
            .map(|p| ContextRef { kind: ContextKind::File, id: (*p).into(), scope: Scope::ReadWrite })
            .collect();
        t.tool_permissions.read = true;
        t.tool_permissions.write = true;
        t.budget.max_tokens = 100_000_000;

        let mut script: VecDeque<(String, Vec<ToolCall>)> = VecDeque::new();
        for (i, (offset, limit)) in reads.iter().enumerate() {
            script.push_back((
                format!("Reading part {i}."),
                vec![tool_call_with_id(
                    &format!("r{i}"),
                    "read_file",
                    json!({"path": target, "offset": offset, "limit": limit}),
                )],
            ));
        }
        let line = text
            .lines()
            .skip(lines / 2)
            .find(|l| l.trim().len() > 30 && text.matches(*l).count() == 1)
            .unwrap()
            .to_string();
        script.push_back((
            "Editing.".into(),
            vec![tool_call_with_id(
                "e",
                "edit_file",
                json!({"path": target, "old_text": line, "new_text": format!("{line} // changed")}),
            )],
        ));
        script.push_back(("Done: changed one line.".into(), vec![]));

        let tools = code_repository_tools(
            Arc::new(WorkspaceRepository::new(repo.clone())),
            true,
            t.writable_paths(),
        );
        let fixed_bytes: usize =
            tools.iter().map(|tool| serde_json::to_vec(&tool.def()).unwrap().len()).sum();
        let backend = Arc::new(BillingBackend {
            script: Mutex::new(script),
            fixed_bytes,
            conversations: Mutex::new(vec![]),
        });
        let (output, _) = run_worker(t, backend.clone(), repo).await;

        println!("\n== {name}: {} reads of {target} ({lines} lines, {} bytes)", reads.len(), text.len());
        println!("turn | billed | cumulative | system+tools | preloaded | assistant | new tool | re-sent tool | re-sent covered | option 2 billed | option 2 cumulative");
        let convs = backend.conversations.lock().unwrap();
        let (mut tot, mut tot_old, mut tot_cov, mut tot2) = (0u64, 0u64, 0u64, 0u64);
        let (mut over, mut over2) = (None, None);
        for (turn, c) in convs.iter().enumerate() {
            // Each read call's range by call id, and its position.
            let mut calls: HashMap<String, (usize, (String, usize, usize))> = HashMap::new();
            for (i, m) in c.messages.iter().enumerate() {
                for call in &m.tool_calls {
                    if call.name == "read_file" {
                        calls.insert(call.id.clone(), (i, range(&call.args, lines)));
                    }
                }
            }
            let covered = |id: &str| -> bool {
                let Some((pos, (p, s, e))) = calls.get(id) else { return false };
                calls.values().any(|(q, (p2, s2, e2))| q > pos && p2 == p && s2 <= s && e2 >= e)
            };
            let first_asst = c.messages.iter().position(|m| m.role == ChatRole::Assistant).unwrap_or(c.messages.len());
            let last_asst = c.messages.iter().rposition(|m| m.role == ChatRole::Assistant);
            let (mut pre, mut asst, mut new, mut old, mut cov) = (0, 0, 0, 0, 0);
            for (i, m) in c.messages.iter().enumerate() {
                let b = msg_bytes(m);
                match m.role {
                    ChatRole::Assistant => asst += b,
                    ChatRole::Tool if last_asst.is_some_and(|l| i > l) => new += b,
                    ChatRole::Tool => {
                        old += b;
                        if m.tool_call_id.as_deref().is_some_and(covered) {
                            cov += b;
                        }
                    }
                    ChatRole::User if i < first_asst => pre += b,
                    ChatRole::User => new += b,
                }
            }
            let stubs = if cov > 0 {
                c.messages
                    .iter()
                    .filter(|m| m.role == ChatRole::Tool && m.tool_call_id.as_deref().is_some_and(covered))
                    .count()
                    * STUB.len()
            } else {
                0
            };
            let fixed = c.system_prompt.as_deref().map_or(0, str::len) + fixed_bytes;
            let (f, p, a, n, o) = (
                estimate_tokens(fixed),
                estimate_tokens(pre),
                estimate_tokens(asst),
                estimate_tokens(new),
                estimate_tokens(old),
            );
            let billed = f + p + a + n + o;
            let billed2 = f + p + a + n + estimate_tokens(old - cov + stubs);
            tot += billed;
            tot2 += billed2;
            tot_old += o;
            tot_cov += estimate_tokens(cov);
            if tot > 200_000 && over.is_none() {
                over = Some(turn);
            }
            if tot2 > 200_000 && over2.is_none() {
                over2 = Some(turn);
            }
            println!(
                "{turn:>4} | {billed:>6} | {tot:>10} | {f:>12} | {p:>9} | {a:>9} | {n:>8} | {o:>12} | {:>15} | {billed2:>15} | {tot2:>19}",
                estimate_tokens(cov)
            );
        }
        let pct = |x: u64| x * 100 / tot.max(1);
        println!(
            "total {tot} input tokens over {} turns (worker reported {}); re-sent tool results {} ({}%), of them covered by a later read {} ({}%); option 2 total {tot2} ({}% less); over 200,000 at turn {:?}, with option 2 at turn {:?}; changes: {}",
            convs.len(),
            output.token_usage,
            tot_old,
            pct(tot_old),
            tot_cov,
            pct(tot_cov),
            100 - pct(tot2),
            over,
            over2,
            output.changes.len()
        );
    }

    #[tokio::test]
    #[ignore = "I-029 S1 measurement"]
    async fn measure_read_chains() {
        // 13 reads in 14 turns, as the live run's worst scenario.
        let disjoint: Vec<(usize, usize)> = (0..13).map(|i| (1 + i * 150, 150)).collect();
        measure("E disjoint 150-line pages", &disjoint).await;
        let sliding: Vec<(usize, usize)> = (0..13).map(|i| (1 + i * 75, 150)).collect();
        measure("F sliding 150-line windows, half overlapping", &sliding).await;
        let cycle = [1usize, 500, 1000, 1500];
        let rereads: Vec<(usize, usize)> = (0..13).map(|i| (cycle[i % 4], 200)).collect();
        measure("G four 200-line windows read again in turn", &rereads).await;
        let same: Vec<(usize, usize)> = (0..13).map(|_| (1, 200)).collect();
        measure("H the default window read 13 times", &same).await;
        let wide: Vec<(usize, usize)> = (0..13).map(|i| (1 + (i % 2) * 1000, 1000)).collect();
        measure("I two 1,000-line halves read again in turn", &wide).await;
    }
}
```
