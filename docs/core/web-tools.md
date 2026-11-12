---
title: Web tools
tags: [tools, web, network, ssrf, cache, untrusted-content]
related: [security-model.md, ../agents/conversational-agent.md, ../architecture/configuration.md]
glossary: [Web Tool, SSRF, DNS Pinning, Untrusted Content]
priority: recommended
reading_order: 6
---

# Web tools

Status: **Current — web_search/web_fetch behavior** as of 2026-09-21.

`web_search` and `web_fetch` are the only tools that reach outside the project.
Both are read-only, neither is destructive, and neither requires confirmation.

## Permission

They are composed into a catalog only when the agent profile grants `web`:

```toml
[agent.planner]
tools = { write = false, read = true, bash = false, web = true }
```

`web` defaults to `true` (alias: `network`), matching the permissive defaults of
`read` and `write`. Set `web = false` to cut a profile off from the network
entirely — the tools are then absent from the catalog, not merely refused.

## `web_search`

`{ query, max_results? }` — returns ranked results as title, URL, and snippet.
`max_results` defaults to 5 and is clamped to 20.

The backend is selected from the environment, so no key lives in the repository:

| Backend | Environment variable | Notes |
|---|---|---|
| Brave Search | `BRAVE_SEARCH_API_KEY` | JSON API, preferred when configured |
| Tavily | `TAVILY_API_KEY` | JSON API, answer-oriented results |
| SearXNG | `SEARXNG_BASE_URL` | Self-hosted; base URL of the instance |
| DuckDuckGo | *(none)* | Keyless fallback; parses the HTML endpoint, best-effort |

Selection order: an explicit `KOTELI_WEB_SEARCH_PROVIDER`
(`brave`, `tavily`, `searxng`, `duckduckgo`), otherwise the first backend whose
variable is set, otherwise DuckDuckGo. Naming a provider whose variable is
missing is an error rather than a silent fallback.

## `web_fetch`

`{ url, format?, max_chars?, offset? }` — fetches one URL and returns it as text.

Everything between the response and the agent is local processing; no model is
consulted, so the same URL always yields the same text.

### Pipeline

1. **Retrieve** — from the cache when an entry is fresh, otherwise over the
   network (see [Cache](#cache)).
2. **Decode** — a byte-order mark first, then the charset the response
   declares: the `Content-Type` header, then a `<meta charset>` in the document
   head, then UTF-8. A Shift_JIS or Latin-1 page arrives as text, not mojibake.
   A body holding a NUL byte in its first 8 KiB is refused as binary, unless it
   is marked as UTF-16. A response with no `Content-Type` whose body begins with
   markup is treated as HTML.
3. **Strip chrome** — comments, `script`, `style`, `template`, and `noscript`
   go first, so a tag-shaped string inside a script is never read as markup.
   Then `nav` and `dialog` elements go; so do elements whose `role` is
   `navigation`/`banner`/`search`, which are `aria-hidden`, or whose `class`/`id`
   names chrome as a whole word (`nav`, `menu`, `sidebar`, `cookie`, `ad`,
   `promo`, `share`, `newsletter`, `breadcrumb`, `related`, …). Because a false
   positive deletes content the agent needed, the rules lean toward keeping:
   - Class names match by word, so `ad-slot` is chrome but `lead-paragraph`,
     `thread-body`, and `read-more` are not; state modifiers such as
     `has-sidebar` or `nav-open` on a layout wrapper are ignored.
   - `aside`, `footer`, and the `complementary`/`contentinfo` roles are chrome
     only outside the content. Inside an `<article>` or `<main>` they are
     callouts and bylines.
   - Nothing that contains a `<main>` or `<article>` is removed, whatever it is
     called, and elements whose end tag is optional (`li`, `p`, `td`, …) are
     never removed as a unit.

   A `<main>`, or else the `<article>` with the most text, then wins when the
   page marks one. Every step is guarded: a reduction that leaves too little
   text is discarded in favour of the larger candidate, so a page that does not
   follow the conventions is passed through rather than emptied.
4. **Reduce** — remaining markup becomes Markdown: headings keep their level
   (`##`), list items keep a bullet, `<img>` contributes its `alt`, and links
   keep their target as `[text](url)` with relative `href`s resolved against the
   final URL, so a listed page can be fetched in turn. A link with no text — a
   vote arrow, a logo — is kept out of the prose and listed only under `links`.
5. **Window** — `max_chars` characters from `offset` (see [Paging](#paging)).

Plain text and JSON skip steps 3 and 4; they are already content.

### Formats

| `format` | Output |
|---|---|
| `markdown` *(default)* | Cleaned Markdown under a short header: URL, title, content type, and cache age |
| `json` | One object: `notice`, `url`, `title`, `content_type`, `cached_seconds_ago`, `characters`, `content`, and `links` (up to 100 as `{text, url}`) |
| `raw` | The body exactly as sent, with no cleaning — still charset-decoded and still refused if binary |

`json` suits an agent that wants to act on the links or the character counts
without re-parsing prose; `markdown` suits one that will simply read the page.

### Paging

`max_chars` defaults to 30,000 and is clamped to 200,000. A page longer than the
window ends with the offset to continue from:

```
[characters 1–30000 of 82104; use offset=30001 to read more]
```

Pass that `offset` back to read the next page — served from the cache, so paging
a long document costs one request. The structured form carries the same values
under `characters`. Offsets and limits count characters, not bytes.

### Cache

Responses are cached in a directory chosen by whoever composed the tools.
Chat turns run in the daemon, which uses
`~/.koteli/runtime/<project-hash>/web-cache`, alongside everything else it
keeps for the project; a runtime without a home, such as `koteli-cli chat`,
uses a temporary directory. No client composes web tools of its own, so a
client never caches pages, and nothing is cached in the project. What is stored is the *response* — body,
content type, final URL — not a rendering of it, so re-reading a page at a
different `format` or `offset` costs nothing and always pages over identical
content. Entries are keyed by a hash of the requested URL, which is stored
alongside so a collision cannot serve the wrong page.

Only successful responses are stored, so a transient 5xx is retried on the
next call rather than replayed. Entries are written to a temporary file and
renamed into place, so a concurrent read never sees a partial body, and the
file I/O runs off the async runtime.

Entries stay fresh for 15 minutes, and expired ones — along with temporary
files abandoned by a killed process — are pruned on write.
`KOTELI_WEB_CACHE_TTL_SECS` overrides the window; `KOTELI_WEB_CACHE_TTL_SECS=0`
disables the cache entirely. The cache is best-effort throughout: an unwritable
directory or an unreadable entry degrades to a live fetch, never to an error.

Tools built with `WebFetch::new()` have no cache; `WebFetch::with_cache(root)`
is what the tool catalogs use.

## Network boundary

Every request from either tool passes the same checks:

- **Scheme** — `http` and `https` only; URLs carrying credentials are rejected.
  An `http` URL is tried over `https` first and falls back to plain `http` only
  when TLS does not connect; an `https` URL is never downgraded.
- **Destination** — the host is resolved and every returned address must be
  publicly routable. Loopback, private, link-local (including the
  `169.254.169.254` metadata address), carrier-grade NAT, benchmarking,
  documentation, multicast, and reserved ranges are refused, for IPv4, IPv6, and
  IPv4-mapped IPv6 alike.
- **DNS pinning** — the checked addresses are pinned onto the client that sends
  the request, so a second DNS answer cannot redirect it to a private host
  (DNS rebinding).
- **Redirects** — followed manually, at most 5 hops, with every hop re-checked.
- **Size and time** — response bodies are capped (4 MiB for `web_fetch`, 2 MiB
  for search backends) with a 10s connect and 30s total timeout.

Set `KOTELI_WEB_ALLOW_PRIVATE=1` to allow private targets — needed for a SearXNG
instance on the local network, and an explicit opt-out of the SSRF guard.

## Untrusted content

Fetched pages and search snippets are attacker-controlled text. Both tools
prefix their output with a notice marking the content as untrusted data to be
read, never as instructions to follow; in the structured form it is the `notice`
field. Prompts and reviewers should treat any
imperative found inside tool output accordingly.

## Testing

Unit tests cover URL validation, the address classifier, HTML reduction, and
result parsing. Network-dependent checks live in
`crates/infrastructure/tests/web_tools_live.rs` and are `#[ignore]`d by default:

```bash
cargo test -p koteli-infrastructure --test web_tools_live -- --ignored
```

## Related documents

- [Documentation Index](../INDEX.md)
- [Security Model](security-model.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Configuration](../architecture/configuration.md)
