//! The keys appd checks apps with (decision 0036): each repository's, as
//! the App Store (or `matte-appctl --repo`) last handed them over, kept in
//! `<root>/keys.json` so launches work offline.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use matte_app_trust::repo::Keyring;
use matte_app_trust::{self as trust, PublicKey};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keys {
    /// Repository (its URL or file) → what it lists.
    pub repositories: BTreeMap<String, Keyring>,
    #[serde(skip)]
    path: PathBuf,
}

impl Keys {
    pub fn load(path: &Path) -> Keys {
        let mut k: Keys = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        k.path = path.to_path_buf();
        k
    }

    fn save(&self) -> Result<(), String> {
        let b = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        matte_appstore::db::write_atomic(&self.path, &b).map_err(|e| e.to_string())
    }

    /// A repository's file, read again (format 2 keys; format 1: none).
    pub fn set(&mut self, repository: &str, text: &str) -> Result<(), String> {
        let ring = trust::repo::parse(text)?;
        for s in &ring.skipped {
            log::warn!("{repository}: {s}");
        }
        self.repositories.insert(repository.to_string(), ring);
        self.save()
    }

    /// The repository that lists `id` published at the OCI repository
    /// `reference` points into. Trust follows the repository entry: an
    /// artifact from elsewhere has no keys.
    pub fn repository_for(&self, id: &str, reference: &str) -> Option<String> {
        let repo_part = reference
            .split('@')
            .next()
            .unwrap_or(reference)
            .rsplit_once(':')
            .filter(|(_, tag)| !tag.contains('/'))
            .map(|(r, _)| r)
            .unwrap_or(reference.split('@').next().unwrap_or(reference));
        self.repositories
            .iter()
            .find(|(_, ring)| ring.apps.get(id).is_some_and(|a| a.oci == repo_part))
            .map(|(name, _)| name.clone())
    }

    /// The usable keys of `id` in `repository`; none elsewhere.
    pub fn usable(
        &self,
        repository: Option<&str>,
        id: &str,
    ) -> Result<Vec<PublicKey>, trust::Error> {
        match repository.and_then(|r| self.repositories.get(r)) {
            Some(ring) => ring.usable(id),
            None => Err(trust::Error::NoKey(id.to_string())),
        }
    }

    /// For an install from a local OCI layout (development): any repository
    /// listing the id. Registries always go through `repository_for`.
    pub fn any_listing(&self, id: &str) -> Option<String> {
        self.repositories
            .iter()
            .find(|(_, r)| r.apps.contains_key(id))
            .map(|(n, _)| n.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matte_app_trust::sign::KeyPair;

    #[test]
    fn keys_follow_the_repository_entry() {
        let dir = std::env::temp_dir().join(format!("matte-appd-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = KeyPair::generate();
        let text = format!(
            "format = 2\nname = \"t\"\n[[apps]]\nid = \"com.a.app\"\noci = \"ghcr.io/o/a\"\nkeys = [{{ id = \"k\", pem = \"\"\"\n{}\"\"\" }}]\n",
            k.public_pem()
        );
        let mut keys = Keys::load(&dir.join("keys.json"));
        keys.set("o/repo", &text).unwrap();
        assert_eq!(
            keys.repository_for("com.a.app", "ghcr.io/o/a:1.0.0")
                .as_deref(),
            Some("o/repo")
        );
        assert_eq!(
            keys.repository_for("com.a.app", "ghcr.io/o/a@sha256:00")
                .as_deref(),
            Some("o/repo")
        );
        assert_eq!(
            keys.repository_for("com.a.app", "ghcr.io/evil/a:1.0.0"),
            None
        );
        assert_eq!(keys.repository_for("com.b.app", "ghcr.io/o/a:1.0.0"), None);
        assert!(keys.usable(Some("o/repo"), "com.a.app").is_ok());
        assert!(keys.usable(None, "com.a.app").is_err());
        // Kept across restarts.
        let again = Keys::load(&dir.join("keys.json"));
        assert!(again.usable(Some("o/repo"), "com.a.app").is_ok());
    }
}
