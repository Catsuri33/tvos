//! The keys appd checks apps with (decision 0036): each repository's, as
//! the app store that installs from it (or `matte-appctl --repo`) last
//! handed them over, kept per installer (decision 0060) in
//! `<root>/keys.json` so launches work offline.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use matte_app_trust::repo::Keyring;
use matte_app_trust::{self as trust, PublicKey};
use matte_appstore::db::FIRST_INSTALLER;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keys {
    /// Before decision 0060: the App Store's, moved into `installers` when
    /// read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    repositories: BTreeMap<String, Keyring>,
    /// Installer (the app store that handed them over, or `system`) →
    /// repository (its URL or file) → what it lists. An installer's apps
    /// are checked with its own keys only (decision 0060).
    #[serde(default)]
    installers: BTreeMap<String, BTreeMap<String, Keyring>>,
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
        let old = std::mem::take(&mut k.repositories);
        if !old.is_empty() {
            k.installers
                .entry(FIRST_INSTALLER.to_string())
                .or_default()
                .extend(old);
            if let Err(e) = k.save() {
                log::warn!("{}: {e}", path.display());
            }
        }
        k
    }

    fn save(&self) -> Result<(), String> {
        let b = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        matte_appstore::db::write_atomic(&self.path, &b).map_err(|e| e.to_string())
    }

    fn of(&self, installer: &str) -> impl Iterator<Item = (&String, &Keyring)> {
        self.installers.get(installer).into_iter().flatten()
    }

    /// A repository's file, read again (format 2 keys; format 1: none),
    /// for `installer`'s installs.
    pub fn set(&mut self, installer: &str, repository: &str, text: &str) -> Result<(), String> {
        let ring = trust::repo::parse(text)?;
        for s in &ring.skipped {
            log::warn!("{installer}: {repository}: {s}");
        }
        self.installers
            .entry(installer.to_string())
            .or_default()
            .insert(repository.to_string(), ring);
        self.save()
    }

    /// The repository of `installer` that lists `id` published at the OCI
    /// repository `reference` points into. Trust follows the repository
    /// entry: an artifact from elsewhere has no keys.
    pub fn repository_for(&self, installer: &str, id: &str, reference: &str) -> Option<String> {
        let repo_part = reference
            .split('@')
            .next()
            .unwrap_or(reference)
            .rsplit_once(':')
            .filter(|(_, tag)| !tag.contains('/'))
            .map(|(r, _)| r)
            .unwrap_or(reference.split('@').next().unwrap_or(reference));
        self.of(installer)
            .find(|(_, ring)| ring.apps.get(id).is_some_and(|a| a.oci == repo_part))
            .map(|(name, _)| name.clone())
    }

    /// The usable keys of `id` in `installer`'s `repository`; none
    /// elsewhere.
    pub fn usable(
        &self,
        installer: &str,
        repository: Option<&str>,
        id: &str,
    ) -> Result<Vec<PublicKey>, trust::Error> {
        match repository.and_then(|r| self.installers.get(installer)?.get(r)) {
            Some(ring) => ring.usable(id),
            None => Err(trust::Error::NoKey(id.to_string())),
        }
    }

    /// For an install from a local OCI layout (development): any of
    /// `installer`'s repositories listing the id. Registries always go
    /// through `repository_for`.
    pub fn any_listing(&self, installer: &str, id: &str) -> Option<String> {
        self.of(installer)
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
        let s = "matte.store";
        keys.set(s, "o/repo", &text).unwrap();
        assert_eq!(
            keys.repository_for(s, "com.a.app", "ghcr.io/o/a:1.0.0")
                .as_deref(),
            Some("o/repo")
        );
        assert_eq!(
            keys.repository_for(s, "com.a.app", "ghcr.io/o/a@sha256:00")
                .as_deref(),
            Some("o/repo")
        );
        assert_eq!(
            keys.repository_for(s, "com.a.app", "ghcr.io/evil/a:1.0.0"),
            None
        );
        assert_eq!(keys.repository_for(s, "com.b.app", "ghcr.io/o/a:1.0.0"), None);
        assert!(keys.usable(s, Some("o/repo"), "com.a.app").is_ok());
        assert!(keys.usable(s, None, "com.a.app").is_err());
        // Another store's installs don't see them.
        assert_eq!(
            keys.repository_for("com.other.store", "com.a.app", "ghcr.io/o/a:1.0.0"),
            None
        );
        assert!(keys.usable("com.other.store", Some("o/repo"), "com.a.app").is_err());
        // Kept across restarts.
        let again = Keys::load(&dir.join("keys.json"));
        assert!(again.usable(s, Some("o/repo"), "com.a.app").is_ok());
    }

    #[test]
    fn keys_from_before_installers_are_the_stores() {
        let dir = std::env::temp_dir().join(format!("matte-appd-keys-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = KeyPair::generate();
        let text = format!(
            "format = 2\nname = \"t\"\n[[apps]]\nid = \"com.a.app\"\noci = \"ghcr.io/o/a\"\nkeys = [{{ id = \"k\", pem = \"\"\"\n{}\"\"\" }}]\n",
            k.public_pem()
        );
        let ring = trust::repo::parse(&text).unwrap();
        let old = serde_json::json!({ "repositories": { "o/repo": ring } });
        std::fs::write(dir.join("keys.json"), old.to_string()).unwrap();
        let keys = Keys::load(&dir.join("keys.json"));
        assert!(keys.usable(FIRST_INSTALLER, Some("o/repo"), "com.a.app").is_ok());
    }
}
