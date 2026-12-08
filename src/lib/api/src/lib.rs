//! Varlink for TV OS's system APIs (decision 0039).
//!
//! [`wire`] is the protocol with fds and bounds, [`rpc`] requests, replies
//! and errors, and each interface module the method names and parameter
//! types, held to `api/*.varlink` by tests. Blocking, on purpose: TV OS's
//! daemons are threads (decision 0020).

pub mod idl;
pub mod rpc;
pub mod wire;

pub mod appd;
pub mod content;
pub mod lifecycle;
pub mod music;
pub mod notify;
pub mod player;
pub mod service;
pub mod storage;
pub mod ui;

pub use rpc::{CallError, Empty, Fault, Reply, Request};
pub use wire::{Connection, Error, Message};

/// Where the APIs are inside an app's container.
pub const APP_SOCKET_DIR: &str = "/run/tvos";

/// appd's socket on the host.
pub const APPD_SOCKET: &str = "/run/tvos/appd.varlink";

/// A service's control socket for `org.tvos.service.v1` (appd → service).
pub fn service_socket(service: &str) -> String {
    format!("/run/tvos/{service}.varlink")
}

#[cfg(test)]
mod tests;
