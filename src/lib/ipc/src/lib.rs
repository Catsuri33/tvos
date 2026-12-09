//! Inter-process messages for Matte.
//!
//! Every process exposes one Unix stream socket under the run directory
//! (`/run/matte/<service>.sock` on the box, `$MATTE_RUN_DIR` in desktop mode).
//! The wire format is one JSON document per line. It is deliberately boring:
//! easy to inspect with `socat`, easy to log, and versioned by the enums below.
//!
//! The message types are the contract between processes. Nothing outside this
//! crate is allowed to invent ad-hoc messages.

pub mod app;
pub mod logger;
pub mod proto;
mod publisher;
mod transport;
mod wake;

pub use proto::*;
pub use publisher::Publisher;
pub use transport::{run_dir, socket_path, Connection, Server};
pub use wake::Wake;
