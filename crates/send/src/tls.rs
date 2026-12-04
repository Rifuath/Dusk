//! Our HTTPS identity: a self-signed certificate made once and kept in
//! `~/.local/share/dusk/localsend/`. Its SHA-256 is the "fingerprint" other devices know us by.

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Ident {
    pub server: Arc<rustls::ServerConfig>,
    pub fingerprint: String,
}

fn dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/share"));
    base.join("dusk/localsend")
}

/// The certificate and key as PEM, made the first time.
fn pems() -> Res<(String, String)> {
    let d = dir();
    let (cp, kp) = (d.join("cert.pem"), d.join("key.pem"));
    if let (Ok(c), Ok(k)) = (std::fs::read_to_string(&cp), std::fs::read_to_string(&kp)) {
        return Ok((c, k));
    }
    let ck = rcgen::generate_simple_self_signed(vec!["localsend".into()])?;
    let (c, k) = (ck.cert.pem(), ck.key_pair.serialize_pem());
    std::fs::create_dir_all(&d)?;
    std::fs::write(&cp, &c)?;
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&kp)?;
        f.write_all(k.as_bytes())?;
    }
    Ok((c, k))
}

pub fn fingerprint_of(der: &[u8]) -> String {
    Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect()
}

/// Just the fingerprint (for announcing from the send popup).
/// Our certificate and key files (made the first time). Newer LocalSend apps want the
/// sender to show its certificate (mutual TLS) and check it matches the fingerprint it gave.
pub fn files() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    pems().ok()?;
    Some((dir().join("cert.pem"), dir().join("key.pem")))
}

pub fn fingerprint() -> String {
    pems().ok().and_then(|(c, _)| rustls_pemfile::certs(&mut c.as_bytes()).next()?.ok()).map(|d| fingerprint_of(&d)).unwrap_or_else(|| crate::proto::random_hex(32).to_uppercase())
}

// ring (not aws-lc) keeps the build free of cmake; plain TLS 1.2/1.3 is all LocalSend needs
#[allow(deprecated)]
pub fn load() -> Res<Ident> {
    let (c, k) = pems()?;
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut c.as_bytes()).collect::<Result<_, _>>()?;
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut k.as_bytes())?.ok_or("no private key")?;
    let fingerprint = fingerprint_of(certs.first().ok_or("no certificate")?);
    let server = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok(Ident { server: Arc::new(server), fingerprint })
}
