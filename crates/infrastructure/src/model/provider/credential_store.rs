//! Connected providers: `~/.koteli/credentials.json`.
//!
//! `koteli-cli login` writes a provider's key or base URL here once, so a
//! model can be chosen later without putting a key in `koteli.toml` or an
//! environment variable. The file is owner-only (mode 0600 on Unix) and
//! replaced atomically; a key it holds is consulted after the provider's
//! environment variables, never before them.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use koteli_shared::config_dir;
use serde::{Deserialize, Serialize};

use super::credentials::resolve_api_key;

/// The store's file name inside a `.koteli` directory.
pub const CREDENTIALS_FILE: &str = "credentials.json";

/// The schema version this build reads and writes.
pub const CREDENTIALS_VERSION: u32 = 1;

/// Upper bound on the file size read, so a corrupt file cannot exhaust memory.
const MAX_CREDENTIALS_BYTES: u64 = 1024 * 1024;

/// Why the store could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum CredentialStoreError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not a valid credentials file: {message}")]
    Invalid { path: PathBuf, message: String },
    #[error("{path} has version {found}; this koteli reads version {CREDENTIALS_VERSION}")]
    UnsupportedVersion { path: PathBuf, found: u32 },
    #[error("the home directory is unknown, so ~/.koteli cannot be found")]
    NoHome,
}

/// One connected provider. Either field may be absent: a local server such as
/// LM Studio needs only a base URL, a hosted preset only a key.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProvider {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl std::fmt::Debug for StoredProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredProvider")
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("base_url", &self.base_url)
            .finish()
    }
}

/// The providers a user has connected, by provider name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialStore {
    pub version: u32,
    #[serde(default)]
    pub providers: BTreeMap<String, StoredProvider>,
}

impl Default for CredentialStore {
    fn default() -> Self {
        Self {
            version: CREDENTIALS_VERSION,
            providers: BTreeMap::new(),
        }
    }
}

impl CredentialStore {
    /// The store in `koteli_dir`; empty when the file does not exist.
    pub fn load_in(koteli_dir: &Path) -> Result<Self, CredentialStoreError> {
        let path = koteli_dir.join(CREDENTIALS_FILE);
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) => return Err(CredentialStoreError::Read { path, source }),
        };
        if metadata.len() > MAX_CREDENTIALS_BYTES {
            return Err(CredentialStoreError::Invalid {
                path,
                message: format!("larger than {MAX_CREDENTIALS_BYTES} bytes"),
            });
        }
        let contents =
            std::fs::read_to_string(&path).map_err(|source| CredentialStoreError::Read {
                path: path.clone(),
                source,
            })?;
        // WHY the version first: a newer file must be refused by name, not
        // misread as an empty or partial store and then overwritten.
        let version: VersionOnly =
            serde_json::from_str(&contents).map_err(|error| CredentialStoreError::Invalid {
                path: path.clone(),
                message: error.to_string(),
            })?;
        if version.version != CREDENTIALS_VERSION {
            return Err(CredentialStoreError::UnsupportedVersion {
                path,
                found: version.version,
            });
        }
        serde_json::from_str(&contents).map_err(|error| CredentialStoreError::Invalid {
            path,
            message: error.to_string(),
        })
    }

    /// The store in the user's `~/.koteli`.
    pub fn load_user() -> Result<Self, CredentialStoreError> {
        Self::load_in(&config_dir::home().ok_or(CredentialStoreError::NoHome)?)
    }

    /// Replace the file in `koteli_dir` with this store, owner-only.
    pub fn save_in(&self, koteli_dir: &Path) -> Result<(), CredentialStoreError> {
        let path = koteli_dir.join(CREDENTIALS_FILE);
        let write_error = |source| CredentialStoreError::Write {
            path: path.clone(),
            source,
        };
        std::fs::create_dir_all(koteli_dir).map_err(write_error)?;
        let mut contents = serde_json::to_vec_pretty(self)
            .map_err(|error| write_error(std::io::Error::other(error)))?;
        contents.push(b'\n');
        // INVARIANT: a NamedTempFile is created with mode 0600 on Unix, so the
        // key is never readable by others, not even between write and rename.
        let mut temporary = tempfile::NamedTempFile::new_in(koteli_dir).map_err(write_error)?;
        temporary.write_all(&contents).map_err(write_error)?;
        temporary.as_file().sync_all().map_err(write_error)?;
        temporary
            .persist(&path)
            .map_err(|error| write_error(error.error))?;
        Ok(())
    }

    /// Replace the store in the user's `~/.koteli`.
    pub fn save_user(&self) -> Result<(), CredentialStoreError> {
        self.save_in(&config_dir::home().ok_or(CredentialStoreError::NoHome)?)
    }

    /// Log in to `provider`, replacing what was stored for it. Blank values are
    /// dropped, so a stored key is never the empty string.
    pub fn login(&mut self, provider: &str, api_key: Option<&str>, base_url: Option<&str>) {
        let clean = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        self.providers.insert(
            provider.trim().to_owned(),
            StoredProvider {
                api_key: clean(api_key),
                base_url: clean(base_url),
            },
        );
    }

    /// Forget `provider`; `false` when it was not connected.
    pub fn logout(&mut self, provider: &str) -> bool {
        self.providers.remove(provider.trim()).is_some()
    }

    /// What is stored for `provider`, if it is connected.
    pub fn provider(&self, provider: &str) -> Option<&StoredProvider> {
        self.providers.get(provider)
    }

    /// The key `provider` runs with: `configured` (a literal or `$env:`
    /// reference), then the provider's environment variables, then the store.
    pub fn resolve_api_key(&self, provider: &str, configured: Option<String>) -> Option<String> {
        resolve_api_key(provider, configured).or_else(|| {
            self.provider(provider)
                .and_then(|stored| stored.api_key.clone())
        })
    }
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_provider_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = CredentialStore::default();
        store.login(
            " kilo ",
            Some(" sk-test "),
            Some("https://example.invalid/v1"),
        );
        store.login("lm-studio", None, Some("http://127.0.0.1:1234/v1"));
        store.save_in(dir.path()).unwrap();

        let loaded = CredentialStore::load_in(dir.path()).unwrap();
        assert_eq!(loaded, store);
        let kilo = loaded.provider("kilo").unwrap();
        assert_eq!(kilo.api_key.as_deref(), Some("sk-test"));
        assert_eq!(
            loaded.provider("lm-studio").unwrap().api_key,
            None,
            "a blank key is not stored"
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            CredentialStore::load_in(dir.path()).unwrap(),
            CredentialStore::default()
        );
    }

    #[test]
    fn logout_forgets_only_that_provider() {
        let mut store = CredentialStore::default();
        store.login("openai", Some("a"), None);
        store.login("groq", Some("b"), None);
        assert!(store.logout("openai"));
        assert!(!store.logout("openai"));
        assert!(store.provider("groq").is_some());
    }

    #[test]
    fn a_newer_or_corrupt_file_is_refused_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CREDENTIALS_FILE);
        std::fs::write(&path, r#"{"version":2,"providers":{}}"#).unwrap();
        assert!(matches!(
            CredentialStore::load_in(dir.path()),
            Err(CredentialStoreError::UnsupportedVersion { found: 2, .. })
        ));
        std::fs::write(&path, "not json").unwrap();
        assert!(matches!(
            CredentialStore::load_in(dir.path()),
            Err(CredentialStoreError::Invalid { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = CredentialStore::default();
        store.login("openai", Some("sk-test"), None);
        store.save_in(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path().join(CREDENTIALS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn debug_output_never_shows_a_key() {
        let mut store = CredentialStore::default();
        store.login("openai", Some("sk-very-secret"), None);
        assert!(!format!("{store:?}").contains("sk-very-secret"));
    }

    #[test]
    fn a_stored_key_is_used_only_when_nothing_else_names_one() {
        // A provider name no environment sets, so the env step is empty.
        let provider = "koteli-store-test-provider";
        let mut store = CredentialStore::default();
        store.login(provider, Some("stored"), None);
        assert_eq!(
            store.resolve_api_key(provider, None).as_deref(),
            Some("stored")
        );
        assert_eq!(
            store
                .resolve_api_key(provider, Some("configured".into()))
                .as_deref(),
            Some("configured")
        );
        assert_eq!(
            CredentialStore::default().resolve_api_key(provider, None),
            None
        );
    }
}
