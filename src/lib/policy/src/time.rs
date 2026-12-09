//! time.toml: the clock.

use super::*;

/// time.toml: the servers asked for the time (decision 0035), in order,
/// "host" or "host:port".
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimePolicy {
    pub servers: Vec<String>,
}

impl TimePolicy {
    pub fn load() -> Result<Self> {
        Self::load_from(&policy_dir().join("time.toml"))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        load(path)
    }
}
