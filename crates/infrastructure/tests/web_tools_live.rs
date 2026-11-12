//! Live network checks for the web tools.
//!
//! Ignored by default so offline and sandboxed builds stay green. Run with:
//! `cargo test -p koteli-infrastructure --test web_tools_live -- --ignored`

use koteli_core::tool::{Tool, ToolResult};
use koteli_infrastructure::tools::{WebFetch, WebSearch, project_web_cache_dir};
use serde_json::{Value, json};

fn text(result: ToolResult) -> String {
    match result {
        ToolResult::Text(text) => text,
        ToolResult::Error(error) => panic!("tool returned an error: {error}"),
    }
}

#[tokio::test]
#[ignore = "requires network access"]
async fn fetches_and_renders_a_live_page() {
    let result = WebFetch::new()
        .call(json!({ "url": "https://example.com/", "max_chars": 2000 }))
        .await;

    let output = text(result);
    assert!(output.contains("URL: https://example.com/"), "{output}");
    assert!(output.contains("Example Domain"), "{output}");
    assert!(
        !output.contains("<html"),
        "markup should be stripped: {output}"
    );
}

#[tokio::test]
#[ignore = "requires network access"]
async fn follows_redirects_to_the_final_url() {
    let result = WebFetch::new()
        .call(json!({ "url": "https://httpbin.org/redirect-to?url=https%3A%2F%2Fexample.com%2F" }))
        .await;

    assert!(text(result).contains("https://example.com/"));
}

#[tokio::test]
#[ignore = "requires network access"]
async fn upgrades_a_plain_http_url_to_https() {
    let result = WebFetch::new()
        .call(json!({ "url": "http://example.com/", "max_chars": 500 }))
        .await;

    assert!(text(result).contains("URL: https://example.com/"));
}

#[tokio::test]
#[ignore = "requires network access"]
async fn keeps_links_navigable_and_pages_long_pages() {
    let tool = WebFetch::new();

    let first = text(
        tool.call(json!({ "url": "https://www.rust-lang.org/learn", "max_chars": 400 }))
            .await,
    );
    let second = text(
        tool.call(json!({
            "url": "https://www.rust-lang.org/learn",
            "max_chars": 400,
            "offset": 401
        }))
        .await,
    );

    assert!(
        first.contains("](https://"),
        "links should survive: {first}"
    );
    assert!(first.contains("use offset=401 to read more"), "{first}");
    assert!(second.contains("characters 401"), "{second}");
}

#[tokio::test]
#[ignore = "requires network access"]
async fn refuses_binary_responses_even_when_raw_is_set() {
    let result = WebFetch::new()
        .call(json!({ "url": "https://www.rust-lang.org/static/images/favicon.svg", "raw": true }))
        .await;

    match result {
        ToolResult::Error(error) => assert!(
            error.contains("binary") || error.contains("content type"),
            "{error}"
        ),
        ToolResult::Text(output) => assert!(!output.contains('\u{0}'), "{output}"),
    }
}

#[tokio::test]
#[ignore = "requires network access"]
async fn json_format_returns_structured_content_and_links() {
    let result = WebFetch::new()
        .call(json!({
            "url": "https://www.rust-lang.org/learn",
            "format": "json",
            "max_chars": 600
        }))
        .await;

    let value: Value = serde_json::from_str(&text(result)).expect("valid json");

    assert_eq!(value["content_type"], "text/html");
    assert!(value["content"].as_str().is_some_and(|c| !c.is_empty()));
    assert!(
        value["links"]
            .as_array()
            .is_some_and(|links| !links.is_empty()),
        "links should be listed: {value}"
    );
    assert!(value["characters"]["total"].as_u64().unwrap() > 0);
}

#[tokio::test]
#[ignore = "requires network access"]
async fn the_second_read_of_a_page_is_served_from_the_daemon_store() {
    let root = tempfile::tempdir().unwrap();
    let tool = WebFetch::with_cache(project_web_cache_dir(root.path()));
    let request = json!({ "url": "https://www.rust-lang.org/learn", "max_chars": 300 });

    let first = text(tool.call(request.clone()).await);
    let second = text(tool.call(request).await);

    assert!(!first.contains("from cache"), "first read is live: {first}");
    assert!(second.contains("Retrieved: from cache"), "{second}");
    assert!(
        root.path().join("web-cache").is_dir(),
        "entries belong in the directory the daemon keeps for the project"
    );
}

#[tokio::test]
#[ignore = "requires network access and a configured search provider"]
async fn searches_the_web() {
    let result = WebSearch::new()
        .call(json!({ "query": "rust async trait", "max_results": 3 }))
        .await;

    let output = text(result);
    assert!(output.contains("results for"), "{output}");
    assert!(output.contains("http"), "{output}");
}
