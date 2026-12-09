//! audio-formats.toml: what may be decoded or passed through, and the volume scale.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiSoundsDuringPassthrough {
    Drop,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioPolicy {
    pub passthrough: Vec<String>,
    pub pcm_rates: Vec<u32>,
    pub max_pcm_channels: u32,
    pub ui_sounds_during_passthrough: UiSoundsDuringPassthrough,
    /// Volume analog outputs (headphone jack, speakers, line out) are set
    /// to when their card appears, in percent of the hardware range.
    pub analog_volume_percent: u32,
    pub volume: VolumePolicy,
}

/// The volume of outputs that get PCM only: sound is scaled in software
/// before it reaches the device (decision 0015).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumePolicy {
    /// One press of a volume key, in percent.
    pub step_percent: u32,
    /// Attenuation at 1 %: the scale is even in decibels from there to
    /// 0 dB at 100 %. 0 % is silence.
    pub range_db: f32,
    /// Where a device starts, in percent, before the user sets it.
    pub initial_percent: InitialVolume,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitialVolume {
    pub hdmi: u32,
    pub analog: u32,
    pub usb: u32,
    pub bluetooth: u32,
}

impl VolumePolicy {
    /// A device's volume before the user sets one.
    pub fn initial(&self, kind: matte_ipc::OutputKind) -> u32 {
        use matte_ipc::OutputKind::*;
        let i = &self.initial_percent;
        match kind {
            Hdmi => i.hdmi,
            Analog => i.analog,
            Usb => i.usb,
            Bluetooth => i.bluetooth,
        }
    }

    /// A device's volume: the one saved for it, else where its kind starts.
    pub fn percent(&self, saved: Option<u32>, kind: matte_ipc::OutputKind) -> u32 {
        saved.unwrap_or_else(|| self.initial(kind)).min(100)
    }

    /// The factor samples are multiplied by at `percent`.
    pub fn gain(&self, percent: u32) -> f32 {
        match percent.min(100) {
            0 => 0.0,
            p => 10f32.powf(-self.range_db * (100 - p) as f32 / 99.0 / 20.0),
        }
    }

    /// `percent` moved `steps` steps, kept within 0..=100.
    pub fn step(&self, percent: u32, steps: i32) -> u32 {
        (percent as i64 + steps as i64 * self.step_percent as i64).clamp(0, 100) as u32
    }
}

/// Bitstream formats we know how to pass through.
pub const KNOWN_PASSTHROUGH: [&str; 5] = ["ac3", "eac3", "dts", "truehd", "dtshd-ma"];

impl AudioPolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("audio-formats.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        for f in &self.passthrough {
            if !KNOWN_PASSTHROUGH.contains(&f.as_str()) {
                return Err(invalid(path, format!("unknown passthrough format `{f}`")));
            }
        }
        if !self.pcm_rates.contains(&48000) {
            return Err(invalid(
                path,
                "pcm_rates must include 48000 (the resampling target)",
            ));
        }
        if !(2..=8).contains(&self.max_pcm_channels) {
            return Err(invalid(path, "max_pcm_channels must be 2..=8"));
        }
        if self.analog_volume_percent > 100 {
            return Err(invalid(path, "analog_volume_percent must be 0..=100"));
        }
        let v = &self.volume;
        if !(1..=50).contains(&v.step_percent) {
            return Err(invalid(path, "volume.step_percent must be 1..=50"));
        }
        if !(10.0..=96.0).contains(&v.range_db) {
            return Err(invalid(path, "volume.range_db must be 10..=96"));
        }
        let i = v.initial_percent;
        if [i.hdmi, i.analog, i.usb, i.bluetooth]
            .iter()
            .any(|&p| p > 100)
        {
            return Err(invalid(
                path,
                "volume.initial_percent values must be 0..=100",
            ));
        }
        Ok(())
    }
}
