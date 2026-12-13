//! Finding a release and checking it (decision 0054).
//!
//! A release is an OCI image index tagged with its version, one manifest
//! per board (`org.matte.board`), each signed with cosign by the system
//! key. Nothing but the manifest and its signature is downloaded before
//! the signature is checked, and the manifest must say the board and the
//! version it was asked for: a signed release can't be passed off as
//! another by re-tagging it.

use matte_app_trust::{self as trust, PublicKey, SignatureArtifact};
use matte_oci::{Fetched, Source};
use matte_release::{Channel, Version};
use serde::Deserialize;

pub const ARTIFACT_TYPE: &str = "application/vnd.matte.system.v1";
pub const ROOTFS: &str = "application/vnd.matte.system.rootfs.squashfs";
pub const VERSION_ANNOTATION: &str = "org.opencontainers.image.version";
/// Signature manifests looked at, at most.
const MAX_SIGNATURES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub digest: String,
    pub size: u64,
}

/// A checked release for this board.
#[derive(Debug, Clone)]
pub struct Release {
    pub rootfs: Layer,
    pub kernel: Layer,
    pub key_id: String,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "artifactType", default)]
    artifact_type: Option<String>,
    layers: Vec<Descriptor>,
    #[serde(default)]
    annotations: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Descriptor {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: u64,
}

/// The version to take from the repository's tags, if any.
pub fn pick(
    src: &mut dyn Source,
    channel: Channel,
    current: &Version,
    failed: &[Version],
) -> Result<Option<Version>, String> {
    let tags = src.tags().map_err(|e| format!("tags: {e}"))?;
    Ok(matte_release::pick(
        tags.iter().map(String::as_str),
        channel,
        current,
        failed,
    ))
}

/// The signature manifests that may sign `digest`: its referrers, then
/// cosign's tag.
fn signature_candidates(src: &mut dyn Source, digest: &str) -> Vec<Fetched> {
    let mut out: Vec<Fetched> = Vec::new();
    let referrers = src
        .referrers(digest, trust::SIGNATURE_ARTIFACT_TYPE)
        .ok()
        .flatten()
        .unwrap_or_default();
    for d in referrers.into_iter().take(MAX_SIGNATURES) {
        match src.manifest_by_digest(&d) {
            Ok(f) => out.push(f),
            Err(e) => log::warn!("signature {d}: {e}"),
        }
    }
    match src.manifest_by_tag(&matte_oci::signature_tag(digest)) {
        Ok(Some(f)) if !out.iter().any(|o| o.digest == f.digest) => out.push(f),
        Ok(_) => {}
        Err(e) => log::warn!("signature tag of {digest}: {e}"),
    }
    out
}

/// A signature by one of `keys` over exactly `manifest`.
pub fn verify_signature(
    src: &mut dyn Source,
    manifest: &Fetched,
    keys: &[PublicKey],
) -> Result<trust::Verified, String> {
    let mut last = "not signed".to_string();
    for sig_manifest in signature_candidates(src, &manifest.digest) {
        let Ok(text) = String::from_utf8(sig_manifest.bytes.clone()) else {
            continue;
        };
        let layers = match trust::payload_descriptors(&sig_manifest.bytes) {
            Ok(l) => l,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        for (digest, size) in layers {
            let Ok(payload) = src.blob(&digest, size, trust::MAX_PAYLOAD_BYTES as u64) else {
                continue;
            };
            let Ok(payload) = String::from_utf8(payload) else {
                continue;
            };
            let sig = SignatureArtifact {
                manifest: text.clone(),
                payload,
            };
            match trust::verify(&manifest.bytes, &sig, keys) {
                Ok(v) => return Ok(v),
                Err(e) => last = e.to_string(),
            }
        }
    }
    Err(format!("signature: {last}"))
}

/// The release `version` for `board`, from `src` (opened at that tag),
/// checked: signed, for this board and version, with a root and a kernel
/// layer of the kind this board takes.
pub fn release(
    src: &mut dyn Source,
    version: &Version,
    board: &str,
    kernel_media_type: &str,
    keys: &[PublicKey],
) -> Result<Release, String> {
    src.set_board(board);
    let manifest = src.manifest().map_err(|e| format!("{version}: {e}"))?;
    let verified = verify_signature(src, &manifest, keys)?;
    let m: Manifest =
        serde_json::from_slice(&manifest.bytes).map_err(|e| format!("manifest: {e}"))?;
    if m.artifact_type.as_deref() != Some(ARTIFACT_TYPE) {
        return Err(format!(
            "not a system release ({:?})",
            m.artifact_type.unwrap_or_default()
        ));
    }
    if m.annotations.get(matte_oci::BOARD_ANNOTATION).map(String::as_str) != Some(board) {
        return Err(format!("not for this board ({board})"));
    }
    if m.annotations.get(VERSION_ANNOTATION) != Some(&version.to_string()) {
        return Err(format!(
            "says it is {:?}, not {version}",
            m.annotations.get(VERSION_ANNOTATION).cloned().unwrap_or_default()
        ));
    }
    let layer = |t: &str| {
        let mut it = m.layers.iter().filter(|l| l.media_type == t);
        match (it.next(), it.next()) {
            (Some(l), None) if matte_oci::valid_digest(&l.digest) => Ok(Layer {
                digest: l.digest.clone(),
                size: l.size,
            }),
            (None, _) => Err(format!("no {t} layer")),
            _ => Err(format!("more than one {t} layer, or a bad digest")),
        }
    };
    Ok(Release {
        rootfs: layer(ROOTFS)?,
        kernel: layer(kernel_media_type)?,
        key_id: verified.key_id,
    })
}
