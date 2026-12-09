//! audiod: outputs and what each can play.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AudioRequest {
    Status,
    /// Keep the connection open and receive a `Status` after every change.
    Subscribe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputKind {
    Hdmi,
    Usb,
    /// The headphone jack, built-in speakers, a line out.
    Analog,
    Bluetooth,
}

/// How volume keys are handled for the active output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VolumeMethod {
    /// Send CEC volume commands to the TV / AV receiver.
    Cec,
    /// Scale samples in software: the output gets PCM only (no format
    /// passes through to it), whatever kind it is.
    Software,
    /// No volume control available.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioOutput {
    /// Who the device is, stable across ports and reboots ("hdmi:<EDID
    /// maker+product>:<name>", "usb:<vid:pid>:<name>"): the key of its
    /// settings (`matte_settings::Settings::audio_devices`).
    pub id: String,
    pub name: String,
    pub kind: OutputKind,
    pub connected: bool,
    /// Bitstream formats the device advertises AND our policy accepts.
    pub supported_passthrough: Vec<String>,
    /// Of those, the ones passed through with the device's settings
    /// (Surround sound Auto, format not turned off).
    pub passthrough: Vec<String>,
    /// PCM channels the device gets with its settings (2 for Stereo, or
    /// its Channels setting).
    pub max_pcm_channels: u32,
    /// What the device itself takes.
    pub device_max_channels: u32,
    /// Lip-sync delay from the device's settings, in milliseconds.
    pub delay_ms: i32,
    /// The ALSA device that plays to it, e.g. "hw:0,3".
    #[serde(default)]
    pub pcm: Option<String>,
    /// PCM settings it can be given: sample rates (Hz), sample sizes
    /// (bits) and channel counts it takes that audio-formats.toml allows.
    #[serde(default)]
    pub pcm_rates: Vec<u32>,
    #[serde(default)]
    pub pcm_bits: Vec<u32>,
    #[serde(default)]
    pub pcm_channels: Vec<u32>,
    /// The sample rate and size its settings fix; None: Auto.
    #[serde(default)]
    pub pcm_rate: Option<u32>,
    #[serde(default)]
    pub pcm_sample_bits: Option<u32>,
    /// Its volume in percent when sound is scaled here (it gets PCM only);
    /// None: full level, the receiver or TV has the volume.
    #[serde(default)]
    pub volume_percent: Option<u32>,
    /// What the device reports about itself, for Settings > Diagnostics.
    #[serde(default)]
    pub details: AudioDetails,
    /// Bluetooth: the codec in use (A2DP), and every codec this device and
    /// the box both take, in the order Auto prefers them
    /// (`bluetooth.toml`), for its Codec setting.
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub codecs: Vec<String>,
}

/// Everything an audio device reports: its ELD for HDMI, its USB stream
/// descriptors, its codec for analog outputs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioDetails {
    /// "HDMI", "DisplayPort", "USB", "Analog".
    pub connection: String,
    /// The sound card ("HDA Intel PCH") and the chip on it ("Realtek
    /// ALC269VC", "USB 0bda:4014").
    pub card: String,
    pub chip: Option<String>,
    /// Every format the device lists.
    pub formats: Vec<AudioFormatCaps>,
    /// Speakers the sink declares ("FL/FR", "LFE", "FC").
    pub speakers: Vec<String>,
    /// Audio latency the sink reports, in milliseconds.
    pub latency_ms: Option<u32>,
    /// PCM sample formats the device takes ("S16_LE", "S24_3LE").
    pub sample_formats: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioFormatCaps {
    pub name: String,
    pub channels: u32,
    pub rates: Vec<u32>,
    pub bits: Vec<u32>,
    pub max_kbps: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioStatus {
    pub outputs: Vec<AudioOutput>,
    /// The output sound goes to: the one chosen in Settings if connected,
    /// else the one plugged in last.
    pub active: Option<String>,
    pub volume_method: Option<VolumeMethod>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AudioResponse {
    Status(AudioStatus),
    Ok,
    Error { message: String },
}
