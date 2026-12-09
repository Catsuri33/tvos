//! A payload's compressed tar (signed, but by a third party): the unpacker
//! must refuse or produce a bounded, clean tar.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = matte_appstore::unpack::Limits { total_bytes: 4 << 20, entries: 256 };
    let mut out = Vec::new();
    let _ = matte_appstore::unpack::convert(data, &mut out, limits);
    assert!(out.len() < 64 << 20);
});
