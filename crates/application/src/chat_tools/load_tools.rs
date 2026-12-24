//! Tools a daemon turn names in one line each and sends in full only once a
//! call asks for them (I-103 S2).
//!
//! WHY: every model request carries every offered tool's definition. In the
//! comparison of 2026-12-20 koteli's definitions were 9,418 characters to
//! pi's 2,956, 1,237 tokens a call and a third of its token gap, while
//! `web_search` and `web_fetch` were never called in 60 runs and
//! `remember` only where the user asked to remember. Claude Code names such
//! tools and loads a definition on demand; this is that pattern.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use koteli_core::tool::{
    ChatMessage, Tool, ToolCall, ToolConcurrency, ToolDef, ToolOutputSink, ToolResult,
};
use serde_json::Value;

/// Name the model calls the loader by.
pub const LOAD_TOOLS_TOOL: &str = "load_tools";

/// The tools a daemon turn names but does not send until loaded, each with
/// the line the loader's definition gives it.
///
/// WHY these: in the comparison of 2026-12-20 `web_search` and `web_fetch`
/// had no call in 60 koteli runs, `search_files` is a glob `bash` also
/// answers, and `remember` and `run_checks` are asked for by name ("remember
/// …", "run the tests"); the file tools and `bash` stay in full.
///
/// WHY `agent` too (I-103 S17): its definition was 2,258 of the 6,391
/// characters a request still carried, and in 142 runs only the two
/// scenarios whose user asks for agents called it.
pub const DEFERRED_TURN_TOOLS: &[(&str, &str)] = &[
    (
        "search_files",
        "find files whose path matches a glob pattern",
    ),
    ("web_search", "search the web for pages about a query"),
    ("web_fetch", "fetch a public http or https URL as text"),
    (
        "run_checks",
        "run the project's build, lint, and tests, and report each one's outcome",
    ),
    (
        "remember",
        "keep a line the user wants remembered in later sessions (\"remember …\", \
         \"from now on …\", \"always …\")",
    ),
    // WHY no kind named: a turn that may only read has explorers and no
    // change agents, and its line must hold for it too.
    (
        "agent",
        "hand work to agents that run beside this turn, when the user asks for agents or a \
         read would not fit in your context",
    ),
];

/// `tools` with each tool [`DEFERRED_TURN_TOOLS`] names held back until a
/// `load_tools` call offers it, and that loader added when any is held back.
/// A tool the turn does not have is neither named nor loadable.
pub(crate) fn defer(tools: Vec<Arc<dyn Tool>>) -> Vec<Arc<dyn Tool>> {
    let mut named = Vec::new();
    let mut kept: Vec<Arc<dyn Tool>> = tools
        .into_iter()
        .map(|tool| {
            let name = tool.def().name;
            match line_of(&name) {
                Some(line) => {
                    let loaded = Arc::new(AtomicBool::new(false));
                    named.push(Named {
                        name,
                        line,
                        loaded: loaded.clone(),
                    });
                    Arc::new(DeferredTool {
                        inner: tool,
                        loaded,
                    }) as Arc<dyn Tool>
                }
                None => tool,
            }
        })
        .collect();
    if !named.is_empty() {
        kept.push(Arc::new(LoadTools { named }));
    }
    kept
}

/// `defs` as a turn's first request carries them: each one
/// [`DEFERRED_TURN_TOOLS`] names left out, and named in the loader's
/// definition, added when any is.
///
/// WHY: a client that estimates its context counts what is sent, not every
/// tool the turn could run (I-103 S2).
pub(crate) fn sent_definitions(defs: Vec<ToolDef>) -> Vec<ToolDef> {
    let (held, mut sent): (Vec<ToolDef>, Vec<ToolDef>) = defs
        .into_iter()
        .partition(|def| line_of(&def.name).is_some());
    if !held.is_empty() {
        sent.push(definition(held.iter().filter_map(|def| {
            line_of(&def.name).map(|line| (def.name.as_str(), line))
        })));
    }
    sent
}

fn line_of(name: &str) -> Option<&'static str> {
    DEFERRED_TURN_TOOLS
        .iter()
        .find(|(deferred, _)| *deferred == name)
        .map(|(_, line)| *line)
}

/// The loader's definition, naming each of `named` with its line.
fn definition<'a>(named: impl Iterator<Item = (&'a str, &'a str)>) -> ToolDef {
    let listed: String = named
        .map(|(name, line)| format!("\n- {name}: {line}"))
        .collect();
    ToolDef {
        name: LOAD_TOOLS_TOOL.into(),
        description: format!(
            "Load tools this turn has but has not sent you, by name; each one's full \
             definition comes with your next request. Load one before you first call \
             it:{listed}"
        ),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "names": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "The tools to load."
                }
            },
            "required": ["names"]
        }),
        is_destructive: false,
    }
}

/// A tool whose definition the turn sends only once it is loaded. It runs
/// as the tool it holds in every other way, so a call by name works even
/// before it is loaded.
struct DeferredTool {
    inner: Arc<dyn Tool>,
    loaded: Arc<AtomicBool>,
}

#[async_trait]
impl Tool for DeferredTool {
    fn def(&self) -> ToolDef {
        self.inner.def()
    }

    fn concurrency(&self) -> ToolConcurrency {
        self.inner.concurrency()
    }

    fn call_concurrency(&self, args: &Value) -> ToolConcurrency {
        self.inner.call_concurrency(args)
    }

    fn offered(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }

    fn requires_confirmation(&self, args: &Value) -> bool {
        self.inner.requires_confirmation(args)
    }

    async fn call(&self, args: Value) -> ToolResult {
        self.inner.call(args).await
    }

    async fn repeat_hint(&self, args: &Value) -> Option<String> {
        self.inner.repeat_hint(args).await
    }

    fn result_message(&self, call: &ToolCall, result: &ToolResult) -> ChatMessage {
        self.inner.result_message(call, result)
    }

    async fn stopped_result(&self, call: &ToolCall) -> Option<ToolResult> {
        self.inner.stopped_result(call).await
    }

    async fn invoke(&self, call: &ToolCall) -> ToolResult {
        self.inner.invoke(call).await
    }

    async fn invoke_streaming(
        &self,
        call: &ToolCall,
        output: Option<Arc<dyn ToolOutputSink>>,
    ) -> ToolResult {
        self.inner.invoke_streaming(call, output).await
    }
}

/// One held-back tool, as the loader names and offers it.
struct Named {
    name: String,
    line: &'static str,
    loaded: Arc<AtomicBool>,
}

/// `load_tools`: offers the named tools' definitions from the next request
/// to the end of the turn.
struct LoadTools {
    named: Vec<Named>,
}

#[async_trait]
impl Tool for LoadTools {
    fn def(&self) -> ToolDef {
        definition(
            self.named
                .iter()
                .map(|named| (named.name.as_str(), named.line)),
        )
    }

    // WHY shared: it only marks definitions to send, which no other call
    // reads.
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(names) = args.get("names").and_then(Value::as_array) else {
            return ToolResult::Error("`names` must be a list of tool names".into());
        };
        let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
        let unknown: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| !self.named.iter().any(|named| named.name == *name))
            .collect();
        if names.is_empty() || !unknown.is_empty() {
            let loadable: Vec<&str> = self.named.iter().map(|named| named.name.as_str()).collect();
            // WHY nothing loaded on a bad name: the model fixes the call and
            // sends it again, so a partial load would only be loaded twice.
            return ToolResult::Error(format!(
                "no tool to load named {}; this turn can load: {}",
                if unknown.is_empty() {
                    "in `names`".to_owned()
                } else {
                    unknown.join(", ")
                },
                loadable.join(", ")
            ));
        }
        for named in &self.named {
            if names.contains(&named.name.as_str()) {
                named.loaded.store(true, Ordering::Release);
            }
        }
        ToolResult::Text(format!(
            "Loaded {}: call {} from your next reply.",
            names.join(", "),
            if names.len() == 1 { "it" } else { "them" }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool that answers its name, standing for any turn tool.
    struct Named(&'static str);

    #[async_trait]
    impl Tool for Named {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: self.0.into(),
                description: format!("the {} tool", self.0),
                input_schema: serde_json::json!({"type": "object"}),
                is_destructive: false,
            }
        }

        async fn call(&self, _args: Value) -> ToolResult {
            ToolResult::Text(format!("ran {}", self.0))
        }
    }

    fn turn(names: &[&'static str]) -> Vec<Arc<dyn Tool>> {
        defer(
            names
                .iter()
                .map(|name| Arc::new(Named(name)) as Arc<dyn Tool>)
                .collect(),
        )
    }

    fn offered(tools: &[Arc<dyn Tool>]) -> Vec<String> {
        koteli_core::tool_loop::offered_tool_defs(tools)
            .into_iter()
            .map(|def| def.name)
            .collect()
    }

    fn loader(tools: &[Arc<dyn Tool>]) -> Arc<dyn Tool> {
        tools
            .iter()
            .find(|tool| tool.def().name == LOAD_TOOLS_TOOL)
            .cloned()
            .expect("the turn has a loader")
    }

    #[test]
    fn a_turn_sends_its_rare_tools_only_by_name_in_the_loader() {
        let tools = turn(&["read_file", "bash", "web_fetch", "remember"]);
        assert_eq!(offered(&tools), ["read_file", "bash", "load_tools"]);
        let listed = loader(&tools).def().description;
        assert!(listed.contains("- web_fetch: fetch a public"), "{listed}");
        assert!(listed.contains("- remember: keep a line"), "{listed}");
        // WHY: a tool the turn does not have is not offered to load.
        assert!(!listed.contains("run_checks"), "{listed}");
    }

    #[test]
    fn a_turn_with_no_rare_tool_has_no_loader() {
        let tools = turn(&["read_file", "edit_file", "bash"]);
        assert_eq!(offered(&tools), ["read_file", "edit_file", "bash"]);
    }

    #[tokio::test]
    async fn loading_offers_a_tool_from_the_next_request() {
        let tools = turn(&["read_file", "web_fetch", "remember"]);
        let result = loader(&tools)
            .call(serde_json::json!({"names": ["remember"]}))
            .await;
        assert!(
            matches!(&result, ToolResult::Text(text) if text == "Loaded remember: call it from your next reply."),
            "{result:?}"
        );
        assert_eq!(offered(&tools), ["read_file", "remember", "load_tools"]);
    }

    #[tokio::test]
    async fn an_unknown_name_loads_nothing_and_names_what_can_be_loaded() {
        let tools = turn(&["read_file", "web_fetch", "remember"]);
        let result = loader(&tools)
            .call(serde_json::json!({"names": ["remember", "rm_rf"]}))
            .await;
        assert!(
            matches!(&result, ToolResult::Error(error) if error == "no tool to load named rm_rf; this turn can load: web_fetch, remember"),
            "{result:?}"
        );
        assert_eq!(offered(&tools), ["read_file", "load_tools"]);
    }

    /// A tool with a hint for a repeated call, as `read_file` has.
    struct Hinting;

    #[async_trait]
    impl Tool for Hinting {
        fn def(&self) -> ToolDef {
            Named("web_fetch").def()
        }

        async fn call(&self, _args: Value) -> ToolResult {
            ToolResult::Text("page".into())
        }

        async fn repeat_hint(&self, _args: &Value) -> Option<String> {
            Some("read on".into())
        }
    }

    /// I-103 S10: a held-back tool says how to read on as the tool it holds.
    #[tokio::test]
    async fn a_held_back_tool_gives_its_tools_repeat_hint() {
        let tools = defer(vec![Arc::new(Hinting) as Arc<dyn Tool>]);
        let held = tools
            .iter()
            .find(|tool| tool.def().name == "web_fetch")
            .expect("the turn has web_fetch");
        assert_eq!(
            held.repeat_hint(&serde_json::json!({})).await.as_deref(),
            Some("read on")
        );
    }

    #[tokio::test]
    async fn a_held_back_tool_runs_when_called_before_it_is_loaded() {
        let tools = turn(&["web_fetch"]);
        let fetch = tools
            .iter()
            .find(|tool| tool.def().name == "web_fetch")
            .expect("the turn has web_fetch");
        let result = fetch.call(serde_json::json!({})).await;
        assert!(
            matches!(&result, ToolResult::Text(text) if text == "ran web_fetch"),
            "{result:?}"
        );
    }
}
