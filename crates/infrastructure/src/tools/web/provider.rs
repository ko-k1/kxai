//! Search backends behind `web_search`.
//!
//! The backend is chosen from the environment so no key ever lives in the
//! repository: an explicit `KOTELI_WEB_SEARCH_PROVIDER`, otherwise the first
//! configured provider, otherwise the keyless DuckDuckGo fallback.

use reqwest::{Method, Url};
use serde_json::{Value, json};

use super::html;
use super::net;

const PROVIDER_ENV: &str = "KOTELI_WEB_SEARCH_PROVIDER";
const BRAVE_KEY_ENV: &str = "BRAVE_SEARCH_API_KEY";
const TAVILY_KEY_ENV: &str = "TAVILY_API_KEY";
const SEARXNG_URL_ENV: &str = "SEARXNG_BASE_URL";

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SNIPPET_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchProvider {
    Brave,
    Tavily,
    SearxNg,
    DuckDuckGo,
}

impl SearchProvider {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Brave => "brave",
            Self::Tavily => "tavily",
            Self::SearxNg => "searxng",
            Self::DuckDuckGo => "duckduckgo",
        }
    }

    /// Resolve the backend from the environment, or explain why none is usable.
    pub(crate) fn from_env() -> Result<Self, String> {
        if let Ok(requested) = std::env::var(PROVIDER_ENV) {
            let requested = requested.trim().to_ascii_lowercase();
            let provider = match requested.as_str() {
                "brave" => Self::Brave,
                "tavily" => Self::Tavily,
                "searxng" => Self::SearxNg,
                "duckduckgo" | "ddg" => Self::DuckDuckGo,
                other => {
                    return Err(format!(
                        "unknown {PROVIDER_ENV} '{other}'; expected brave, tavily, searxng, or duckduckgo"
                    ));
                }
            };
            provider.check_configured()?;
            return Ok(provider);
        }

        for provider in [Self::Brave, Self::Tavily, Self::SearxNg] {
            if provider.check_configured().is_ok() {
                return Ok(provider);
            }
        }
        Ok(Self::DuckDuckGo)
    }

    fn check_configured(self) -> Result<(), String> {
        let missing = match self {
            Self::Brave => env_value(BRAVE_KEY_ENV).map(|_| ()).ok_or(BRAVE_KEY_ENV),
            Self::Tavily => env_value(TAVILY_KEY_ENV).map(|_| ()).ok_or(TAVILY_KEY_ENV),
            Self::SearxNg => env_value(SEARXNG_URL_ENV)
                .map(|_| ())
                .ok_or(SEARXNG_URL_ENV),
            Self::DuckDuckGo => Ok(()),
        };
        missing.map_err(|name| format!("{} search requires {name}", self.label()))
    }

    pub(crate) async fn search(
        self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchHit>, String> {
        match self {
            Self::Brave => brave(query, max_results).await,
            Self::Tavily => tavily(query, max_results).await,
            Self::SearxNg => searxng(query, max_results).await,
            Self::DuckDuckGo => duckduckgo(query, max_results).await,
        }
    }
}

pub(crate) struct SearchHit {
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) snippet: String,
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn build_url(base: &str, params: &[(&str, &str)]) -> Result<Url, String> {
    let mut url = net::parse_url(base)?;
    {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in params {
            pairs.append_pair(key, value);
        }
    }
    Ok(url)
}

/// Map a provider's result array onto [`SearchHit`]s using its field names.
fn collect_hits(
    results: Option<&Vec<Value>>,
    snippet_field: &str,
    max_results: usize,
) -> Vec<SearchHit> {
    results
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let url = entry.get("url").and_then(Value::as_str)?.to_string();
            Some(SearchHit {
                title: entry
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("(untitled)")
                    .to_string(),
                url,
                snippet: clean_snippet(entry.get(snippet_field).and_then(Value::as_str)),
            })
        })
        .take(max_results)
        .collect()
}

fn clean_snippet(raw: Option<&str>) -> String {
    // Snippets are fragments with no base to resolve against, so any relative
    // link in them is dropped to its text.
    let text = html::to_text(raw.unwrap_or_default(), None).replace('\n', " ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MAX_SNIPPET_CHARS {
        return text;
    }
    let head: String = text.chars().take(MAX_SNIPPET_CHARS).collect();
    format!("{head}…")
}

async fn brave(query: &str, max_results: usize) -> Result<Vec<SearchHit>, String> {
    let key = env_value(BRAVE_KEY_ENV).ok_or(format!("brave search requires {BRAVE_KEY_ENV}"))?;
    let count = max_results.to_string();
    let url = build_url(
        "https://api.search.brave.com/res/v1/web/search",
        &[("q", query), ("count", &count)],
    )?;

    let response = net::send(
        Method::GET,
        url,
        &[
            ("accept", "application/json".to_string()),
            ("x-subscription-token", key),
        ],
        None,
        MAX_RESPONSE_BYTES,
        net::MAX_REDIRECTS,
    )
    .await?;
    check_status(&response, "brave")?;

    let body = response.json()?;
    Ok(collect_hits(
        body.get("web")
            .and_then(|web| web.get("results"))
            .and_then(Value::as_array),
        "description",
        max_results,
    ))
}

async fn tavily(query: &str, max_results: usize) -> Result<Vec<SearchHit>, String> {
    let key =
        env_value(TAVILY_KEY_ENV).ok_or(format!("tavily search requires {TAVILY_KEY_ENV}"))?;
    let url = net::parse_url("https://api.tavily.com/search")?;
    let payload = json!({ "query": query, "max_results": max_results });

    let response = net::send(
        Method::POST,
        url,
        &[
            ("accept", "application/json".to_string()),
            ("authorization", format!("Bearer {key}")),
        ],
        Some(&payload),
        MAX_RESPONSE_BYTES,
        net::MAX_REDIRECTS,
    )
    .await?;
    check_status(&response, "tavily")?;

    let body = response.json()?;
    Ok(collect_hits(
        body.get("results").and_then(Value::as_array),
        "content",
        max_results,
    ))
}

async fn searxng(query: &str, max_results: usize) -> Result<Vec<SearchHit>, String> {
    let base =
        env_value(SEARXNG_URL_ENV).ok_or(format!("searxng search requires {SEARXNG_URL_ENV}"))?;
    let endpoint = format!("{}/search", base.trim_end_matches('/'));
    let url = build_url(&endpoint, &[("q", query), ("format", "json")])?;

    let response = net::send(
        Method::GET,
        url,
        &[("accept", "application/json".to_string())],
        None,
        MAX_RESPONSE_BYTES,
        net::MAX_REDIRECTS,
    )
    .await?;
    check_status(&response, "searxng")?;

    let body = response.json()?;
    Ok(collect_hits(
        body.get("results").and_then(Value::as_array),
        "content",
        max_results,
    ))
}

/// Keyless fallback. DuckDuckGo has no public JSON search API, so this parses
/// the lightweight HTML endpoint and is best-effort by nature.
async fn duckduckgo(query: &str, max_results: usize) -> Result<Vec<SearchHit>, String> {
    let url = build_url("https://html.duckduckgo.com/html/", &[("q", query)])?;
    let response = net::send(
        Method::GET,
        url,
        &[("accept", "text/html".to_string())],
        None,
        MAX_RESPONSE_BYTES,
        net::MAX_REDIRECTS,
    )
    .await?;
    check_status(&response, "duckduckgo")?;

    Ok(parse_duckduckgo(&response.decoded_text(), max_results))
}

fn parse_duckduckgo(body: &str, max_results: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut rest = body;

    while hits.len() < max_results {
        let Some(anchor) = rest.find("class=\"result__a\"") else {
            break;
        };
        // Back up to the opening `<a` so the href is found wherever it sits
        // among the attributes.
        let tag_start = rest[..anchor].rfind("<a").unwrap_or(anchor);
        let tail = &rest[tag_start..];
        let Some((href, after_anchor)) = anchor_href(tail) else {
            rest = &tail[1..];
            continue;
        };
        let (title, after_title) = text_until(after_anchor, "</a>");
        let snippet = after_title
            .find("class=\"result__snippet\"")
            .map(|offset| {
                let inner = &after_title[offset..];
                let start = inner.find('>').map_or(inner.len(), |index| index + 1);
                text_until(&inner[start..], "</a>").0
            })
            .unwrap_or_default();

        if let Some(url) = normalize_ddg_url(&href) {
            hits.push(SearchHit {
                title: clean_snippet(Some(&title)),
                url,
                snippet: clean_snippet(Some(&snippet)),
            });
        }
        rest = after_title;
    }
    hits
}

/// Pull the `href` out of the anchor tag starting at `tail`, returning the value
/// and the remainder after the opening tag.
fn anchor_href(tail: &str) -> Option<(String, &str)> {
    let tag_end = tail.find('>')?;
    let tag_start = tail[..tag_end].rfind("href=\"")?;
    let value_start = tag_start + "href=\"".len();
    let value_len = tail[value_start..tag_end].find('"')?;
    Some((
        tail[value_start..value_start + value_len].to_string(),
        &tail[tag_end + 1..],
    ))
}

/// Text up to `terminator`, plus the remainder after it.
fn text_until<'a>(input: &'a str, terminator: &str) -> (String, &'a str) {
    match input.find(terminator) {
        Some(end) => (input[..end].to_string(), &input[end + terminator.len()..]),
        None => (input.to_string(), ""),
    }
}

/// DuckDuckGo wraps results in a `/l/?uddg=<encoded>` redirect; unwrap it.
fn normalize_ddg_url(href: &str) -> Option<String> {
    let absolute = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    let parsed = Url::parse(&absolute).ok()?;
    let target = parsed
        .query_pairs()
        .find(|(key, _)| key == "uddg")
        .map(|(_, value)| value.to_string())
        .unwrap_or(absolute);
    net::parse_url(&target).ok().map(|url| url.to_string())
}

fn check_status(response: &net::HttpResponse, provider: &str) -> Result<(), String> {
    if response.status < 400 {
        return Ok(());
    }
    Err(format!(
        "{provider} search returned HTTP {}: {}",
        response.status,
        clean_snippet(Some(&response.text()))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_hits_and_skips_entries_without_a_url() {
        let results = vec![
            json!({ "title": "A", "url": "https://a.example", "description": "<b>first</b>" }),
            json!({ "title": "No URL", "description": "dropped" }),
            json!({ "url": "https://b.example" }),
        ];

        let hits = collect_hits(Some(&results), "description", 10);

        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].snippet, "first");
        assert_eq!(hits[1].title, "(untitled)");
    }

    #[test]
    fn collect_hits_respects_the_result_cap() {
        let results: Vec<Value> = (0..10)
            .map(|index| json!({ "title": index.to_string(), "url": format!("https://x{index}.example") }))
            .collect();

        assert_eq!(collect_hits(Some(&results), "content", 3).len(), 3);
    }

    #[test]
    fn snippets_are_stripped_of_markup_and_bounded() {
        assert_eq!(clean_snippet(Some("<b>bold</b>\n text")), "bold text");
        assert!(clean_snippet(Some(&"x".repeat(1000))).chars().count() <= MAX_SNIPPET_CHARS + 1);
    }

    #[test]
    fn duckduckgo_results_are_parsed_and_unwrapped() {
        let body = r##"
            <div><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fdocs&amp;rut=x">Example <b>Docs</b></a>
            <a class="result__snippet" href="#">The <b>docs</b> page.</a></div>
        "##;

        let hits = parse_duckduckgo(body, 5);

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://example.com/docs");
        assert_eq!(hits[0].title, "Example Docs");
        assert_eq!(hits[0].snippet, "The docs page.");
    }

    #[test]
    fn duckduckgo_parser_terminates_on_malformed_markup() {
        let hits = parse_duckduckgo("class=\"result__a\" no closing bracket", 5);

        assert!(hits.is_empty());
    }

    #[test]
    fn javascript_result_urls_are_dropped() {
        assert!(normalize_ddg_url("javascript:alert(1)").is_none());
        assert!(normalize_ddg_url("https://example.com/ok").is_some());
    }
}
