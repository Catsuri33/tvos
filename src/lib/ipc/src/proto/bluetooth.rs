//! btd: adapters, devices and their profiles.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BtRequest {
    Status,
    /// Keep the connection open and receive a `Status` after every change.
    Subscribe,
    /// Look for devices to pair (`on`), or stop looking.
    Scan {
        on: bool,
    },
    /// Pair, trust and connect a device found by a scan. The answer only
    /// says the attempt started; the outcome arrives in `BtStatus`.
    Pair {
        address: String,
    },
    Connect {
        address: String,
    },
    Disconnect {
        address: String,
    },
    /// Remove a paired device: it has to be paired again to be used.
    Forget {
        address: String,
    },
}

// Encoded and sent, never kept in bulk: the size gap is harmless.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BtResponse {
    Status(BtStatus),
    Ok,
    Error { message: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BtStatus {
    /// `None` without a Bluetooth adapter (or before bluetoothd is up).
    pub adapter: Option<BtAdapter>,
    /// Paired devices first (by name), then devices found by the scan,
    /// strongest first.
    pub devices: Vec<BtDevice>,
    /// A pairing that needs the user: a code to type on the device.
    pub prompt: Option<BtPrompt>,
    /// The last pairing or connection that failed. `seq` grows with each
    /// failure so a client can tell a new one from one it has shown.
    pub last_error: Option<BtError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtAdapter {
    /// What other devices see ("Matte").
    pub name: String,
    pub address: String,
    pub powered: bool,
    pub discovering: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BtDeviceKind {
    Controller,
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    Remote,
    Phone,
    Computer,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtDevice {
    pub address: String,
    pub name: String,
    pub kind: BtDeviceKind,
    pub paired: bool,
    pub connected: bool,
    /// Pairing or connecting right now.
    pub busy: bool,
    /// Signal strength in dBm, while the scan sees it.
    pub rssi: Option<i16>,
    /// Battery level in percent, if the device reports it.
    pub battery: Option<u8>,
    /// It plays sound (A2DP sink): it becomes an audio output when connected.
    pub audio: bool,
    /// The profiles it offers that can be switched off on its page.
    #[serde(default)]
    pub profiles: Vec<BtProfile>,
}

/// A Bluetooth profile a device's page can switch off (decision 0021).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BtProfile {
    /// A2DP: it plays the box's sound.
    Audio,
    /// HFP / HSP: calls and its microphone.
    Calls,
    /// AVRCP: its play, pause and volume buttons.
    Remote,
}

impl BtProfile {
    /// Its name in the settings file.
    pub fn as_str(self) -> &'static str {
        match self {
            BtProfile::Audio => "audio",
            BtProfile::Calls => "calls",
            BtProfile::Remote => "remote",
        }
    }

    /// The device-side UUIDs that make it up.
    pub fn uuids(self) -> &'static [&'static str] {
        match self {
            // A2DP sink.
            BtProfile::Audio => &["0000110b-0000-1000-8000-00805f9b34fb"],
            // HFP hands-free, HSP headset.
            BtProfile::Calls => &[
                "0000111e-0000-1000-8000-00805f9b34fb",
                "00001108-0000-1000-8000-00805f9b34fb",
            ],
            // AVRCP target and controller.
            BtProfile::Remote => &[
                "0000110c-0000-1000-8000-00805f9b34fb",
                "0000110e-0000-1000-8000-00805f9b34fb",
            ],
        }
    }

    pub const ALL: [BtProfile; 3] = [BtProfile::Audio, BtProfile::Calls, BtProfile::Remote];

    /// The profiles among a device's UUIDs.
    pub fn offered(uuids: &[String]) -> Vec<BtProfile> {
        Self::ALL
            .into_iter()
            .filter(|p| {
                p.uuids()
                    .iter()
                    .any(|u| uuids.iter().any(|x| x.eq_ignore_ascii_case(u)))
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtPrompt {
    pub address: String,
    pub name: String,
    /// The code to type on the device (keyboards), then Enter.
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtError {
    pub address: String,
    pub name: String,
    pub message: String,
    pub seq: u32,
}
