//! A signature artifact from a registry: checked, never trusted.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    let (manifest, payload) = s.split_once('\0').unwrap_or((&s, ""));
    let sig = matte_app_trust::SignatureArtifact { manifest: manifest.into(), payload: payload.into() };
    let pem = "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEWVTP4cGOmpR3l8w7S2XrkcRl6jFb\nk6pcWjc8dPFWTRrd+vKlv7bQjOJDOlHy2gkcF1ddpT/Gx5XL8DLSm8wHVg==\n-----END PUBLIC KEY-----\n";
    if let Ok(k) = matte_app_trust::PublicKey::from_pem("k", pem) {
        assert!(matte_app_trust::verify(b"m", &sig, &[k]).is_err());
    }
    let _ = matte_app_trust::payload_descriptors(data);
});
