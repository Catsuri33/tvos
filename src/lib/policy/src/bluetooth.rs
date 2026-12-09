//! bluetooth.toml: codecs and profiles.

use super::*;

/// A2DP codecs this image builds bluez-alsa with, as bluez-alsa spells them.
pub const BT_CODECS: &[&str] = &[
    "SBC",
    "AAC",
    "aptX",
    "aptX-HD",
    "LDAC",
    "FastStream",
    "Opus",
];
/// Profiles bluez-alsa can offer here.
pub const BT_PROFILES: &[&str] = &["a2dp-source", "a2dp-sink", "hfp-ag", "hsp-ag"];

/// Bluetooth audio: codecs, their order for Auto, LDAC's bit rate, the
/// profiles bluez-alsa offers (`bluetooth.toml`, decision 0021).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothPolicy {
    /// In the order Auto prefers them; SBC always on.
    pub codecs: Vec<String>,
    pub ldac_quality: LdacQuality,
    pub profiles: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LdacQuality {
    Adaptive,
    High,
    Standard,
    Mobile,
}

impl BluetoothPolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("bluetooth.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let mut p: Self = load(path)?;
        p.validate(path)?;
        // Every A2DP device takes SBC: on, last if not placed.
        if !p.codecs.iter().any(|c| c == "SBC") {
            p.codecs.push("SBC".into());
        }
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        for c in &self.codecs {
            if !BT_CODECS.contains(&c.as_str()) {
                return Err(invalid(
                    path,
                    format!("unknown codec `{c}` (known: {})", BT_CODECS.join(", ")),
                ));
            }
        }
        for p in &self.profiles {
            if !BT_PROFILES.contains(&p.as_str()) {
                return Err(invalid(
                    path,
                    format!("unknown profile `{p}` (known: {})", BT_PROFILES.join(", ")),
                ));
            }
        }
        if !self.profiles.iter().any(|p| p == "a2dp-source") {
            return Err(invalid(
                path,
                "profiles must include a2dp-source (headphones and speakers)",
            ));
        }
        Ok(())
    }

    /// The codec Auto picks among those a device takes (`available`).
    pub fn auto_codec<'a>(&self, available: &'a [String]) -> Option<&'a String> {
        self.codecs
            .iter()
            .take_while(|c| *c != "SBC")
            .chain(std::iter::once(&"SBC".to_string()))
            .find_map(|c| available.iter().find(|a| a.eq_ignore_ascii_case(c)))
    }

    /// bluez-alsa's arguments for these codecs, LDAC rate and profiles
    /// (`-p` left out when `profiles` is false: the caller gives its own).
    /// `built`: the codecs this bluealsa has (`bluealsa --help`); one the
    /// policy lists that it lacks is left out, never passed (bluealsa
    /// refuses to start on a codec it doesn't know).
    pub fn bluealsa_args(&self, profiles: bool, built: &[String]) -> Vec<String> {
        let has = |c: &str| built.iter().any(|b| b.eq_ignore_ascii_case(c));
        let mut a = Vec::new();
        if profiles {
            for p in &self.profiles {
                a.extend(["-p".to_string(), p.clone()]);
            }
        }
        // bluez-alsa turns AAC on by itself; every other one is off unless
        // named. SBC can't be turned off.
        for c in BT_CODECS.iter().filter(|c| **c != "SBC" && has(c)) {
            let on = self.codecs.iter().any(|x| x == c);
            match (on, *c) {
                (true, _) => a.extend(["-c".to_string(), c.to_string()]),
                (false, "AAC") => a.extend(["-c".to_string(), "-AAC".to_string()]),
                (false, _) => {}
            }
        }
        if self.codecs.iter().any(|c| c == "LDAC") && has("LDAC") {
            let q = match self.ldac_quality {
                LdacQuality::Adaptive => {
                    a.push("--ldac-abr".into());
                    "high"
                }
                LdacQuality::High => "high",
                LdacQuality::Standard => "standard",
                LdacQuality::Mobile => "mobile",
            };
            a.push(format!("--ldac-quality={q}"));
        }
        a
    }
}
