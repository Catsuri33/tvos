//! cecd: HDMI-CEC, the TV and its remote.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum CecRequest {
    Status,
    /// Keep the connection open and receive a `Status` after every change.
    Subscribe,
    /// Wake the TV and switch it to our input ("One Touch Play").
    ActiveSource,
    /// Put the TV into standby.
    Standby,
    /// Volume step on the audio system (or TV) via User Control Pressed.
    Volume {
        up: bool,
    },
    Mute,
    /// The box's own power state, for `<Report Power Status>`: `false`
    /// while it sleeps (screen off).
    Power {
        on: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CecStatus {
    pub adapter: Option<String>,
    pub physical_address: Option<String>,
    pub logical_address: Option<u8>,
    pub tv_power_on: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum CecResponse {
    Status(CecStatus),
    Ok,
    Error { message: String },
}
