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
    /// Erase what `level` says, then restart: init does it at the next
    /// boot, before any service runs (decision 0054).
    Reset {
        level: ResetLevel,
    },
}

/// What a reset erases (decision 0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResetLevel {
    /// Settings, Wi-Fi networks, VPNs and Bluetooth pairings. Installed
    /// apps and their data stay.
    Settings,
    /// Everything on the data partition: it is formatted again.
    All,
}

impl ResetLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            ResetLevel::Settings => "settings",
            ResetLevel::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "settings" => Some(ResetLevel::Settings),
            "all" => Some(ResetLevel::All),
            _ => None,
        }
    }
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
