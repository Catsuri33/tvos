//! search.toml: the system's search (decision 0047).

use super::*;

/// The system's search (decision 0047): `search.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchPolicy {
    /// Nothing is looked for below this many characters.
    pub min_chars: usize,
    /// How long after the last key the apps are asked, in ms.
    pub debounce_ms: u64,
    /// How long an app has to answer, in ms.
    pub timeout_ms: u64,
    /// The most titles shown from one app.
    pub max_results: usize,
    /// The most apps asked at once; the others wait for their turn.
    pub parallel: usize,
}

impl Default for SearchPolicy {
    fn default() -> Self {
        Self {
            min_chars: 2,
            debounce_ms: 300,
            timeout_ms: 5000,
            max_results: 20,
            parallel: 4,
        }
    }
}

impl SearchPolicy {
    /// The file, or the defaults without one.
    pub fn load() -> Result<Self> {
        let path = policy_dir().join("search.toml");
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let p: Self = load(path)?;
        p.validate(path)?;
        Ok(p)
    }

    fn validate(&self, path: &Path) -> Result<()> {
        if self.min_chars == 0 || self.timeout_ms == 0 || self.parallel == 0 {
            return Err(invalid(
                path,
                "`min_chars`, `timeout_ms` and `parallel` must be at least 1",
            ));
        }
        // What an app may send at once (the shell's content limits).
        if !(1..=40).contains(&self.max_results) {
            return Err(invalid(path, "`max_results` must be 1 to 40"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_policy_is_valid_and_checked() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../policy");
        let p = SearchPolicy::load_from(&repo.join("search.toml")).unwrap();
        assert_eq!(p, SearchPolicy::default(), "the defaults are the file's");
        for bad in [
            SearchPolicy {
                parallel: 0,
                ..p.clone()
            },
            SearchPolicy {
                max_results: 41,
                ..p.clone()
            },
            SearchPolicy { min_chars: 0, ..p },
        ] {
            assert!(bad.validate(Path::new("search.toml")).is_err(), "{bad:?}");
        }
    }
}
