//! Web access tools: `web_search` for discovery, `web_fetch` for reading.
//!
//! Both are read-only and route every request through [`net`], which enforces
//! the http/https scheme, blocks private and loopback targets, pins DNS, caps
//! the response size, and bounds redirects.
//!
//! `web_fetch` then runs a local parsing pipeline over what came back:
//! [`readable`] drops the page's chrome, [`html`] reduces the remainder to
//! Markdown and collects its links, and [`cache`] keeps the response in a
//! caller-owned directory so paging and re-reads do not hit the network again.

mod cache;
mod fetch;
mod html;
mod markup;
mod net;
mod provider;
mod readable;
mod search;

pub use cache::project_cache_dir as project_web_cache_dir;
pub use fetch::WebFetch;
pub use search::WebSearch;
