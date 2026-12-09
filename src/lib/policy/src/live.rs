//! live.toml: Live TV, what timeshift may keep (decision 0034).

use super::*;

/// Live TV (decision 0034): `live.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LivePolicy {
    #[serde(default)]
    pub timeshift: TimeshiftPolicy,
}

/// Where a paused channel is kept, and how much of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeshiftStore {
    Ram,
    Disk,
    /// Live TV can't be paused.
    Off,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeshiftPolicy {
    pub store: TimeshiftStore,
    /// The most kept, whatever the store.
    pub max_minutes: u64,
    /// RAM: at most this much (MiB)…
    pub max_ram_mb: u64,
    /// …and never more than this share of the memory available when a
    /// channel starts.
    pub max_ram_share: f64,
    /// Disk: in this folder, at most this much (MiB), leaving this much
    /// free on its partition.
    pub disk_dir: PathBuf,
    pub max_disk_mb: u64,
    pub min_free_mb: u64,
}

impl Default for TimeshiftPolicy {
    fn default() -> Self {
        Self {
            store: TimeshiftStore::Ram,
            max_minutes: 30,
            max_ram_mb: 512,
            max_ram_share: 0.25,
            disk_dir: PathBuf::from("/data/timeshift"),
            max_disk_mb: 8192,
            min_free_mb: 2048,
        }
    }
}

/// Below this, keeping a channel isn't worth it (a few seconds of HD).
pub(crate) const TIMESHIFT_MIN_BYTES: u64 = 16 << 20;

impl TimeshiftPolicy {
    /// Bytes kept in memory, with `available` bytes of memory free; None:
    /// too little to bother.
    pub fn ram_bytes(&self, available: u64) -> Option<u64> {
        let share = (available as f64 * self.max_ram_share) as u64;
        let b = (self.max_ram_mb << 20).min(share);
        (b >= TIMESHIFT_MIN_BYTES).then_some(b)
    }

    /// Bytes kept on disk, with `free` bytes free on its partition; None:
    /// too little room.
    pub fn disk_bytes(&self, free: u64) -> Option<u64> {
        let b = (self.max_disk_mb << 20).min(free.saturating_sub(self.min_free_mb << 20));
        (b >= TIMESHIFT_MIN_BYTES).then_some(b)
    }
}

impl LivePolicy {
    /// The file, or the defaults (RAM) without one.
    pub fn load() -> Result<Self> {
        let path = policy_dir().join("live.toml");
        if !path.exists() {
            return Ok(Self {
                timeshift: TimeshiftPolicy::default(),
            });
        }
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    pub fn parse(path: &Path, text: &str) -> Result<Self> {
        let p: Self = parse(path, text)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        let t = &self.timeshift;
        if !(1..=24 * 60).contains(&t.max_minutes) {
            return Err(invalid(
                path,
                "timeshift.max_minutes must be between 1 and 1440",
            ));
        }
        if !(t.max_ram_share > 0.0 && t.max_ram_share <= 0.9) {
            return Err(invalid(
                path,
                "timeshift.max_ram_share must be above 0 and at most 0.9",
            ));
        }
        if !t.disk_dir.is_absolute() {
            return Err(invalid(path, "timeshift.disk_dir must be an absolute path"));
        }
        Ok(())
    }
}
