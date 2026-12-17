//! bridged: the debug bridge (decision 0065), a root shell for a computer
//! on the network once the viewer allows it on screen.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BridgeRequest {
    Status,
    /// Keep the connection open and receive a `Status` after every change.
    Subscribe,
    /// The viewer's answer to `BridgeStatus::asking` (the shell's dialog):
    /// `remember`, that computer is allowed from now on without asking.
    Answer {
        id: u64,
        allow: bool,
        remember: bool,
    },
    /// A computer allowed always is asked about again (its fingerprint);
    /// its open sessions end.
    Forget { fingerprint: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BridgeStatus {
    /// The port is open: the setting is on and it could be bound.
    pub listening: bool,
    pub port: u16,
    /// Why it isn't listening although the setting is on.
    #[serde(default)]
    pub error: Option<String>,
    /// The box's own key, as the computer shows it when it first connects.
    pub fingerprint: String,
    /// A computer waiting for the viewer's answer: one at a time.
    #[serde(default)]
    pub asking: Option<BridgeAsk>,
    /// The computers allowed always.
    #[serde(default)]
    pub computers: Vec<BridgeComputer>,
    /// The shells open now.
    #[serde(default)]
    pub sessions: Vec<BridgeSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeAsk {
    /// What the answer names.
    pub id: u64,
    /// The name the computer gave (its hostname), checked for the screen.
    pub name: String,
    /// Its IP address.
    pub address: String,
    /// Its key's fingerprint: the computer prints the same.
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeComputer {
    pub name: String,
    pub fingerprint: String,
    /// When it last connected (Unix time, seconds).
    pub last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeSession {
    pub name: String,
    pub address: String,
    pub fingerprint: String,
    /// When it started (Unix time, seconds).
    pub since: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BridgeResponse {
    Status(BridgeStatus),
    Ok,
    Error { message: String },
}
