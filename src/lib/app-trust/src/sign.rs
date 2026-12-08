//! Making cosign simple signing signatures, the way `cosign sign --key`
//! does: for tests and test fixtures only (a box never signs).

use super::*;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::SigningKey;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};

pub struct KeyPair {
    key: SigningKey,
}

impl KeyPair {
    pub fn generate() -> Self {
        Self {
            key: SigningKey::generate(),
        }
    }

    /// From the 32-byte scalar: fixed keys for golden fixtures.
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self {
            key: SigningKey::from_bytes(bytes.into()).expect("a valid scalar"),
        }
    }

    /// An unencrypted PKCS#8 PEM private key.
    pub fn from_pkcs8_pem(pem: &str) -> Result<Self, String> {
        SigningKey::from_pkcs8_pem(pem.trim())
            .map(|key| Self { key })
            .map_err(|e| format!("the key can't be read: {e}"))
    }

    pub fn to_pkcs8_pem(&self) -> String {
        self.key
            .to_pkcs8_pem(LineEnding::LF)
            .map(|p| p.to_string())
            .expect("PEM")
    }

    pub fn public_pem(&self) -> String {
        self.key
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .expect("PEM")
    }

    pub fn repo_key(&self, id: &str) -> RepoKey {
        RepoKey {
            id: id.into(),
            pem: self.public_pem(),
            revoked: false,
        }
    }

    /// Sign `manifest` (an app's OCI manifest bytes) as cosign would, for
    /// `reference` (`registry/repo`).
    pub fn sign(&self, manifest: &[u8], reference: &str) -> SignatureArtifact {
        let payload = payload_for(&digest(manifest), reference);
        self.sign_payload(payload)
    }

    /// Sign any payload: tests that need a wrong one.
    pub fn sign_payload(&self, payload: String) -> SignatureArtifact {
        let sig: Signature = self.key.sign(payload.as_bytes());
        let b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_der().as_bytes());
        SignatureArtifact {
            manifest: signature_manifest(&payload, &b64),
            payload,
        }
    }
}

/// The simple signing payload cosign writes.
pub fn payload_for(manifest_digest: &str, reference: &str) -> String {
    format!(
        r#"{{"critical":{{"identity":{{"docker-reference":"{reference}"}},"image":{{"docker-manifest-digest":"{manifest_digest}"}},"type":"{SIGNATURE_TYPE}"}},"optional":null}}"#
    )
}

/// The OCI manifest of a signature artifact: an empty config and the
/// payload as its one layer, the signature in the layer's annotation.
pub fn signature_manifest(payload: &str, signature_b64: &str) -> String {
    let empty = "{}";
    serde_json::to_string(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": SIGNATURE_ARTIFACT_TYPE,
        "config": {
            "mediaType": "application/vnd.oci.empty.v1+json",
            "digest": digest(empty.as_bytes()),
            "size": empty.len(),
        },
        "layers": [{
            "mediaType": SIMPLE_SIGNING_MEDIA_TYPE,
            "digest": digest(payload.as_bytes()),
            "size": payload.len(),
            "annotations": { SIGNATURE_ANNOTATION: signature_b64 },
        }],
    }))
    .expect("JSON")
}
