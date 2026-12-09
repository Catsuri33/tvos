use super::sign::*;
use super::*;

const MANIFEST: &[u8] = br#"{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","artifactType":"application/vnd.matte.app.v1"}"#;
const REF: &str = "ghcr.io/example/player";

fn keys(k: &KeyPair) -> Vec<PublicKey> {
    usable_keys("com.example.player", &[k.repo_key("k1")]).unwrap()
}

#[test]
fn a_good_signature_verifies() {
    let k = KeyPair::generate();
    let sig = k.sign(MANIFEST, REF);
    let v = verify(MANIFEST, &sig, &keys(&k)).unwrap();
    assert_eq!(v.key_id, "k1");
    assert_eq!(v.reference.as_deref(), Some(REF));
}

#[test]
fn another_apps_key_is_refused() {
    let mine = KeyPair::generate();
    let theirs = KeyPair::generate();
    let sig = theirs.sign(MANIFEST, REF);
    assert_eq!(
        verify(MANIFEST, &sig, &keys(&mine)),
        Err(Error::BadSignature)
    );
}

#[test]
fn a_tampered_manifest_is_refused() {
    let k = KeyPair::generate();
    let sig = k.sign(MANIFEST, REF);
    let mut other = MANIFEST.to_vec();
    other.push(b' ');
    assert!(matches!(
        verify(&other, &sig, &keys(&k)),
        Err(Error::WrongManifest { .. })
    ));
}

#[test]
fn a_tampered_payload_is_refused() {
    let k = KeyPair::generate();
    let mut sig = k.sign(MANIFEST, REF);
    sig.payload = sig.payload.replace("ghcr.io", "evil.io");
    // Its digest no longer matches the layer's.
    assert!(matches!(
        verify(MANIFEST, &sig, &keys(&k)),
        Err(Error::Format(_))
    ));
    // Even with the layer rewritten to match, the signature fails.
    let b64 = {
        let m: serde_json::Value = serde_json::from_str(&k.sign(MANIFEST, REF).manifest).unwrap();
        m["layers"][0]["annotations"][SIGNATURE_ANNOTATION]
            .as_str()
            .unwrap()
            .to_string()
    };
    sig.manifest = signature_manifest(&sig.payload, &b64);
    assert_eq!(verify(MANIFEST, &sig, &keys(&k)), Err(Error::BadSignature));
}

#[test]
fn a_revoked_key_verifies_nothing() {
    let k = KeyPair::generate();
    let mut rk = k.repo_key("old");
    rk.revoked = true;
    assert_eq!(
        usable_keys("com.example.player", &[rk.clone()]).unwrap_err(),
        Error::NoKey("com.example.player".into())
    );
    // A rotated key next to it still works.
    let new = KeyPair::generate();
    let ks = usable_keys("com.example.player", &[rk, new.repo_key("new")]).unwrap();
    assert_eq!(
        verify(MANIFEST, &k.sign(MANIFEST, REF), &ks),
        Err(Error::BadSignature)
    );
    assert_eq!(
        verify(MANIFEST, &new.sign(MANIFEST, REF), &ks)
            .unwrap()
            .key_id,
        "new"
    );
}

#[test]
fn wrong_type_is_refused_even_signed() {
    let k = KeyPair::generate();
    let p = payload_for(&digest(MANIFEST), REF).replace(SIGNATURE_TYPE, "something else");
    let sig = k.sign_payload(p);
    assert!(matches!(
        verify(MANIFEST, &sig, &keys(&k)),
        Err(Error::Format(_))
    ));
}

#[test]
fn bundles_say_they_are_not_supported() {
    let k = KeyPair::generate();
    let mut sig = k.sign(MANIFEST, REF);
    sig.manifest = sig
        .manifest
        .replace(SIGNATURE_ARTIFACT_TYPE, BUNDLE_ARTIFACT_TYPE);
    let e = verify(MANIFEST, &sig, &keys(&k)).unwrap_err().to_string();
    assert!(e.contains("new-bundle-format"), "{e}");
}

#[test]
fn keys_of_other_curves_or_garbage_are_refused() {
    // An Ed25519 SPKI.
    let ed = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=\n-----END PUBLIC KEY-----\n";
    assert!(matches!(
        PublicKey::from_pem("x", ed),
        Err(Error::BadKey(_))
    ));
    assert!(matches!(
        PublicKey::from_pem("x", "nope"),
        Err(Error::BadKey(_))
    ));
}

#[test]
fn high_s_signatures_from_go_are_accepted() {
    use p256::elliptic_curve::ops::Neg;
    let k = KeyPair::generate();
    let sig = k.sign(MANIFEST, REF);
    let m: serde_json::Value = serde_json::from_str(&sig.manifest).unwrap();
    let b64 = m["layers"][0]["annotations"][SIGNATURE_ANNOTATION]
        .as_str()
        .unwrap();
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    let s = Signature::from_der(&der).unwrap();
    let (r, low) = s.split_scalars();
    let high = Signature::from_scalars(r.to_bytes(), (*low).neg().to_bytes()).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(high.to_der().as_bytes());
    let mut sig2 = sig.clone();
    sig2.manifest = signature_manifest(&sig.payload, &b64);
    verify(MANIFEST, &sig2, &keys(&k)).unwrap();
}

#[test]
fn digests() {
    assert_eq!(
        digest(b""),
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(digest_eq(&digest(b"a"), &digest(b"a")));
    assert!(!digest_eq(&digest(b"a"), &digest(b"b")));
    assert!(!digest_eq("sha256:ab", "sha256:abc"));
}
