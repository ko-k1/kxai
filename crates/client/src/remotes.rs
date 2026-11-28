//! Remote daemons a client names with `--daemon` (ADR-0016 Decision 3):
//! `~/.koteli/remotes.json`, readable by the user only.
//!
//! WHY a store of its own: discovery finds only daemons on this machine and
//! looks tokens up by port, so two remotes on one port would share a token.
//! A remote is named, and carries its own client token.

use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use koteli_protocol::{CLIENT_TOKEN_PREFIX, ClientToken, DaemonEndpoint};
use serde::{Deserialize, Serialize};

/// The schema this build writes and reads.
const SCHEMA_VERSION: u32 = 1;
/// The longest remote name.
const MAX_NAME_CHARS: usize = 64;

/// Why a remote could not be stored or used.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    /// The caller gave something this store does not accept.
    #[error("{0}")]
    Invalid(String),
    /// No remote has that name.
    #[error("no remote daemon named `{0}`; add it with `koteli-cli remote add`")]
    NotFound(String),
    /// A remote with that name exists.
    #[error("a remote daemon named `{0}` exists; remove it first")]
    NameTaken(String),
    /// The file could not be read or written.
    #[error("remote daemons are unavailable: {0}")]
    Unavailable(String),
}

/// A stored remote as it is listed; never its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteSummary {
    pub name: String,
    /// `host:port`.
    pub address: String,
    /// The pinned TLS certificate fingerprint; absent for a loopback forward.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredRemotes {
    schema_version: u32,
    remotes: Vec<StoredRemote>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredRemote {
    name: String,
    address: String,
    token: String,
    /// The daemon's TLS certificate fingerprint; absent for a loopback
    /// forward. Optional, so files written before it still read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
}

impl std::fmt::Debug for StoredRemote {
    // WHY by hand: a derived `Debug` would print the token into logs.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoredRemote")
            .field("name", &self.name)
            .field("address", &self.address)
            .field("token", &"<redacted>")
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

/// The user's remotes, kept at a path (`~/.koteli/remotes.json` by default).
#[derive(Debug, Clone)]
pub struct Remotes {
    path: Option<PathBuf>,
}

impl Remotes {
    /// The user's `~/.koteli/remotes.json`.
    pub fn user() -> Self {
        Self::at(koteli_shared::config_dir::remotes())
    }

    /// Remotes kept at `path`; `None` (no home directory) has none.
    pub fn at(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    /// Store `token` for the daemon at `address` under `name`; with
    /// `fingerprint` (`sha256:<hex>`), connections use TLS and accept only
    /// that certificate.
    ///
    /// WHY loopback only without a fingerprint: a client token must never
    /// cross the network in clear; through `ssh -L` or another local forward
    /// the tunnel encrypts it, and otherwise the daemon's TLS listener does
    /// (ADR-0016 Decision 4).
    pub fn add(
        &self,
        name: &str,
        address: &str,
        token: &str,
        fingerprint: Option<&str>,
    ) -> Result<RemoteSummary, RemoteError> {
        validate_name(name)?;
        let (host, port) = parse_address(address)?;
        let fingerprint = fingerprint.map(validate_fingerprint).transpose()?;
        if fingerprint.is_none() && !is_loopback(&host) {
            return Err(RemoteError::Invalid(format!(
                "`{host}` is not a loopback address: give the daemon's TLS fingerprint \
                 (`--fingerprint sha256:…`, printed by `koteli-cli pair` when it has \
                 `[remote] listen`), or reach it through `ssh -L \
                 <port>:127.0.0.1:<daemon-port> <host>` and add 127.0.0.1:<port>"
            )));
        }
        let token = token.trim();
        if !token.starts_with(CLIENT_TOKEN_PREFIX) || token.len() <= CLIENT_TOKEN_PREFIX.len() {
            return Err(RemoteError::Invalid(format!(
                "a client token starts with `{CLIENT_TOKEN_PREFIX}`; issue one with \
                 `koteli-cli pair --name <name>` on the daemon's machine"
            )));
        }
        let path = self.path()?;
        let mut stored = load(&path)?;
        if stored.remotes.iter().any(|remote| remote.name == name) {
            return Err(RemoteError::NameTaken(name.to_owned()));
        }
        let remote = StoredRemote {
            name: name.to_owned(),
            address: authority(&host, port),
            token: token.to_owned(),
            fingerprint,
        };
        let summary = summary(&remote);
        stored.remotes.push(remote);
        save(&path, &stored)?;
        Ok(summary)
    }

    /// Every stored remote, by name.
    pub fn list(&self) -> Result<Vec<RemoteSummary>, RemoteError> {
        let Ok(path) = self.path() else {
            return Ok(Vec::new());
        };
        let mut remotes: Vec<_> = load(&path)?.remotes.iter().map(summary).collect();
        remotes.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(remotes)
    }

    /// Forget the remote `name`.
    pub fn remove(&self, name: &str) -> Result<RemoteSummary, RemoteError> {
        let path = self.path()?;
        let mut stored = load(&path)?;
        let Some(index) = stored.remotes.iter().position(|remote| remote.name == name) else {
            return Err(RemoteError::NotFound(name.to_owned()));
        };
        let removed = stored.remotes.remove(index);
        save(&path, &stored)?;
        Ok(summary(&removed))
    }

    /// The endpoint to connect to for `name`, carrying its client token.
    pub fn endpoint(&self, name: &str) -> Result<DaemonEndpoint, RemoteError> {
        let path = self.path()?;
        let stored = load(&path)?;
        let remote = stored
            .remotes
            .iter()
            .find(|remote| remote.name == name)
            .ok_or_else(|| RemoteError::NotFound(name.to_owned()))?;
        let (host, port) = parse_address(&remote.address)?;
        let mut endpoint = DaemonEndpoint::new(host, port);
        endpoint.auth_token = Some(ClientToken::new(remote.token.clone()));
        endpoint.tls_fingerprint = remote.fingerprint.clone();
        Ok(endpoint)
    }

    fn path(&self) -> Result<PathBuf, RemoteError> {
        self.path
            .clone()
            .ok_or_else(|| RemoteError::Unavailable("no home directory".into()))
    }
}

fn summary(remote: &StoredRemote) -> RemoteSummary {
    RemoteSummary {
        name: remote.name.clone(),
        address: remote.address.clone(),
        fingerprint: remote.fingerprint.clone(),
    }
}

fn validate_name(name: &str) -> Result<(), RemoteError> {
    let valid_chars = name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character));
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || !valid_chars {
        return Err(RemoteError::Invalid(format!(
            "a remote's name is 1 to {MAX_NAME_CHARS} of A-Z a-z 0-9 . _ -"
        )));
    }
    Ok(())
}

/// `sha256:` and 64 hex digits, lower-cased.
pub fn validate_fingerprint(fingerprint: &str) -> Result<String, RemoteError> {
    let fingerprint = fingerprint.trim().to_ascii_lowercase();
    let valid = fingerprint
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.chars().all(|digit| digit.is_ascii_hexdigit()));
    if !valid {
        return Err(RemoteError::Invalid(format!(
            "`{fingerprint}` is not a fingerprint such as `sha256:` and 64 hex digits, as \
             `koteli-cli pair` prints it"
        )));
    }
    Ok(fingerprint)
}

/// `host:port`, with an IPv6 host in brackets.
fn parse_address(address: &str) -> Result<(String, u16), RemoteError> {
    let invalid = || {
        RemoteError::Invalid(format!(
            "`{address}` is not host:port (for example 127.0.0.1:42137)"
        ))
    };
    let (host, port) = address.rsplit_once(':').ok_or_else(invalid)?;
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    let port: u16 = port.parse().map_err(|_| invalid())?;
    if host.is_empty() || port == 0 || host.contains(char::is_whitespace) {
        return Err(invalid());
    }
    Ok((host.to_owned(), port))
}

fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Whether `host` is `localhost` or a loopback address, where a client
/// token may travel without TLS (ADR-0016 Decision 4).
pub fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn load(path: &Path) -> Result<StoredRemotes, RemoteError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StoredRemotes {
                schema_version: SCHEMA_VERSION,
                remotes: Vec::new(),
            });
        }
        Err(error) => {
            return Err(RemoteError::Unavailable(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    let stored: StoredRemotes = serde_json::from_slice(&bytes).map_err(|error| {
        RemoteError::Unavailable(format!("{} is not valid: {error}", path.display()))
    })?;
    // WHY refuse a newer schema: rewriting it would drop what this build
    // does not know.
    if stored.schema_version != SCHEMA_VERSION {
        return Err(RemoteError::Unavailable(format!(
            "{} has schema version {}; this client reads {SCHEMA_VERSION}",
            path.display(),
            stored.schema_version
        )));
    }
    Ok(stored)
}

/// Replace the file in one step, readable by the user only.
fn save(path: &Path, stored: &StoredRemotes) -> Result<(), RemoteError> {
    let unavailable = |what: &str, error: std::io::Error| {
        RemoteError::Unavailable(format!("cannot {what} {}: {error}", path.display()))
    };
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|error| unavailable("create the directory of", error))?;
    let bytes = serde_json::to_vec_pretty(stored)
        .map_err(|error| RemoteError::Unavailable(format!("cannot encode remotes: {error}")))?;
    let temporary = parent.join(format!(".remotes.json.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // WHY 0600 at creation: the file holds client tokens, and a mode set
    // after writing would leave a moment in which others could read it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    result.map_err(|error| {
        // WHY best effort: the write already failed; a leftover temporary
        // holds the same tokens and the same mode, and is replaced next time.
        let _ = std::fs::remove_file(&temporary);
        unavailable("write", error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "kt1_0123456789abcdef_secret";

    fn store() -> (tempfile::TempDir, Remotes) {
        let home = tempfile::tempdir().unwrap();
        let remotes = Remotes::at(Some(home.path().join("remotes.json")));
        (home, remotes)
    }

    #[test]
    fn a_stored_remote_gives_its_endpoint_with_its_token() {
        let (_home, remotes) = store();
        remotes.add("home", "127.0.0.1:43137", TOKEN, None).unwrap();
        remotes.add("v6", "[::1]:43138", TOKEN, None).unwrap();

        let endpoint = remotes.endpoint("home").unwrap();
        assert_eq!(
            (endpoint.host.as_str(), endpoint.port),
            ("127.0.0.1", 43137)
        );
        assert_eq!(endpoint.auth_token, Some(ClientToken::new(TOKEN)));
        assert_eq!(remotes.endpoint("v6").unwrap().authority(), "[::1]:43138");
        assert_eq!(
            remotes.list().unwrap(),
            [
                RemoteSummary {
                    name: "home".into(),
                    address: "127.0.0.1:43137".into(),
                    fingerprint: None,
                },
                RemoteSummary {
                    name: "v6".into(),
                    address: "[::1]:43138".into(),
                    fingerprint: None,
                },
            ]
        );
        assert!(matches!(
            remotes.endpoint("away"),
            Err(RemoteError::NotFound(_))
        ));
    }

    #[test]
    fn a_remote_with_a_fingerprint_may_be_anywhere_and_uses_tls() {
        let (_home, remotes) = store();
        let pinned = format!("SHA256:{}", "AB".repeat(32));

        let added = remotes
            .add("away", "192.168.1.5:42139", TOKEN, Some(&pinned))
            .unwrap();

        let expected = format!("sha256:{}", "ab".repeat(32));
        assert_eq!(added.fingerprint.as_deref(), Some(expected.as_str()));
        let endpoint = remotes.endpoint("away").unwrap();
        assert_eq!(endpoint.host, "192.168.1.5");
        assert_eq!(endpoint.tls_fingerprint.as_deref(), Some(expected.as_str()));
        assert_eq!(
            remotes.endpoint("away").unwrap().auth_token,
            Some(ClientToken::new(TOKEN))
        );
        for bad in [
            "ab",
            "sha256:xyz",
            "sha1:abc",
            &format!("sha256:{}", "a".repeat(63)),
        ] {
            assert!(
                matches!(
                    remotes.add("bad", "192.168.1.5:1", TOKEN, Some(bad)),
                    Err(RemoteError::Invalid(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_file_without_fingerprints_still_reads() {
        let (home, remotes) = store();
        std::fs::write(
            home.path().join("remotes.json"),
            r#"{"schema_version":1,"remotes":[{"name":"home","address":"127.0.0.1:1","token":"kt1_a_b"}]}"#,
        )
        .unwrap();
        let endpoint = remotes.endpoint("home").unwrap();
        assert_eq!(endpoint.tls_fingerprint, None);
    }

    #[test]
    fn a_remote_off_loopback_is_refused_until_tls() {
        let (_home, remotes) = store();
        for address in [
            "192.168.1.5:42137",
            "example.com:42137",
            "[2001:db8::1]:42137",
        ] {
            let error = remotes.add("away", address, TOKEN, None).unwrap_err();
            assert!(
                error.to_string().contains("--fingerprint"),
                "{address}: {error}"
            );
        }
        remotes
            .add("local", "localhost:42137", TOKEN, None)
            .unwrap();
    }

    #[test]
    fn names_addresses_and_tokens_are_checked() {
        let (_home, remotes) = store();
        for (name, address, token) in [
            ("", "127.0.0.1:1", TOKEN),
            ("a b", "127.0.0.1:1", TOKEN),
            ("ok", "127.0.0.1", TOKEN),
            ("ok", "127.0.0.1:0", TOKEN),
            ("ok", "127.0.0.1:70000", TOKEN),
            ("ok", ":42137", TOKEN),
            ("ok", "127.0.0.1:1", "not-a-client-token"),
            ("ok", "127.0.0.1:1", "kt1_"),
        ] {
            assert!(
                matches!(
                    remotes.add(name, address, token, None),
                    Err(RemoteError::Invalid(_))
                ),
                "{name:?} {address:?} {token:?}"
            );
        }
        remotes.add("home", "127.0.0.1:1", TOKEN, None).unwrap();
        assert!(matches!(
            remotes.add("home", "127.0.0.1:2", TOKEN, None),
            Err(RemoteError::NameTaken(_))
        ));
    }

    #[test]
    fn removing_forgets_the_remote() {
        let (_home, remotes) = store();
        remotes.add("home", "127.0.0.1:1", TOKEN, None).unwrap();

        assert_eq!(remotes.remove("home").unwrap().name, "home");
        assert!(remotes.list().unwrap().is_empty());
        assert!(matches!(
            remotes.remove("home"),
            Err(RemoteError::NotFound(_))
        ));
    }

    #[test]
    fn the_file_is_private_and_versioned() {
        let (home, remotes) = store();
        remotes.add("home", "127.0.0.1:1", TOKEN, None).unwrap();
        let path = home.path().join("remotes.json");

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"schema_version\": 1"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        let listed = format!("{:?}", remotes.list().unwrap());
        assert!(!listed.contains("secret"), "{listed}");
    }

    #[test]
    fn a_newer_file_is_refused_and_never_rewritten() {
        let (home, remotes) = store();
        let path = home.path().join("remotes.json");
        let newer = r#"{"schema_version":2,"remotes":[]}"#;
        std::fs::write(&path, newer).unwrap();

        assert!(matches!(
            remotes.add("home", "127.0.0.1:1", TOKEN, None),
            Err(RemoteError::Unavailable(_))
        ));
        assert!(matches!(
            remotes.endpoint("home"),
            Err(RemoteError::Unavailable(_))
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }
}
