//! Bytes a hostile app writes to a system API socket: the framing and the
//! request parser must end in a message or an error, never a panic, and
//! never hold more than the bounds.
#![no_main]
use libfuzzer_sys::fuzz_target;
use std::io::Write;

fuzz_target!(|data: &[u8]| {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    b.set_read_timeout(Some(std::time::Duration::from_millis(10))).unwrap();
    let mut w = a;
    let _ = w.write_all(data);
    drop(w);
    let mut c = matte_api::Connection::new(b);
    for _ in 0..64 {
        match matte_api::rpc::recv_request(&mut c) {
            Ok(req) => {
                let _ = req.params::<matte_api::ui::Commit>();
                let _ = req.params::<matte_api::ui::AttachBuffer>();
                let _ = req.params::<matte_api::storage::List>();
            }
            Err(_) => break,
        }
    }
});
