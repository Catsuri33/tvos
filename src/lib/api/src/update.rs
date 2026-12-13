//! `org.matte.update.v1` (api/org.matte.update.v1.varlink, decision 0054).

use serde::{Deserialize, Serialize};

pub const INTERFACE: &str = "org.matte.update.v1";
pub const GET_STATUS: &str = "org.matte.update.v1.GetStatus";
pub const SET_CHANNEL: &str = "org.matte.update.v1.SetChannel";
pub const CHECK: &str = "org.matte.update.v1.Check";
pub const APPLY: &str = "org.matte.update.v1.Apply";
pub const REBOOT: &str = "org.matte.update.v1.Reboot";
pub const MONITOR: &str = "org.matte.update.v1.Monitor";

pub const ERROR_NOTHING_TO_APPLY: &str = "org.matte.update.v1.NothingToApply";
pub const ERROR_NOT_READY: &str = "org.matte.update.v1.NotReady";
pub const ERROR_BUSY: &str = "org.matte.update.v1.Busy";

/// matte-updated's socket.
pub const SOCKET: &str = "/run/matte/update.varlink";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Idle,
    Checking,
    Downloading,
    Ready,
    Trial,
    Failed,
}

/// Not `deny_unknown_fields`: a newer updated may add fields, and the
/// Settings of a rolled-back system still reads it (decision 0054).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub slot: String,
    pub version: String,
    pub board: String,
    pub channel: Channel,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_back: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReply {
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetChannel {
    pub channel: Channel,
}
