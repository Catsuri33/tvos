//! keymaps/*.toml: physical keys to remote actions.

use super::*;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatPolicy {
    pub delay_ms: u32,
    pub rate_hz: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawKeymap {
    keys: HashMap<String, String>,
    repeat: Option<RepeatPolicy>,
}

/// A mapping from physical key names to actions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Keymap {
    pub keys: HashMap<String, Action>,
    pub repeat: Option<RepeatPolicy>,
}

impl Keymap {
    /// Load `policy/keymaps/<name>.toml`.
    pub fn load(name: &str) -> Result<Self> {
        Self::load_from(&policy_dir().join("keymaps").join(format!("{name}.toml")))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| PolicyError {
            file: path.into(),
            message: e.to_string(),
        })?;
        Self::parse(path, &text)
    }

    pub fn parse(path: &Path, text: &str) -> Result<Self> {
        let raw: RawKeymap = parse(path, text)?;
        let mut keys = HashMap::new();
        for (k, v) in raw.keys {
            let action = Action::from_name(&v)
                .ok_or_else(|| invalid(path, format!("`{k}` maps to unknown action `{v}`")))?;
            keys.insert(k.to_ascii_lowercase(), action);
        }
        if let Some(r) = &raw.repeat {
            if r.rate_hz == 0 || r.rate_hz > 30 {
                return Err(invalid(path, "repeat.rate_hz must be 1..=30"));
            }
        }
        Ok(Self {
            keys,
            repeat: raw.repeat,
        })
    }

    pub fn lookup(&self, key: &str) -> Option<Action> {
        self.keys.get(&key.to_ascii_lowercase()).copied()
    }
}
