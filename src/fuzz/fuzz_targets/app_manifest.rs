//! A config blob from a registry: parsed strictly, before any signature.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = matte_app_manifest::parse(data) {
        // What parses must round-trip.
        assert_eq!(matte_app_manifest::parse(m.to_json().as_bytes()).unwrap(), m);
    }
});
