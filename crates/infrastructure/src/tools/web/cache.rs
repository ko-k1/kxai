//! On-disk cache for fetched responses, kept in a directory the caller owns.
//!
//! The cache never picks its own location: the daemon points it at its project
//! store (see [`daemon_cache_dir`]), and a client points it at its own session
//! store, so reading a page can never conjure a `.koteli` directory the daemon
//! has not created. What is cached is the *response* — body, content type,
//! final URL — not a rendering of it, so re-reading the same page at a
//! different `format` or `offset` costs nothing and always pages over
//! identical content.
//!
//! The cache is best-effort throughout: a missing directory, an unreadable
//! entry, or a failed write degrades to a live fetch rather than an error.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::net::HttpResponse;

/// Directory under the daemon's project store that holds the entries.
const DAEMON_CACHE_DIR: &str = ".koteli/store/web-cache";
/// How long an entry stays fresh unless the operator says otherwise.
const DEFAULT_TTL: Duration = Duration::from_secs(15 * 60);
/// `0` disables the cache; any other value overrides the TTL, in seconds.
const TTL_ENV: &str = "KOTELI_WEB_CACHE_TTL_SECS";
/// Bodies above this size are served live rather than stored.
const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;
/// Extension prefix of a write in progress.
const TEMP_PREFIX: &str = "tmp";

/// What is written next to each cached body.
#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    url: String,
    final_url: String,
    status: u16,
    content_type: Option<String>,
    fetched_at: u64,
}

/// A response served from the cache, with the age it was stored at.
pub(crate) struct Cached {
    pub(crate) response: HttpResponse,
    pub(crate) age: Duration,
}

#[derive(Clone)]
pub(crate) struct FetchCache {
    dir: PathBuf,
    ttl: Duration,
}

impl FetchCache {
    /// Open the cache in `dir`, or `None` when it is disabled.
    ///
    /// `dir` is the cache directory itself, created on the first store.
    pub(crate) fn open(dir: &Path) -> Option<Self> {
        let ttl = configured_ttl()?;
        Some(Self {
            dir: dir.to_path_buf(),
            ttl,
        })
    }

    /// Return the stored response for `url` if it is still fresh.
    pub(crate) fn get(&self, url: &Url) -> Option<Cached> {
        let key = key_for(url);
        let entry: Entry =
            serde_json::from_slice(&std::fs::read(self.meta_path(&key)).ok()?).ok()?;
        // A hash collision would serve the wrong page; the URL is stored so it
        // can be checked rather than assumed.
        if entry.url != url.as_str() {
            return None;
        }

        // `>=`, so a zero TTL means nothing is ever fresh.
        let age = age_of(entry.fetched_at)?;
        if age >= self.ttl {
            self.remove(&key);
            return None;
        }
        let body = std::fs::read(self.body_path(&key)).ok()?;

        Some(Cached {
            response: HttpResponse {
                final_url: Url::parse(&entry.final_url).ok()?,
                status: entry.status,
                content_type: entry.content_type,
                body,
            },
            age,
        })
    }

    /// Whether `response` is one the cache would store: a success, within the
    /// size limit. Callers use it to avoid preparing a store that would be
    /// refused.
    pub(crate) fn accepts(response: &HttpResponse) -> bool {
        response.status < 400 && response.body.len() <= MAX_CACHED_BYTES
    }

    /// Store a response against the URL that was requested.
    ///
    /// Only successful responses are stored: caching a 500 would turn one bad
    /// minute on the origin into fifteen minutes of the same error, with no way
    /// to retry.
    pub(crate) fn put(&self, url: &Url, response: &HttpResponse) {
        if !Self::accepts(response) || std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let entry = Entry {
            url: url.as_str().to_string(),
            final_url: response.final_url.as_str().to_string(),
            status: response.status,
            content_type: response.content_type.clone(),
            fetched_at: now(),
        };
        let Ok(meta) = serde_json::to_vec(&entry) else {
            return;
        };

        // Both files are written aside and renamed into place, so a reader can
        // never see a half-written body. Body first: a body without metadata is
        // ignored, metadata without a body would miss on every read.
        let key = key_for(url);
        if write_atomically(&self.body_path(&key), &response.body).is_ok()
            && write_atomically(&self.meta_path(&key), &meta).is_err()
        {
            self.remove(&key);
        }
        self.prune_expired();
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    fn body_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.body"))
    }

    fn remove(&self, key: &str) {
        let _ = std::fs::remove_file(self.meta_path(key));
        let _ = std::fs::remove_file(self.body_path(key));
    }

    /// Drop entries past their TTL so the directory cannot grow without bound,
    /// along with any temporary file a killed process left behind.
    fn prune_expired(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or_default();

            if extension.starts_with(TEMP_PREFIX) {
                if self.is_stale(&path) {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if extension != "json" {
                continue;
            }

            let expired = std::fs::read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice::<Entry>(&raw).ok())
                .is_none_or(|entry| age_of(entry.fetched_at).is_none_or(|age| age >= self.ttl));
            if let Some(key) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|_| expired)
            {
                self.remove(key);
            }
        }
    }

    /// Whether a file has sat untouched for longer than the TTL. Used only for
    /// abandoned temporary files, so that a write in flight is never deleted.
    fn is_stale(&self, path: &Path) -> bool {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= self.ttl)
    }
}

/// The web cache directory inside the daemon's project store.
///
/// Only a process that owns `<project_root>/.koteli` — the daemon, or a CLI that
/// booted one — may use this; every other caller keeps its cache in its own
/// state directory rather than creating a project `.koteli`.
pub fn daemon_cache_dir(project_root: &Path) -> PathBuf {
    project_root.join(DAEMON_CACHE_DIR)
}

/// Write `contents` to a sibling temporary file, then rename it over `path`.
///
/// `rename` replaces the destination on both Unix and Windows, so a concurrent
/// reader sees either the previous file or the complete new one. The temporary
/// name is unique per call, so two writers — or the body and metadata of one
/// entry — never share it.
fn write_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let temporary = path.with_extension(format!(
        "{TEMP_PREFIX}{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&temporary, contents)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Resolve the configured TTL, or `None` when the cache is switched off.
fn configured_ttl() -> Option<Duration> {
    match std::env::var(TTL_ENV) {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(0) => None,
            Ok(seconds) => Some(Duration::from_secs(seconds)),
            // An unparseable value is operator error, not a reason to skip the cache.
            Err(_) => Some(DEFAULT_TTL),
        },
        Err(_) => Some(DEFAULT_TTL),
    }
}

/// Filename-safe key for a URL. Hashing keeps query strings and long paths from
/// producing unusable names.
fn key_for(url: &Url) -> String {
    blake3::hash(url.as_str().as_bytes()).to_hex()[..32].to_string()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Age of an entry, or `None` if it is stamped in the future — a clock change,
/// which makes the entry untrustworthy.
fn age_of(fetched_at: u64) -> Option<Duration> {
    now().checked_sub(fetched_at).map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(body: &str) -> HttpResponse {
        HttpResponse {
            final_url: Url::parse("https://example.com/page").unwrap(),
            status: 200,
            content_type: Some("text/html".to_string()),
            body: body.as_bytes().to_vec(),
        }
    }

    fn url() -> Url {
        Url::parse("https://example.com/page").unwrap()
    }

    fn cache(dir: &Path, ttl: Duration) -> FetchCache {
        FetchCache {
            dir: daemon_cache_dir(dir),
            ttl,
        }
    }

    #[test]
    fn entries_land_in_the_directory_the_caller_chose() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sessions").join("web-cache");
        let cache = FetchCache::open(&dir).expect("cache enabled by default");

        cache.put(&url(), &response("hello"));

        assert!(dir.is_dir(), "entries belong in the directory given");
        // WHY: a client passes its own store; inventing a project path here is
        // what used to create a `.koteli` the daemon never asked for.
        assert!(!root.path().join(".koteli").exists());
    }

    #[test]
    fn stores_and_serves_a_response() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        cache.put(&url(), &response("hello"));
        let hit = cache.get(&url()).expect("entry should be fresh");

        assert_eq!(hit.response.body, b"hello");
        assert_eq!(hit.response.content_type.as_deref(), Some("text/html"));
        assert_eq!(hit.response.final_url.as_str(), "https://example.com/page");
    }

    #[test]
    fn misses_on_an_unseen_url() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        cache.put(&url(), &response("hello"));

        assert!(
            cache
                .get(&Url::parse("https://example.com/other").unwrap())
                .is_none()
        );
    }

    #[test]
    fn expired_entries_are_dropped_rather_than_served() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), Duration::ZERO);

        cache.put(&url(), &response("stale"));

        assert!(cache.get(&url()).is_none());
        assert!(
            !cache.body_path(&key_for(&url())).exists(),
            "expired body should be removed"
        );
    }

    #[test]
    fn a_key_collision_cannot_serve_the_wrong_page() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);
        cache.put(&url(), &response("hello"));

        // Rewrite the entry so its recorded URL no longer matches the key.
        let key = key_for(&url());
        let mut entry: Entry =
            serde_json::from_slice(&std::fs::read(cache.meta_path(&key)).unwrap()).unwrap();
        entry.url = "https://elsewhere.test/".to_string();
        std::fs::write(cache.meta_path(&key), serde_json::to_vec(&entry).unwrap()).unwrap();

        assert!(cache.get(&url()).is_none());
    }

    #[test]
    fn a_missing_body_is_a_miss_not_a_panic() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);
        cache.put(&url(), &response("hello"));
        std::fs::remove_file(cache.body_path(&key_for(&url()))).unwrap();

        assert!(cache.get(&url()).is_none());
    }

    #[test]
    fn error_responses_are_not_stored() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        let mut failure = response("upstream is down");
        failure.status = 503;
        cache.put(&url(), &failure);

        assert!(
            cache.get(&url()).is_none(),
            "a failure must not be replayed for the life of the entry"
        );
    }

    #[test]
    fn no_temporary_files_are_left_behind() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        cache.put(&url(), &response("hello"));

        let leftovers: Vec<_> = std::fs::read_dir(&cache.dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn an_abandoned_temporary_file_is_eventually_pruned() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), Duration::ZERO);
        std::fs::create_dir_all(&cache.dir).unwrap();
        let abandoned = cache.dir.join("deadbeef.tmp999-0");
        std::fs::write(&abandoned, b"half a body").unwrap();

        cache.put(&url(), &response("hello"));

        assert!(!abandoned.exists());
    }

    #[test]
    fn a_write_in_flight_is_not_pruned() {
        let root = tempfile::tempdir().unwrap();
        // A TTL far longer than this test takes: the temporary file is fresh.
        let cache = cache(root.path(), Duration::from_secs(3600));
        std::fs::create_dir_all(&cache.dir).unwrap();
        let in_flight = cache.dir.join("deadbeef.tmp999-0");
        std::fs::write(&in_flight, b"a body being written").unwrap();

        cache.put(&url(), &response("hello"));

        assert!(
            in_flight.exists(),
            "a fresh temporary file belongs to a live write"
        );
    }

    #[test]
    fn oversized_bodies_are_not_stored() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        let mut oversized = response("");
        oversized.body = vec![b'x'; MAX_CACHED_BYTES + 1];
        cache.put(&url(), &oversized);

        assert!(cache.get(&url()).is_none());
    }

    #[test]
    fn the_cache_lives_under_the_daemon_store() {
        let root = tempfile::tempdir().unwrap();
        let cache = cache(root.path(), DEFAULT_TTL);

        cache.put(&url(), &response("hello"));

        assert!(root.path().join(".koteli/store/web-cache").is_dir());
    }
}
