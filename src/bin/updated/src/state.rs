//! `/data/update/state.json`: what outlives a reboot.
//!
//! Both systems read and write it, the older one too after a rollback, so
//! its format only ever gains fields, and unknown fields are kept out of
//! the way rather than refused (no `deny_unknown_fields`; decision 0054).

use crate::slot::Slot;
use matte_release::{Channel, Version};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Persisted {
    #[serde(default)]
    pub channel: Channel,
    /// Written and checked in the other slot, its kernel installed: tried
    /// at the next reboot this service asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<Release>,
    /// A reboot into it was asked for, from the boot `boot_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<Trial>,
    /// Versions whose trial failed: never offered again automatically.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<Version>,
    /// The last of them, until Settings has shown it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_back: Option<Version>,
    /// The last check that reached the registry (seconds since 1970).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub slot: Slot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub version: Version,
    pub slot: Slot,
    /// The version it replaces, for the message if it fails.
    pub from: Version,
    pub boot_id: String,
}

impl Persisted {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("state.json")
    }

    /// The state, or the default when there is none or it can't be read
    /// (logged: a box that forgets is better than one that stops updating).
    pub fn load(dir: &Path) -> Persisted {
        let p = Self::path(dir);
        match std::fs::read(&p) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                log::warn!("{}: {e}; starting afresh", p.display());
                Persisted::default()
            }),
            Err(_) => Persisted::default(),
        }
    }

    /// Written whole: a temporary file, synced, renamed over the old one,
    /// the directory synced.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let _ = std::fs::create_dir_all(dir);
        let p = Self::path(dir);
        let tmp = p.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self).unwrap_or_default())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &p)?;
        std::fs::File::open(dir)?.sync_all()
    }
}

/// This boot's id (`/proc/sys/kernel/random/boot_id`).
pub fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_takes_newer_fields() {
        let dir = std::env::temp_dir().join(format!("matte-updated-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Persisted::load(&dir), Persisted::default());
        let s = Persisted {
            channel: Channel::Beta,
            trial: Some(Trial {
                version: "0.2.1".parse().unwrap(),
                slot: Slot::B,
                from: "0.2.0".parse().unwrap(),
                boot_id: "x".into(),
            }),
            failed: vec!["0.2.0-rc.1".parse().unwrap()],
            ..Default::default()
        };
        s.save(&dir).unwrap();
        assert_eq!(Persisted::load(&dir), s);
        // A newer system's state, with fields this one doesn't know.
        std::fs::write(
            Persisted::path(&dir),
            r#"{"channel":"nightly","failed":["0.3.0"],"later":{"x":1}}"#,
        )
        .unwrap();
        let l = Persisted::load(&dir);
        assert_eq!(l.channel, Channel::Nightly);
        assert_eq!(l.failed.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
