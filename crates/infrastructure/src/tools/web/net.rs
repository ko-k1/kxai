//! Guarded HTTP egress shared by the web tools.
//!
//! Every request is validated before it leaves the process: only `http`/`https`
//! is accepted, credentials in the URL are rejected, and the resolved addresses
//! must be publicly routable. The checked addresses are then pinned onto a
//! one-shot client so a later DNS answer cannot redirect the request to a
//! private host (DNS rebinding). Redirects are followed manually so that every
//! hop repeats the same checks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use encoding_rs::Encoding;
use reqwest::{Method, Url};
use serde_json::Value;
use tokio::net::lookup_host;

/// Escape hatch for self-hosted backends (for example a SearXNG instance on the
/// local network). Off unless the operator opts in.
const ALLOW_PRIVATE_ENV: &str = "KOTELI_WEB_ALLOW_PRIVATE";

pub(crate) const USER_AGENT: &str = concat!("koteli/", env!("CARGO_PKG_VERSION"), " (+web_tools)");
pub(crate) const MAX_REDIRECTS: usize = 5;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Prefix scanned for an undeclared `<meta charset>`.
const META_SNIFF_BYTES: usize = 2048;
/// Prefix scanned for the NUL byte that marks a body as binary.
const BINARY_SNIFF_BYTES: usize = 8192;

#[derive(Clone)]
pub(crate) struct HttpResponse {
    pub(crate) final_url: Url,
    pub(crate) status: u16,
    pub(crate) content_type: Option<String>,
    pub(crate) body: Vec<u8>,
}

impl HttpResponse {
    pub(crate) fn text(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.body)
    }

    /// Decode the body using the charset the response declares.
    ///
    /// The `Content-Type` header wins; otherwise a `<meta charset>` in the
    /// document head is honoured, and UTF-8 is the fallback. Without this a
    /// Shift_JIS or Latin-1 page arrives as mojibake.
    pub(crate) fn decoded_text(&self) -> String {
        // `decode` also honours a byte-order mark, which outranks any label.
        self.encoding().decode(&self.body).0.into_owned()
    }

    /// The encoding the body declares, by header, then by `<meta>`.
    fn encoding(&self) -> &'static Encoding {
        self.declared_charset()
            .and_then(|label| Encoding::for_label(label.as_bytes()))
            .or_else(|| sniff_meta_charset(&self.body))
            .unwrap_or(encoding_rs::UTF_8)
    }

    /// `charset=` parameter of the `Content-Type` header, if present.
    fn declared_charset(&self) -> Option<String> {
        let content_type = self.content_type.as_deref()?;
        content_type.split(';').skip(1).find_map(|parameter| {
            let (name, value) = parameter.split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case("charset")
                .then(|| value.trim().trim_matches(['"', '\'']).to_string())
        })
    }

    pub(crate) fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body)
            .map_err(|error| format!("response was not valid JSON: {error}"))
    }

    /// Whether the body looks like binary rather than text.
    ///
    /// A NUL byte in the prefix is the same heuristic `grep` and `git` use, and
    /// it keeps an octet-stream from being lossy-decoded into the transcript.
    ///
    /// UTF-16 text is full of NUL bytes by construction, so a body that marks
    /// itself as UTF-16 — by byte-order mark or by label — is exempt.
    pub(crate) fn looks_binary(&self) -> bool {
        let encoding = Encoding::for_bom(&self.body)
            .map(|(encoding, _)| encoding)
            .unwrap_or_else(|| self.encoding());
        if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
            return false;
        }
        self.body[..self.body.len().min(BINARY_SNIFF_BYTES)].contains(&0)
    }
}

/// Look for `<meta charset=...>` (or a `content="...; charset=..."` form) in the
/// document prefix, the way browsers pre-scan before decoding.
///
/// Every `charset` in the prefix is tried in turn: the first may be a word in a
/// script or a stylesheet rather than a declaration.
fn sniff_meta_charset(body: &[u8]) -> Option<&'static Encoding> {
    let prefix =
        String::from_utf8_lossy(&body[..body.len().min(META_SNIFF_BYTES)]).to_ascii_lowercase();

    prefix.match_indices("charset").find_map(|(at, _)| {
        let value = prefix[at + "charset".len()..]
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .trim_start_matches(['"', '\'']);
        let label: String = value
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect();
        let encoding = Encoding::for_label(label.as_bytes())?;
        // A declaration readable as ASCII cannot be UTF-16, whatever it says;
        // browsers decode such a page as UTF-8, and so does this.
        Some(
            if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
                encoding_rs::UTF_8
            } else {
                encoding
            },
        )
    })
}

pub(crate) fn parse_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|error| format!("invalid url '{raw}': {error}"))?;
    check_url(&url)?;
    Ok(url)
}

fn check_url(url: &Url) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "unsupported url scheme '{other}'; use http or https"
            ));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("urls with embedded credentials are not allowed".into());
    }
    if url.host_str().is_none() {
        return Err("url is missing a host".into());
    }
    Ok(())
}

fn allow_private() -> bool {
    matches!(
        std::env::var(ALLOW_PRIVATE_ENV).as_deref(),
        Ok("1") | Ok("true")
    )
}

/// Resolve the URL host and reject any address that is not publicly routable.
async fn resolve_public_addrs(url: &Url) -> Result<Vec<SocketAddr>, String> {
    let host = url.host_str().ok_or("url is missing a host")?;
    let port = url
        .port_or_known_default()
        .ok_or("url is missing a usable port")?;

    let addrs: Vec<SocketAddr> = lookup_host((host, port))
        .await
        .map_err(|error| format!("failed to resolve '{host}': {error}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("'{host}' did not resolve to any address"));
    }
    if allow_private() {
        return Ok(addrs);
    }
    if let Some(blocked) = addrs.iter().find(|addr| !is_public(addr.ip())) {
        return Err(format!(
            "'{host}' resolves to the non-public address {}; set {ALLOW_PRIVATE_ENV}=1 to allow private targets",
            blocked.ip()
        ));
    }
    Ok(addrs)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        // 100.64.0.0/10 carrier-grade NAT
        || (a == 100 && (64..128).contains(&b))
        // 198.18.0.0/15 benchmarking
        || (a == 198 && (18..20).contains(&b))
        // 240.0.0.0/4 reserved
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_v4(mapped);
    }
    let segments = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // fc00::/7 unique local
        || (segments[0] & 0xfe00) == 0xfc00
        // fe80::/10 link local
        || (segments[0] & 0xffc0) == 0xfe80
        // 2001:db8::/32 documentation
        || (segments[0] == 0x2001 && segments[1] == 0x0db8))
}

/// Build a client whose DNS answer is pinned to the addresses already checked.
fn pinned_client(url: &Url, addrs: &[SocketAddr]) -> Result<reqwest::Client, String> {
    let host = url.host_str().ok_or("url is missing a host")?;
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|error| format!("failed to build http client: {error}"))
}

async fn read_body_capped(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("failed to read response body: {error}"))?
    {
        let remaining = max_bytes.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        let take = remaining.min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    Ok(body)
}

/// Send one guarded request, following at most `max_redirects` hops.
pub(crate) async fn send(
    method: Method,
    url: Url,
    headers: &[(&str, String)],
    body: Option<&Value>,
    max_bytes: usize,
    max_redirects: usize,
) -> Result<HttpResponse, String> {
    let mut current = url;
    let mut hops = 0usize;

    loop {
        check_url(&current)?;
        let addrs = resolve_public_addrs(&current).await?;
        let client = pinned_client(&current, &addrs)?;

        let mut request = client.request(method.clone(), current.clone());
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if let Some(body) = body {
            request = request.json(body);
        }

        let response = request
            .send()
            .await
            .map_err(|error| format!("request to {current} failed: {error}"))?;
        let status = response.status();

        if status.is_redirection() {
            if hops >= max_redirects {
                return Err(format!("too many redirects (limit {max_redirects})"));
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| format!("{current} returned {status} without a Location header"))?;
            let next = current
                .join(location)
                .map_err(|error| format!("invalid redirect target '{location}': {error}"))?;
            hops += 1;
            current = next;
            continue;
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = read_body_capped(response, max_bytes).await?;

        return Ok(HttpResponse {
            final_url: current,
            status: status.as_u16(),
            content_type,
            body,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_http_schemes_and_credentials() {
        assert!(parse_url("file:///etc/passwd").is_err());
        assert!(parse_url("ftp://example.com/x").is_err());
        assert!(parse_url("https://user:pass@example.com/").is_err());
        assert!(parse_url("https://example.com/ok").is_ok());
    }

    #[test]
    fn private_and_reserved_addresses_are_not_public() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.0.1",
            "240.0.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(
                !is_public(blocked.parse().unwrap()),
                "{blocked} must be blocked"
            );
        }
        for allowed in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            assert!(
                is_public(allowed.parse().unwrap()),
                "{allowed} must be allowed"
            );
        }
    }

    fn response(content_type: Option<&str>, body: Vec<u8>) -> HttpResponse {
        HttpResponse {
            final_url: Url::parse("https://example.com/").unwrap(),
            status: 200,
            content_type: content_type.map(str::to_string),
            body,
        }
    }

    #[test]
    fn decodes_the_charset_declared_by_the_header() {
        // "日本語" in Shift_JIS.
        let body = vec![0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea];

        let declared = response(Some("text/html; charset=Shift_JIS"), body.clone());
        let undeclared = response(Some("text/html"), body);

        assert_eq!(declared.decoded_text(), "日本語");
        assert_ne!(
            undeclared.decoded_text(),
            "日本語",
            "no charset means UTF-8"
        );
    }

    #[test]
    fn falls_back_to_the_meta_charset_when_the_header_is_silent() {
        let mut body = b"<html><head><meta charset=\"shift_jis\"></head><body>".to_vec();
        body.extend_from_slice(&[0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea]);

        let text = response(Some("text/html"), body).decoded_text();

        assert!(text.ends_with("日本語"), "got: {text}");
    }

    #[test]
    fn utf8_is_the_fallback_for_unknown_and_missing_labels() {
        for content_type in [None, Some("text/plain"), Some("text/plain; charset=bogus")] {
            let text = response(content_type, "café".as_bytes().to_vec()).decoded_text();

            assert_eq!(text, "café", "content-type: {content_type:?}");
        }
    }

    #[test]
    fn a_charset_word_before_the_declaration_does_not_hide_it() {
        let mut body = b"<html><head><script>var charset;</script>\
                         <meta charset=\"shift_jis\"></head><body>"
            .to_vec();
        body.extend_from_slice(&[0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea]);

        let text = response(Some("text/html"), body).decoded_text();

        assert!(text.ends_with("日本語"), "got: {text}");
    }

    #[test]
    fn a_meta_declaring_utf16_is_read_as_utf8() {
        let body = "<meta charset=\"utf-16\"><p>café</p>".as_bytes().to_vec();

        let text = response(Some("text/html"), body).decoded_text();

        assert!(text.contains("café"), "got: {text}");
    }

    #[test]
    fn a_byte_order_mark_outranks_the_declared_charset() {
        let mut body = vec![0xEF, 0xBB, 0xBF];
        body.extend_from_slice("café".as_bytes());

        let text = response(Some("text/plain; charset=iso-8859-1"), body).decoded_text();

        assert_eq!(text, "café");
    }

    #[test]
    fn utf16_text_is_not_mistaken_for_binary() {
        let mut with_bom = vec![0xFF, 0xFE];
        with_bom.extend("hello".encode_utf16().flat_map(u16::to_le_bytes));
        let labelled: Vec<u8> = "hello".encode_utf16().flat_map(u16::to_be_bytes).collect();

        let bom = response(Some("text/plain"), with_bom);
        let label = response(Some("text/plain; charset=utf-16be"), labelled);

        assert!(!bom.looks_binary());
        assert_eq!(bom.decoded_text(), "hello");
        assert!(!label.looks_binary());
        assert_eq!(label.decoded_text(), "hello");
    }

    #[test]
    fn a_nul_byte_marks_a_body_as_binary() {
        assert!(response(None, vec![0x89, b'P', 0x00, b'N']).looks_binary());
        assert!(!response(None, b"plain text".to_vec()).looks_binary());
        assert!(!response(None, Vec::new()).looks_binary());
    }

    #[tokio::test]
    async fn loopback_hosts_are_refused() {
        let url = Url::parse("http://127.0.0.1:9/").unwrap();
        let error = resolve_public_addrs(&url).await.unwrap_err();

        assert!(error.contains("non-public address"), "got: {error}");
    }
}
