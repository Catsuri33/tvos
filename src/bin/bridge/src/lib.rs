//! The debug bridge (decision 0065), development builds only: a root
//! shell on the box for a computer on the network, once the viewer allows
//! that computer on the TV.
//!
//! `matte-bridged` runs on the box while Settings > Diagnostics > Debug
//! bridge is on; `matte-bridge` runs on the computer. They speak TLS 1.3,
//! each known by its own Ed25519 key (raw public keys, RFC 7250). This
//! library is what both share: the keys, TLS, the wire format and the
//! nonblocking tunnel they drive.

pub mod keys;
pub mod tls;
pub mod tunnel;
pub mod wire;

pub use matte_settings::DEFAULT_DEBUG_BRIDGE_PORT as DEFAULT_PORT;
