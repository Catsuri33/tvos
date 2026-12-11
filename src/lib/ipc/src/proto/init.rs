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
    /// Restart in safe mode (decision 0055). A plain restart leaves it.
    RebootSafe,
}

/// The variable init gives every service in safe mode, set to the reason.
pub const SAFE_MODE_ENV: &str = "MATTE_SAFE_MODE";

/// Why the box started in safe mode (decision 0055): only the system's
/// own apps, default settings kept in memory, nothing from the Store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SafeMode {
    /// Asked for: from Settings, or `matte.safe` on the kernel command line.
    Asked,
    /// The shell kept stopping: three times in a minute.
    Crashes,
    /// The data partition didn't mount: nothing is kept.
    NoData,
}

impl SafeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SafeMode::Asked => "asked",
            SafeMode::Crashes => "crashes",
            SafeMode::NoData => "no-data",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "asked" => Some(SafeMode::Asked),
            "crashes" => Some(SafeMode::Crashes),
            "no-data" => Some(SafeMode::NoData),
            _ => None,
        }
    }

    /// What the viewer is told.
    pub fn reason(self) -> &'static str {
        match self {
            SafeMode::Asked => "Restarted in safe mode, as asked.",
            SafeMode::Crashes => "The interface kept stopping.",
            SafeMode::NoData => "The storage for settings and apps can't be read.",
        }
    }

    /// This process's, from init (`SAFE_MODE_ENV`).
    pub fn current() -> Option<Self> {
        std::env::var(SAFE_MODE_ENV)
            .ok()
            .and_then(|v| Self::parse(&v))
    }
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
