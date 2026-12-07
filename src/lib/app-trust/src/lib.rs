//! cosign signatures of OCI-packaged apps, checked against the keys the app
//! repository lists for the app (decision 0036).
//!
//! Key-based cosign only, "simple signing": the signature artifact's layer
//! is a small JSON payload naming the signed manifest's digest, and its
//! annotation `dev.cosignproject.cosign/signature` is the base64 DER ECDSA
//! P-256 signature of that payload (SHA-256). Nothing is negotiated: a key
//! that isn't P-256, a layer of another type, a bundle: refused.

use base64::Engine;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use subtle::ConstantTimeEq;

pub mod repo;
#[cfg(any(test, feature = "signing"))]
pub mod sign;

pub const SIMPLE_SIGNING_MEDIA_TYPE: &str = "application/vnd.dev.cosign.simplesigning.v1+json";
pub const SIGNATURE_ANNOTATION: &str = "dev.cosignproject.cosign/signature";
/// The artifact type of a signature found as an OCI 1.1 referrer.
pub const SIGNATURE_ARTIFACT_TYPE: &str = "application/vnd.dev.cosign.artifact.sig.v1+json";
pub const SIGNATURE_TYPE: &str = "cosign container image signature";
/// What cosign 3 writes by default; recognised only to say it isn't
/// supported yet.
pub const BUNDLE_ARTIFACT_TYPE: &str = "application/vnd.dev.sigstore.bundle.v0.3+json";

/// Payloads and signature manifests are small; anything bigger is refused
/// before parsing.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
pub const MAX_SIGNATURE_MANIFEST_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The repository lists no usable key for this app.
    NoKey(String),
    BadKey(String),
    /// The signature artifact isn't cosign simple signing.
    Format(String),
    /// The signature doesn't verify with any of the app's keys.
    BadSignature,
    /// The signature is for another manifest.
    WrongManifest {
        signed: String,
        fetched: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NoKey(id) => write!(f, "the repository has no key for {id}"),
            Error::BadKey(e) => write!(f, "a key in the repository can't be read: {e}"),
            Error::Format(e) => write!(f, "the signature can't be read: {e}"),
            Error::BadSignature => write!(f, "the signature isn't made with the app's key"),
            Error::WrongManifest { signed, fetched } => {
                write!(f, "the signature is for {signed}, not for {fetched}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// One key of an app, as the repository lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoKey {
    pub id: String,
    pub pem: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revoked: bool,
}

/// A usable public key.
#[derive(Debug, Clone)]
pub struct PublicKey {
    pub id: String,
    key: VerifyingKey,
}

impl PublicKey {
    /// A `SubjectPublicKeyInfo` PEM of a P-256 key; any other algorithm or
    /// curve is refused by the decoder.
    pub fn from_pem(id: &str, pem: &str) -> Result<Self, Error> {
        let key = VerifyingKey::from_public_key_pem(pem.trim())
            .map_err(|e| Error::BadKey(format!("{id}: {e}")))?;
        Ok(Self {
            id: id.to_string(),
            key,
        })
    }
}

/// The keys of one app that may verify: those not revoked. An app with
/// none fails with `NoKey`, so a caller can't forget the check.
pub fn usable_keys(app_id: &str, keys: &[RepoKey]) -> Result<Vec<PublicKey>, Error> {
    let mut out = Vec::new();
    for k in keys.iter().filter(|k| !k.revoked) {
        out.push(PublicKey::from_pem(&k.id, &k.pem)?);
    }
    if out.is_empty() {
        return Err(Error::NoKey(app_id.to_string()));
    }
    Ok(out)
}

/// `sha256:<hex>` of bytes, the OCI digest form.
pub fn digest(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(71);
    s.push_str("sha256:");
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Compare two digests without leaking where they differ.
pub fn digest_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// A signature artifact as fetched: its OCI manifest and its layer (the
/// simple signing payload), both the exact bytes. Stored like this next to
/// an installed version (decision 0038), so it can be checked again
/// offline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureArtifact {
    pub manifest: String,
    pub payload: String,
}

#[derive(Deserialize)]
struct SigManifest {
    #[serde(rename = "mediaType", default)]
    _media_type: Option<String>,
    #[serde(rename = "artifactType", default)]
    artifact_type: Option<String>,
    layers: Vec<SigLayer>,
}

#[derive(Deserialize)]
struct SigLayer {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: u64,
    #[serde(default)]
    annotations: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Payload {
    critical: Critical,
}

#[derive(Deserialize)]
struct Critical {
    #[serde(rename = "type")]
    kind: String,
    image: Image,
    #[serde(default)]
    identity: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Image {
    #[serde(rename = "docker-manifest-digest")]
    digest: String,
}

/// What a good signature says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The key that verified it.
    pub key_id: String,
    /// The `docker-reference` signed, for information only.
    pub reference: Option<String>,
}

/// The simple signing layers of a signature manifest, as (digest, size):
/// the payloads to download. cosign's tag fallback keeps every signature
/// of an image as another layer of one manifest, so there can be several;
/// each is checked on its own by [`verify`].
pub fn payload_descriptors(sig_manifest: &[u8]) -> Result<Vec<(String, u64)>, Error> {
    Ok(signing_layers(sig_manifest)?
        .into_iter()
        .map(|l| (l.digest, l.size))
        .collect())
}

fn signing_layers(sig_manifest: &[u8]) -> Result<Vec<SigLayer>, Error> {
    if sig_manifest.len() > MAX_SIGNATURE_MANIFEST_BYTES {
        return Err(Error::Format("the signature manifest is too large".into()));
    }
    let m: SigManifest =
        serde_json::from_slice(sig_manifest).map_err(|e| Error::Format(e.to_string()))?;
    if m.artifact_type.as_deref() == Some(BUNDLE_ARTIFACT_TYPE) {
        return Err(Error::Format(
            "a Sigstore bundle; sign with --new-bundle-format=false (decision 0036)".into(),
        ));
    }
    let layers: Vec<SigLayer> = m
        .layers
        .into_iter()
        .filter(|l| l.media_type == SIMPLE_SIGNING_MEDIA_TYPE)
        .take(16)
        .collect();
    if layers.is_empty() {
        return Err(Error::Format("no simple signing layer".into()));
    }
    Ok(layers)
}

/// Check that `sig` signs exactly `manifest` (the app's OCI manifest bytes
/// as fetched) with one of `keys`, the repository's keys for the app.
pub fn verify(
    manifest: &[u8],
    sig: &SignatureArtifact,
    keys: &[PublicKey],
) -> Result<Verified, Error> {
    if keys.is_empty() {
        return Err(Error::NoKey(String::new()));
    }
    let payload = sig.payload.as_bytes();
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(Error::Format("the payload is too large".into()));
    }
    let payload_digest = digest(payload);
    let layer = signing_layers(sig.manifest.as_bytes())?
        .into_iter()
        .find(|l| digest_eq(&l.digest, &payload_digest))
        .ok_or_else(|| Error::Format("the payload isn't one of the layers".into()))?;
    if layer.size != payload.len() as u64 {
        return Err(Error::Format(
            "the payload isn't the size its layer says".into(),
        ));
    }
    let b64 = layer
        .annotations
        .get(SIGNATURE_ANNOTATION)
        .ok_or_else(|| Error::Format("no signature annotation".into()))?;
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| Error::Format(format!("signature: {e}")))?;
    let signature =
        Signature::from_der(&der).map_err(|e| Error::Format(format!("signature: {e}")))?;
    // Go's ECDSA (cosign) doesn't make low-S signatures; malleability
    // doesn't matter here, so accept either form.
    let signature = signature.normalize_s().unwrap_or(signature);
    let key = keys
        .iter()
        .find(|k| k.key.verify(payload, &signature).is_ok())
        .ok_or(Error::BadSignature)?;
    // Only a verified payload is read.
    let p: Payload = serde_json::from_slice(payload).map_err(|e| Error::Format(e.to_string()))?;
    if p.critical.kind != SIGNATURE_TYPE {
        return Err(Error::Format(format!(
            "unknown signature type {:?}",
            p.critical.kind
        )));
    }
    let fetched = digest(manifest);
    if !digest_eq(&p.critical.image.digest, &fetched) {
        return Err(Error::WrongManifest {
            signed: p.critical.image.digest,
            fetched,
        });
    }
    let reference = p
        .critical
        .identity
        .as_ref()
        .and_then(|i| i.get("docker-reference"))
        .and_then(|r| r.as_str())
        .map(str::to_string);
    Ok(Verified {
        key_id: key.id.clone(),
        reference,
    })
}

#[cfg(test)]
mod tests;
