//! The TLS identity of the opt-in remote listener (ADR-0016 Decision 4): a
//! self-signed certificate created once, kept in
//! `~/.koteli/auth/remote-key.pem`, and pinned by clients through its
//! SHA-256 fingerprint.
//!
//! WHY self-signed and pinned: no certificate authority knows a user's
//! machine; the fingerprint travels with the client token the user already
//! copies, which gives SSH-like trust on first pairing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// The name the certificate is issued to. Clients pin the certificate, not
/// the name, so it only has to be a valid DNS name.
const CERTIFICATE_NAME: &str = "koteli-daemon";

/// The remote listener's certificate and key, ready to serve.
pub struct RemoteTlsIdentity {
    pub config: Arc<rustls::ServerConfig>,
    /// `sha256:<hex>` of the certificate, which `koteli-cli pair` prints.
    pub fingerprint: String,
}

impl std::fmt::Debug for RemoteTlsIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteTlsIdentity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// `~/.koteli/auth/remote-key.pem`, or `None` without a home directory.
pub fn identity_path() -> Option<PathBuf> {
    koteli_shared::config_dir::auth_dir().map(|dir| dir.join("remote-key.pem"))
}

/// Load the identity at `path`, creating it on first use.
///
/// WHY keep it: clients pinned this certificate when they paired; a new one
/// at every start would make every pairing fail after a restart.
pub fn load_or_create(path: &Path) -> Result<RemoteTlsIdentity> {
    let pem = match std::fs::read(path) {
        Ok(pem) => pem,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => create(path)?,
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    identity_from_pem(&pem).with_context(|| format!("invalid TLS identity in {}", path.display()))
}

/// The SHA-256 fingerprint of a DER certificate, `sha256:<lowercase hex>`.
pub fn fingerprint(certificate: &[u8]) -> String {
    let hash = sha256(certificate);
    format!(
        "sha256:{}",
        hash.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

/// SHA-256 through rustls' own provider, so no other hashing crate is needed.
fn sha256(data: &[u8]) -> Vec<u8> {
    match rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256 {
        rustls::SupportedCipherSuite::Tls13(suite) => {
            suite.common.hash_provider.hash(data).as_ref().to_vec()
        }
        // INVARIANT: the named suite is a TLS 1.3 suite.
        #[allow(unreachable_patterns)]
        _ => unreachable!("TLS13_AES_128_GCM_SHA256 is a TLS 1.3 suite"),
    }
}

fn create(path: &Path) -> Result<Vec<u8>> {
    let issued = rcgen::generate_simple_self_signed(vec![CERTIFICATE_NAME.to_owned()])
        .map_err(|error| anyhow!("failed to create a TLS certificate: {error}"))?;
    let pem = format!("{}{}", issued.cert.pem(), issued.key_pair.serialize_pem());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to restrict {}", parent.display()))?;
    }
    // WHY this writer: its temporary file is created 0600 on Unix, so the
    // private key is never readable by others, not even for a moment.
    crate::endpoint::file::atomic_replace(path, pem.as_bytes())?;
    Ok(pem.into_bytes())
}

fn identity_from_pem(pem: &[u8]) -> Result<RemoteTlsIdentity> {
    let certificate = CertificateDer::pem_slice_iter(pem)
        .next()
        .ok_or_else(|| anyhow!("no certificate"))?
        .map_err(|error| anyhow!("unreadable certificate: {error}"))?;
    let key = PrivateKeyDer::from_pem_slice(pem)
        .map_err(|error| anyhow!("unreadable private key: {error}"))?;
    let fingerprint = fingerprint(&certificate);
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    // WHY 1.3 only: every client is this project's own, so nothing needs
    // an older version.
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|error| anyhow!("TLS setup failed: {error}"))?
    .with_no_client_auth()
    .with_single_cert(vec![certificate], key)
    .map_err(|error| anyhow!("TLS certificate rejected: {error}"))?;
    Ok(RemoteTlsIdentity {
        config: Arc::new(config),
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_is_created_once_private_and_kept() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("auth").join("remote-key.pem");

        let first = load_or_create(&path).unwrap();
        let again = load_or_create(&path).unwrap();

        assert_eq!(first.fingerprint, again.fingerprint);
        assert!(first.fingerprint.starts_with("sha256:"));
        assert_eq!(first.fingerprint.len(), "sha256:".len() + 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
    }

    #[test]
    fn a_broken_identity_is_an_error_not_a_new_key() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("remote-key.pem");
        std::fs::write(&path, "not pem").unwrap();

        assert!(load_or_create(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not pem");
    }

    #[test]
    fn the_fingerprint_is_sha256() {
        // The SHA-256 of "abc", from FIPS 180-2.
        assert_eq!(
            fingerprint(b"abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
