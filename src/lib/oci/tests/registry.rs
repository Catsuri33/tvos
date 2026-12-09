//! The registry client against the test registry, and the layout.

use matte_oci::testing::TestRegistry;
use matte_oci::*;

fn layout_with_artifact(dir: &std::path::Path) -> (String, String, Vec<u8>) {
    let l = Layout::create(dir, "1.0.0").unwrap();
    let payload = vec![7u8; 300_000];
    let pd = l.put_blob(&payload).unwrap();
    let cfg = br#"{"schemaVersion":1}"#;
    let cd = l.put_blob(cfg).unwrap();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST,
        "artifactType": "application/vnd.matte.app.v1",
        "config": {"mediaType": "application/vnd.matte.app.config.v1+json", "digest": cd, "size": cfg.len()},
        "layers": [{"mediaType": "application/vnd.matte.app.payload.v1.tar+zstd", "digest": pd, "size": payload.len()}],
    }))
    .unwrap();
    let md = l.put_manifest(&manifest, Some("1.0.0")).unwrap();
    // A referrer of it.
    let sig = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST,
        "artifactType": "application/vnd.dev.cosign.artifact.sig.v1+json",
        "subject": {"mediaType": OCI_MANIFEST, "digest": md, "size": manifest.len()},
        "config": {"mediaType": "application/vnd.oci.empty.v1+json", "digest": l.put_blob(b"{}").unwrap(), "size": 2},
        "layers": [],
    }))
    .unwrap();
    l.put_manifest(&sig, Some(&signature_tag(&md))).unwrap();
    (md, pd, payload)
}

fn check(src: &mut dyn Source, md: &str, pd: &str, payload: &[u8], with_referrers: bool) {
    let m = src.manifest().unwrap();
    assert_eq!(m.digest, md);
    let by_digest = src.manifest_by_digest(md).unwrap();
    assert_eq!(by_digest.bytes, m.bytes);
    let refs = src
        .referrers(md, "application/vnd.dev.cosign.artifact.sig.v1+json")
        .unwrap();
    if with_referrers {
        assert_eq!(refs.unwrap().len(), 1);
    } else {
        // No referrers API: nothing, or an empty list (oci-client turns a
        // 404 into one); callers fall back to the tag either way.
        assert!(refs.unwrap_or_default().is_empty());
    }
    assert!(src.manifest_by_tag(&signature_tag(md)).unwrap().is_some());
    assert!(src.manifest_by_tag("nope").unwrap().is_none());
    let mut out = Vec::new();
    src.blob_to(pd, payload.len() as u64, &mut out).unwrap();
    assert_eq!(out, payload);
    // A wrong size or digest is an error, whatever the server says.
    let mut out = Vec::new();
    assert!(src.blob_to(pd, payload.len() as u64 - 1, &mut out).is_err());
    let mut out = Vec::new();
    assert!(src.blob_to(&digest(b"x"), 1, &mut out).is_err());
    assert!(src.blob(pd, payload.len() as u64, 10).is_err());
}

#[test]
fn layout() {
    let dir = tempdir("layout");
    let (md, pd, payload) = layout_with_artifact(&dir);
    let mut src = open(&format!("oci:{}:1.0.0", dir.display()), &[]).unwrap();
    check(src.as_mut(), &md, &pd, &payload, true);
}

#[test]
fn registry_with_referrers_api() {
    let dir = tempdir("reg-ref");
    let (md, pd, payload) = layout_with_artifact(&dir);
    let reg = TestRegistry::start(&dir, true);
    let mut src = open(
        &format!("{}/example/app:1.0.0", reg.host),
        &[reg.host.clone()],
    )
    .unwrap();
    check(src.as_mut(), &md, &pd, &payload, true);
}

#[test]
fn registry_without_referrers_api() {
    let dir = tempdir("reg-noref");
    let (md, pd, payload) = layout_with_artifact(&dir);
    let reg = TestRegistry::start(&dir, false);
    let mut src = open(
        &format!("{}/example/app:1.0.0", reg.host),
        &[reg.host.clone()],
    )
    .unwrap();
    check(src.as_mut(), &md, &pd, &payload, false);
}

#[test]
fn pinned_digest_must_match() {
    let dir = tempdir("pinned");
    let (md, _, _) = layout_with_artifact(&dir);
    let reg = TestRegistry::start(&dir, true);
    let mut src = open(
        &format!("{}/example/app@{md}", reg.host),
        &[reg.host.clone()],
    )
    .unwrap();
    assert_eq!(src.manifest().unwrap().digest, md);
}

#[test]
fn https_is_the_default() {
    let dir = tempdir("https");
    layout_with_artifact(&dir);
    let reg = TestRegistry::start(&dir, true);
    // Not listed as insecure: TLS to a plain HTTP server fails.
    let mut src = open(&format!("{}/example/app:1.0.0", reg.host), &[]).unwrap();
    assert!(src.manifest().is_err());
}

fn tempdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("matte-oci-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
