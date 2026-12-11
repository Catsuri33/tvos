//! devd: devices as they come and go, and user drives.

use super::BtDeviceKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum DevRequest {
    Subscribe,
    /// Unmount the disc in this volume's drive (`Volume::optical`) and
    /// open the tray. Answered with `Ejected`; the volume goes from the
    /// list once the drive says the disc is out.
    Eject {
        id: String,
    },
    /// Copy `<data>/exports/<name>` onto this volume, under the same name,
    /// then remove it from there (a backup, decision 0056). The drive is
    /// writable only meanwhile. Only that folder: a client can't have
    /// devd copy anything else off the box. Answered with `Saved`.
    Save {
        id: String,
        name: String,
    },
}

/// The folder of the data partition `DevRequest::Save` copies from.
pub const EXPORTS_DIR: &str = "exports";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum DevEvent {
    /// A USB device was plugged in (`name`: what it calls itself).
    Connected {
        id: String,
        name: String,
    },
    Removed {
        id: String,
    },
    /// Every storage volume devd knows about. Sent on subscribe and after
    /// any change.
    Volumes {
        volumes: Vec<Volume>,
    },
    /// How an `Eject` went: `error` says why the disc stays in.
    Ejected {
        id: String,
        #[serde(default)]
        error: Option<String>,
    },
    /// `DevRequest::Save`'s outcome.
    Saved {
        id: String,
        name: String,
        #[serde(default)]
        error: Option<String>,
    },
    /// The batteries of the devices connected, as the kernel reports them
    /// (decision 0036). Sent once they were read, and after any change.
    Batteries {
        batteries: Vec<Battery>,
    },
}

/// The battery of a device: a controller, a keyboard, a mouse, a headset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Battery {
    /// The same each time the device comes back, where it has a serial
    /// number or an address.
    pub id: String,
    pub name: String,
    pub kind: BtDeviceKind,
    /// Its Bluetooth address, upper case, if it has one (a DualSense has,
    /// also over USB).
    pub address: Option<String>,
    /// `None` while unknown: not reported yet, or the device is off and
    /// only its receiver is there.
    pub level: Option<BatteryLevel>,
    pub charging: bool,
}

/// How full a battery is, as precisely as the device says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BatteryLevel {
    Percent(u8),
    /// Devices that give no percentage (Switch controllers, some
    /// Logitech ones).
    Critical,
    Low,
    Normal,
    High,
    Full,
}

impl BatteryLevel {
    /// In percent; about, for the devices that don't say.
    pub fn percent(self) -> u8 {
        match self {
            BatteryLevel::Percent(p) => p,
            BatteryLevel::Critical => 5,
            BatteryLevel::Low => 20,
            BatteryLevel::Normal => 50,
            BatteryLevel::High => 75,
            BatteryLevel::Full => 100,
        }
    }

    /// "65%", or a word where the device gives no percentage.
    pub fn label(self) -> String {
        match self {
            BatteryLevel::Percent(p) => format!("{p}%"),
            BatteryLevel::Critical => "Very low".into(),
            BatteryLevel::Low => "Low".into(),
            BatteryLevel::Normal => "Medium".into(),
            BatteryLevel::High => "High".into(),
            BatteryLevel::Full => "Full".into(),
        }
    }
}

/// A filesystem on a drive that is not part of the system.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    /// Kernel block device name, e.g. "sda1". Stable while plugged in.
    pub id: String,
    /// Filesystem label, if it has one.
    pub label: Option<String>,
    /// Kernel filesystem name (vfat, exfat, ...) or what was detected.
    pub fstype: String,
    /// Display name of the format, e.g. "FAT32".
    pub format: String,
    pub size_bytes: u64,
    pub state: VolumeState,
    /// A disc in an optical drive (CD, DVD, Blu-ray): it can be ejected.
    #[serde(default)]
    pub optical: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum VolumeState {
    Mounted {
        path: String,
        read_only: bool,
        free_bytes: u64,
    },
    /// A format storage.toml doesn't list.
    Unsupported,
    /// devd runs without --manage and doesn't mount anything.
    NotMounted,
    Failed {
        message: String,
    },
}
