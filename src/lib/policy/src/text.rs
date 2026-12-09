//! keymaps/text*.toml: keyboard keys to text, per layout.

use super::*;

/// Characters per key: plain, shifted, and optional AltGr levels.
#[derive(Debug, Clone, PartialEq)]
pub struct TextMap {
    pub keys: HashMap<String, Vec<char>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawTextMap {
    keys: HashMap<String, Vec<String>>,
}

impl TextMap {
    pub fn load(name: &str) -> Result<Self> {
        Self::load_from(&policy_dir().join("keymaps").join(format!("{name}.toml")))
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let raw: RawTextMap = load(path)?;
        let mut keys = HashMap::new();
        for (key, levels) in raw.keys {
            if !(2..=4).contains(&levels.len()) {
                return Err(invalid(
                    path,
                    format!("`{key}` needs two to four character levels"),
                ));
            }
            let chars = levels
                .iter()
                .map(|s| {
                    let mut chars = s.chars();
                    match (chars.next(), chars.next()) {
                        (Some(ch), None) => Ok(ch),
                        _ => Err(invalid(
                            path,
                            format!("`{key}`: {s:?} is not one character"),
                        )),
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            keys.insert(key.to_ascii_lowercase(), chars);
        }
        Ok(Self { keys })
    }

    pub fn lookup(&self, key: &str, shift: bool) -> Option<char> {
        self.character(key, shift, false)
    }

    pub fn character(&self, key: &str, shift: bool, alt_gr: bool) -> Option<char> {
        let chars = self.keys.get(&key.to_ascii_lowercase())?;
        let level = usize::from(shift) + if alt_gr { 2 } else { 0 };
        chars.get(level).or_else(|| chars.get(level & !1)).copied()
    }
}
