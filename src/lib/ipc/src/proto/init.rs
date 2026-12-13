//! init: the services it runs and their state.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum InitRequest {
    Status,
    /// Keep the connection open and receive the services after every
    /// change (one started, exited or restarted).
    Subscribe,
    Restart {
        service: String,
    },
    Poweroff,
    Reboot,
    /// Reboot once into what the Raspberry Pi firmware's tryboot.txt names
    /// (`reboot(2)` with `0 tryboot`): a system update's trial boot.
    RebootTryboot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub name: String,
    pub pid: Option<u32>,
    pub restarts: u32,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum InitResponse {
    Services { services: Vec<ServiceStatus> },
    Ok,
    Error { message: String },
}
