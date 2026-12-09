//! Making a signed app artifact into an OCI layout, the way CI does with
//! `oras push` and `cosign sign --key` (docs/apps/oci-publishing.md): for
//! tests, and `matte-appctl pack` during development. A box never packs.

use crate::Error;
use std::io::Read;
use std::path::Path;
use matte_app_manifest as am;
use matte_app_trust::sign::KeyPair;
use matte_oci::Layout;

/// A tar of a folder, deterministic: sorted, owner root, mtime 0, modes
/// 0644 / 0755, symlinks kept as links.
pub fn tar_dir(dir: &Path) -> Result<Vec<u8>, Error> {
    let mut b = tar::Builder::new(Vec::new());
    b.follow_symlinks(false);
    let mut paths = Vec::new();
    walk(dir, dir, &mut paths)?;
    paths.sort();
    for rel in paths {
        let full = dir.join(&rel);
        let meta = std::fs::symlink_metadata(&full)?;
        let mut h = tar::Header::new_gnu();
        h.set_mtime(0);
        h.set_uid(0);
        h.set_gid(0);
        if meta.file_type().is_symlink() {
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_mode(0o777);
            b.append_link(&mut h, &rel, std::fs::read_link(&full)?)?;
        } else if meta.is_dir() {
            h.set_entry_type(tar::EntryType::Directory);
            h.set_size(0);
            h.set_mode(0o755);
            b.append_data(&mut h, &rel, std::io::empty())?;
        } else {
            use std::os::unix::fs::PermissionsExt;
            let exec = meta.permissions().mode() & 0o111 != 0;
            h.set_entry_type(tar::EntryType::Regular);
            h.set_size(meta.len());
            h.set_mode(if exec { 0o755 } else { 0o644 });
            b.append_data(&mut h, &rel, std::fs::File::open(&full)?)?;
        }
    }
    Ok(b.into_inner()?)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), Error> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        out.push(
            p.strip_prefix(root)
                .map_err(|e| Error::Io(e.to_string()))?
                .to_path_buf(),
        );
        if e.file_type()?.is_dir() {
            walk(root, &p, out)?;
        }
    }
    Ok(())
}

pub fn zstd(data: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest)
}

/// How to sign.
pub enum Signature<'a> {
    None,
    /// As an OCI 1.1 referrer (artifact with `subject`).
    Referrer(&'a KeyPair),
    /// At cosign's `sha256-<hex>.sig` tag, no subject (older registries).
    Tag(&'a KeyPair),
}

/// Write an app artifact into the layout at `out` under `tag`: `config` is
/// the app manifest's bytes (not checked: tests make bad ones), `payload`
/// the compressed tar. Returns the OCI manifest's digest.
pub fn artifact(
    out: &Path,
    tag: &str,
    config: &[u8],
    payload: &[u8],
    reference: &str,
    sign: Signature,
) -> Result<String, Error> {
    artifact_with_banner(out, tag, config, payload, None, reference, sign)
}

/// [`artifact`], with a banner layer (a PNG) when `banner` is given.
pub fn artifact_with_banner(
    out: &Path,
    tag: &str,
    config: &[u8],
    payload: &[u8],
    banner: Option<&[u8]>,
    reference: &str,
    sign: Signature,
) -> Result<String, Error> {
    let l = Layout::create(out, tag).map_err(Error::Oci)?;
    let cd = l.put_blob(config).map_err(Error::Oci)?;
    let pd = l.put_blob(payload).map_err(Error::Oci)?;
    let mut layers = vec![serde_json::json!({
        "mediaType": am::PAYLOAD_MEDIA_TYPE,
        "digest": pd,
        "size": payload.len(),
        "annotations": {"org.opencontainers.image.title": "payload"},
    })];
    if let Some(b) = banner {
        let bd = l.put_blob(b).map_err(Error::Oci)?;
        layers.push(serde_json::json!({
            "mediaType": am::BANNER_MEDIA_TYPE,
            "digest": bd,
            "size": b.len(),
            "annotations": {"org.opencontainers.image.title": "banner.png"},
        }));
    }
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": matte_oci::OCI_MANIFEST,
        "artifactType": am::ARTIFACT_TYPE,
        "config": {"mediaType": am::CONFIG_MEDIA_TYPE, "digest": cd, "size": config.len()},
        "layers": layers,
    }))
    .map_err(|e| Error::Io(e.to_string()))?;
    let md = l.put_manifest(&manifest, Some(tag)).map_err(Error::Oci)?;
    match sign {
        Signature::None => {}
        Signature::Referrer(k) => {
            let sig = k.sign(&manifest, reference);
            l.put_blob(sig.payload.as_bytes()).map_err(Error::Oci)?;
            l.put_blob(b"{}").map_err(Error::Oci)?;
            let mut m: serde_json::Value =
                serde_json::from_str(&sig.manifest).map_err(|e| Error::Io(e.to_string()))?;
            m["subject"] = serde_json::json!({
                "mediaType": matte_oci::OCI_MANIFEST,
                "digest": md,
                "size": manifest.len(),
            });
            let bytes = serde_json::to_vec(&m).map_err(|e| Error::Io(e.to_string()))?;
            l.put_manifest(&bytes, None).map_err(Error::Oci)?;
        }
        Signature::Tag(k) => {
            let sig = k.sign(&manifest, reference);
            l.put_blob(sig.payload.as_bytes()).map_err(Error::Oci)?;
            l.put_blob(b"{}").map_err(Error::Oci)?;
            l.put_manifest(sig.manifest.as_bytes(), Some(&matte_oci::signature_tag(&md)))
                .map_err(Error::Oci)?;
        }
    }
    Ok(md)
}

/// Read an unencrypted PKCS#8 PEM P-256 private key (`openssl genpkey
/// -algorithm EC -pkeyopt ec_paramgen_curve:P-256`). cosign's own
/// encrypted key files are for `cosign sign`, not this.
pub fn read_key(path: &Path) -> Result<KeyPair, Error> {
    let mut s = String::new();
    std::fs::File::open(path)?.read_to_string(&mut s)?;
    KeyPair::from_pkcs8_pem(&s).map_err(Error::Io)
}
