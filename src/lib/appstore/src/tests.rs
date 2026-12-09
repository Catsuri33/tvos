//! Shared fixtures, and the head checks (decision 0036's order).

use crate::head;
use crate::pack::{self, Signature};
use crate::Error;
use std::path::{Path, PathBuf};
use matte_app_trust::sign::KeyPair;
use matte_app_trust::{self as trust, RepoKey};
use matte_oci::testing::TestRegistry;

pub const ID: &str = "com.example.player";

pub fn manifest_json(id: &str, version: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 1,
        "id": id,
        "version": version,
        "name": "Example Player",
        "entrypoint": ["/app/bin/player"],
        "arch": "x86_64",
        "min_api": {"ui": 1, "lifecycle": 1},
        "permissions": ["network"],
        "limits": {"memory_mib": 128, "pids": 32},
    }))
    .unwrap()
}

pub fn tempdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("matte-appstore-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A payload with a program and a picture.
pub fn payload(dir: &Path, marker: &str) -> Vec<u8> {
    let src = dir.join("payload-src");
    std::fs::create_dir_all(src.join("app/bin")).unwrap();
    std::fs::write(
        src.join("app/bin/player"),
        format!("#!/bin/sh\necho {marker}\n"),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        src.join("app/bin/player"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::write(src.join("app/banner.png"), b"png").unwrap();
    pack::zstd(&pack::tar_dir(&src).unwrap())
}

fn keys_for<'a>(
    repo: &'a [(&'a str, RepoKey)],
) -> impl Fn(&str) -> Result<Vec<trust::PublicKey>, trust::Error> + 'a {
    move |id| {
        let ks: Vec<RepoKey> = repo
            .iter()
            .filter(|(i, _)| *i == id)
            .map(|(_, k)| k.clone())
            .collect();
        trust::usable_keys(id, &ks)
    }
}

fn open(dir: &Path) -> Box<dyn matte_oci::Source> {
    matte_oci::open(&format!("oci:{}:1.0.0", dir.display()), &[]).unwrap()
}

#[test]
fn signed_referrer_verifies_without_the_payload() {
    let dir = tempdir("good");
    let k = KeyPair::generate();
    let p = payload(&dir, "one");
    let layout = dir.join("oci");
    pack::artifact(
        &layout,
        "1.0.0",
        &manifest_json(ID, "1.0.0"),
        &p,
        "r/x",
        Signature::Referrer(&k),
    )
    .unwrap();
    let reg = TestRegistry::start(&layout, true);
    let mut src = matte_oci::open(
        &format!("{}/example/player:1.0.0", reg.host),
        &[reg.host.clone()],
    )
    .unwrap();
    let repo = [(ID, k.repo_key("k"))];
    let h = head::fetch(src.as_mut(), &keys_for(&repo)).unwrap();
    assert_eq!(h.manifest.id, ID);
    assert_eq!(h.verified.key_id, "k");
    let blobs = reg.blob_requests.lock().unwrap().clone();
    assert!(
        !blobs.contains(&h.payload.digest),
        "the payload was downloaded"
    );
    // The stored head checks again, offline.
    let keys = trust::usable_keys(ID, &[k.repo_key("k")]).unwrap();
    head::recheck(&h.oci_manifest.bytes, &h.config, &h.signature, &keys).unwrap();
}

#[test]
fn tag_fallback_verifies() {
    let dir = tempdir("tag");
    let k = KeyPair::generate();
    let layout = dir.join("oci");
    pack::artifact(
        &layout,
        "1.0.0",
        &manifest_json(ID, "1.0.0"),
        &payload(&dir, "x"),
        "r/x",
        Signature::Tag(&k),
    )
    .unwrap();
    let reg = TestRegistry::start(&layout, false);
    let mut src = matte_oci::open(
        &format!("{}/example/player:1.0.0", reg.host),
        &[reg.host.clone()],
    )
    .unwrap();
    let repo = [(ID, k.repo_key("k"))];
    head::fetch(src.as_mut(), &keys_for(&repo)).unwrap();
}

#[test]
fn another_apps_valid_key_is_refused() {
    let dir = tempdir("other");
    let mine = KeyPair::generate();
    let theirs = KeyPair::generate();
    let layout = dir.join("oci");
    // Signed with a key the repository has, but for another app.
    pack::artifact(
        &layout,
        "1.0.0",
        &manifest_json(ID, "1.0.0"),
        &payload(&dir, "x"),
        "r/x",
        Signature::Referrer(&theirs),
    )
    .unwrap();
    let repo = [
        (ID, mine.repo_key("k")),
        ("com.other.app", theirs.repo_key("k")),
    ];
    let e = head::fetch(open(&layout).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::BadSignature)), "{e}");
}

#[test]
fn no_key_no_signature_and_revoked_are_refused() {
    let dir = tempdir("nokey");
    let k = KeyPair::generate();
    let layout = dir.join("oci");
    pack::artifact(
        &layout,
        "1.0.0",
        &manifest_json(ID, "1.0.0"),
        &payload(&dir, "x"),
        "r/x",
        Signature::Referrer(&k),
    )
    .unwrap();
    let e = head::fetch(open(&layout).as_mut(), &keys_for(&[])).unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::NoKey(_))), "{e}");
    let mut revoked = k.repo_key("k");
    revoked.revoked = true;
    let repo = [(ID, revoked)];
    let e = head::fetch(open(&layout).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::NoKey(_))), "{e}");

    let unsigned = dir.join("unsigned");
    pack::artifact(
        &unsigned,
        "1.0.0",
        &manifest_json(ID, "1.0.0"),
        &payload(&dir, "x"),
        "r/x",
        Signature::None,
    )
    .unwrap();
    let repo = [(ID, k.repo_key("k"))];
    let e = head::fetch(open(&unsigned).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::Format(_))), "{e}");
}

#[test]
fn tampered_config_is_refused() {
    let dir = tempdir("tamper");
    let k = KeyPair::generate();
    let layout = dir.join("oci");
    let config = manifest_json(ID, "1.0.0");
    pack::artifact(
        &layout,
        "1.0.0",
        &config,
        &payload(&dir, "x"),
        "r/x",
        Signature::Referrer(&k),
    )
    .unwrap();
    // Change the config blob in place: its digest no longer matches.
    let path = layout
        .join("blobs/sha256")
        .join(&trust::digest(&config)[7..]);
    let changed = String::from_utf8(config.clone())
        .unwrap()
        .replace("\"network\"", "\"storage.shared.media:rw\"");
    std::fs::write(&path, changed).unwrap();
    let repo = [(ID, k.repo_key("k"))];
    let e = head::fetch(open(&layout).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Oci(matte_oci::Error::Digest(_))), "{e}");

    // A re-made artifact with the changed config (new digests, so a new
    // manifest) isn't covered by the old signature.
    let again = dir.join("again");
    let md = pack::artifact(
        &again,
        "1.0.0",
        &config,
        &payload(&dir, "x"),
        "r/x",
        Signature::Referrer(&k),
    )
    .unwrap();
    let old_sig: Vec<_> = std::fs::read_dir(again.join("blobs/sha256"))
        .unwrap()
        .collect();
    assert!(!old_sig.is_empty());
    let changed2 = manifest_json(ID, "1.0.1");
    pack::artifact(
        &again,
        "1.0.0",
        &changed2,
        &payload(&dir, "x"),
        "r/x",
        Signature::None,
    )
    .unwrap();
    let e = head::fetch(open(&again).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Trust(_)), "{e} (old manifest {md})");
}

#[test]
fn not_an_app_is_refused() {
    let dir = tempdir("notapp");
    let k = KeyPair::generate();
    let layout = dir.join("oci");
    pack::artifact(
        &layout,
        "1.0.0",
        b"{\"schemaVersion\":1,\"oops\":1}",
        &payload(&dir, "x"),
        "r/x",
        Signature::Referrer(&k),
    )
    .unwrap();
    let repo = [(ID, k.repo_key("k"))];
    let e = head::fetch(open(&layout).as_mut(), &keys_for(&repo)).unwrap_err();
    assert!(matches!(e, Error::Manifest(_)), "{e}");
}
