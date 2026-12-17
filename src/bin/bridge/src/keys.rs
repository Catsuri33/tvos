//! The Ed25519 keys the box and each computer are known by, and their
//! fingerprints.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::sign::{CertifiedKey, SigningKey};

/// A key pair: the private key (PKCS#8) and the public key as TLS sends it
/// (a SubjectPublicKeyInfo, RFC 7250).
pub struct Identity {
    signing: Arc<dyn SigningKey>,
    spki: Vec<u8>,
}

impl Identity {
    /// A new key pair.
    pub fn generate() -> Result<(Self, Vec<u8>), String> {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "can't make a key".to_string())?;
        let pkcs8 = pkcs8.as_ref().to_vec();
        Ok((Self::from_pkcs8(&pkcs8)?, pkcs8))
    }

    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, String> {
        let der = PrivatePkcs8KeyDer::from(pkcs8.to_vec());
        let signing = rustls::crypto::ring::sign::any_eddsa_type(&der)
            .map_err(|e| format!("not an Ed25519 key: {e}"))?;
        let spki = signing
            .public_key()
            .ok_or("no public key")?
            .as_ref()
            .to_vec();
        Ok(Self { signing, spki })
    }

    /// The key in `path`, made there (readable by its owner only) the
    /// first time.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(pkcs8) => Self::from_pkcs8(&pkcs8).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let (id, pkcs8) = Self::generate()?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                }
                let tmp = path.with_extension("new");
                let write = || -> std::io::Result<()> {
                    let mut f = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&tmp)?;
                    f.write_all(&pkcs8)?;
                    f.sync_all()?;
                    std::fs::rename(&tmp, path)
                };
                write().map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(id)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn spki(&self) -> &[u8] {
        &self.spki
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.spki)
    }

    /// What rustls presents: the raw public key in place of a certificate.
    pub fn certified(&self) -> Arc<CertifiedKey> {
        Arc::new(CertifiedKey::new(
            vec![self.spki.clone().into()],
            self.signing.clone(),
        ))
    }
}

/// A public key's fingerprint: SHA-256 of its SubjectPublicKeyInfo, in
/// lower-case hex. What is remembered.
pub fn fingerprint(spki: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, spki)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What people compare, on the TV and on the computer: the first 64 bits,
/// "3F2A 91C0 77B1 0E5D". Enough to tell two keys apart by eye; what is
/// remembered is the whole fingerprint.
pub fn short(fingerprint: &str) -> String {
    fingerprint
        .get(..16)
        .unwrap_or(fingerprint)
        .to_uppercase()
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_kept_and_read_back() {
        let dir = std::env::temp_dir().join(format!("matte-bridge-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("sub/key");
        let a = Identity::load_or_create(&path).unwrap();
        let b = Identity::load_or_create(&path).unwrap();
        assert_eq!(a.spki(), b.spki());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let (c, _) = Identity::generate().unwrap();
        assert_ne!(a.fingerprint(), c.fingerprint());
        std::fs::write(&path, b"nonsense").unwrap();
        assert!(Identity::load_or_create(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_fingerprints() {
        let fp = fingerprint(b"x");
        assert_eq!(fp.len(), 64);
        let s = short(&fp);
        assert_eq!(s.len(), 19);
        assert_eq!(s.split(' ').count(), 4);
        assert_eq!(s.replace(' ', ""), fp[..16].to_uppercase());
    }
}
