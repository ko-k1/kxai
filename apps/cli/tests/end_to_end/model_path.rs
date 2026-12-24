//! What a default turn sends its model, linked (I-098 S2): no route, no
//! compiled context, and only the default tools; each comes back with the
//! key that keeps it ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::SeenRequest;
use super::{append_marker, ask};
use crate::harness::Scenario;

/// The tools a default turn no longer offers (A4): six come back by name in
/// `[tools] extra`, `world_why` with `[subagents] run_coding_task`.
const EXTRA: [&str; 6] = [
    "find_symbol",
    "find_references",
    "call_graph",
    "module_graph",
    "data_analyze",
    "describe_image",
];

/// The guidance sources a default turn no longer sends (A1, A2).
const ROUTE: &str = "router";
const COMPILED: &str = "chat_context";

/// A chat turn writes `src/util.rs`, then one asks about it: the second
/// names a file the world now holds a version of, which is what the compiled
/// context is made from.
fn write_then_ask(scenario: &Scenario) {
    for prompt in ["WRITE: src/util.rs", "what does src/util.rs do?"] {
        let run = ask(scenario, prompt);
        assert_eq!(
            run.code,
            Some(0),
            "{run}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
    }
}

/// Each chat request the model saw, in order.
fn chat_requests(scenario: &Scenario) -> Vec<SeenRequest> {
    scenario
        .model
        .requests()
        .into_iter()
        .filter(|request| request.line.starts_with("chat "))
        .collect()
}

/// The guidance sources of each chat request, in order.
fn chat_sources(scenario: &Scenario) -> Vec<Vec<String>> {
    scenario
        .model
        .guidance()
        .into_iter()
        .filter(|(line, _)| line.starts_with("chat "))
        .map(|(_, guidance)| guidance.into_iter().map(|(source, _)| source).collect())
        .collect()
}

/// A1, A2, A4: the audit saw a `Routing:` note on every turn, a compiled
/// block that said only that a commit passed, and seven tools no parity run
/// needed, about 1,450 tokens a request.
#[test]
fn a_default_turn_sends_no_route_no_compiled_context_and_the_default_tools() {
    let scenario = Scenario::start(append_marker);

    write_then_ask(&scenario);

    let requests = chat_requests(&scenario);
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(scenario.model.routing_notes(), Vec::<String>::new());
    for sources in chat_sources(&scenario) {
        assert!(
            !sources
                .iter()
                .any(|source| source == ROUTE || source == COMPILED),
            "{sources:?}"
        );
    }
    for request in &requests {
        for tool in EXTRA.iter().chain(&["world_why"]) {
            assert!(
                !request.tools.iter().any(|name| name == tool),
                "{request:?}"
            );
        }
        for tool in ["read_file", "grep_code", "edit_file", "bash", "load_tools"] {
            assert!(request.tools.iter().any(|name| name == tool), "{request:?}");
        }
        // I-103 S17: a turn that uses no agent does not carry their tool.
        assert!(
            !request.tools.iter().any(|name| name == "agent"),
            "{request:?}"
        );
    }
}

/// I-103 S18: a model is shown each tool's arguments in the order the
/// definition gives them, and its own calls as it wrote them.
///
/// WHY linked: the GUI's toolkit makes JSON objects keep their order in any
/// build it is part of, the workspace's among them, so a unit test passes
/// there whatever the daemon does. This daemon is built without it, as the
/// one people run is.
#[test]
fn a_model_is_shown_arguments_in_the_order_they_were_given() {
    let scenario = Scenario::start(append_marker);

    write_then_ask(&scenario);

    let requests = scenario.model.requests();
    let given: [(&str, &[&str]); 4] = [
        ("read_file", &["path", "offset", "limit"]),
        (
            "grep_code",
            &["pattern", "path_glob", "output", "max_results"],
        ),
        (
            "edit_file",
            &["path", "old_text", "new_text", "replace_all"],
        ),
        ("write_file", &["path", "content"]),
    ];
    for (tool, given) in given {
        assert_eq!(requests[0].arguments[tool], given, "{tool}");
    }
    let wrote = requests
        .iter()
        .flat_map(|request| &request.calls)
        .find(|call| call.contains("\"content\""))
        .expect("the turn's write_file call, sent back with its result");
    assert!(wrote.starts_with("{\"path\":"), "{wrote}");
}

/// A4: `[tools] extra` offers each tool it names again, and nothing else
/// that left the default turn.
#[test]
fn tools_extra_offers_the_tools_it_names() {
    let names = EXTRA.map(|name| format!("{name:?}")).join(", ");
    let scenario = Scenario::configured(append_marker, &format!("[tools]\nextra = [{names}]\n"));

    write_then_ask(&scenario);

    for request in chat_requests(&scenario) {
        for tool in EXTRA {
            assert!(request.tools.iter().any(|name| name == tool), "{request:?}");
        }
        assert!(
            !request.tools.iter().any(|name| name == "world_why"),
            "{request:?}"
        );
    }
    for sources in chat_sources(&scenario) {
        assert!(
            !sources.iter().any(|source| source == COMPILED),
            "{sources:?}"
        );
    }
}

/// A2, A4: `[subagents] run_coding_task = true`, the old pipeline, brings
/// back what reads its records: the compiled context and `world_why`.
#[test]
fn run_coding_task_brings_back_the_compiled_context_and_world_why() {
    let scenario = Scenario::delegating(append_marker);

    write_then_ask(&scenario);

    let requests = chat_requests(&scenario);
    for request in &requests {
        assert!(
            request.tools.iter().any(|name| name == "world_why"),
            "{request:?}"
        );
        for tool in EXTRA {
            assert!(
                !request.tools.iter().any(|name| name == tool),
                "{request:?}"
            );
        }
    }
    let asked = chat_sources(&scenario)
        .into_iter()
        .last()
        .expect("the question's request");
    assert!(asked.iter().any(|source| source == COMPILED), "{asked:?}");
}
