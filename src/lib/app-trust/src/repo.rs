//! The keys a repository file (`matte-repo.toml`, format 2, decision 0036)
//! lists for its apps.
//!
//! Only `format`, and each `[[apps]]` entry's `id`, `oci` and `keys` are
//! read here; the App Store checks the rest of the file. An entry whose
//! keys can't be read is left out with its reason, as the store does with
//! any bad entry, so one bad key never lets another app's key stand in.

use super::*;
use std::collections::BTreeMap;

/// The format with keys.
pub const FORMAT: i64 = 2;

/// One app's signing information.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppKeys {
    /// The OCI repository it is published to (`ghcr.io/owner/app`).
    pub oci: String,
    pub keys: Vec<RepoKey>,
}

/// What a repository says about signing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyring {
    pub apps: BTreeMap<String, AppKeys>,
    /// Entries left out, with why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

impl Keyring {
    /// The keys that may verify `id`: never another app's.
    pub fn usable(&self, id: &str) -> Result<Vec<PublicKey>, Error> {
        match self.apps.get(id) {
            Some(a) => usable_keys(id, &a.keys),
            None => Err(Error::NoKey(id.to_string())),
        }
    }
}

#[derive(Deserialize)]
struct Entry {
    id: Option<String>,
    oci: Option<String>,
    #[serde(default)]
    keys: Option<toml::Value>,
}

/// Read the keys of a repository file. Format 1 files have none.
pub fn parse(text: &str) -> Result<Keyring, String> {
    let table: toml::Table = toml::from_str(text)
        .map_err(|e| format!("it isn't a repository file ({})", e.message()))?;
    let format = table.get("format").and_then(|f| f.as_integer());
    match format {
        Some(1) => return Ok(Keyring::default()),
        Some(FORMAT) => {}
        Some(f) => return Err(format!("format {f} isn't one this version of Matte reads")),
        None => return Err("it isn't a repository file (no format)".into()),
    }
    let mut out = Keyring::default();
    let apps = match table.get("apps") {
        Some(toml::Value::Array(a)) => a.clone(),
        None => Vec::new(),
        Some(_) => return Err("`apps` isn't a list".into()),
    };
    for (n, v) in apps.into_iter().enumerate() {
        let Ok(e) = v.try_into::<Entry>() else {
            out.skipped.push(format!("entry {}: can't be read", n + 1));
            continue;
        };
        let label = e.id.clone().unwrap_or_else(|| format!("entry {}", n + 1));
        let (Some(id), Some(oci)) = (e.id, e.oci) else {
            // Not an OCI app (format 1 style entry): nothing to sign.
            continue;
        };
        if out.apps.contains_key(&id) {
            // Listed twice: neither is trusted.
            out.apps.remove(&id);
            out.skipped.push(format!("{label}: listed twice"));
            continue;
        }
        let keys: Result<Vec<RepoKey>, String> = match e.keys {
            Some(k) => k
                .try_into()
                .map_err(|e: toml::de::Error| e.message().to_string()),
            None => Err("no keys".into()),
        };
        let keys = match keys {
            Ok(k) => k,
            Err(e) => {
                out.skipped.push(format!("{label}: {e}"));
                continue;
            }
        };
        if let Some(bad) = keys
            .iter()
            .find_map(|k| PublicKey::from_pem(&k.id, &k.pem).err())
        {
            out.skipped.push(format!("{label}: {bad}"));
            continue;
        }
        if keys.iter().all(|k| k.revoked) {
            out.skipped.push(format!("{label}: every key is revoked"));
            continue;
        }
        if !oci_reference(&oci) {
            out.skipped.push(format!(
                "{label}: `oci` {oci:?} isn't a registry/repository"
            ));
            continue;
        }
        out.apps.insert(id, AppKeys { oci, keys });
    }
    Ok(out)
}

/// `host[:port]/path`, lowercase, no tag or digest: the repository only.
fn oci_reference(s: &str) -> bool {
    let Some((host, path)) = s.split_once('/') else {
        return false;
    };
    !host.is_empty()
        && host.contains(['.', ':'])
        && !path.is_empty()
        && !s.contains(['@', ' '])
        && !path.contains(':')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._/:".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sign::KeyPair;

    fn file(entries: &str) -> String {
        format!("format = 2\nname = \"Test\"\n{entries}")
    }

    fn entry(id: &str, keys: &[(&str, &KeyPair, bool)]) -> String {
        let mut s = format!(
            "[[apps]]\nid = \"{id}\"\nsource = \"github:o/r\"\noci = \"ghcr.io/o/{id}\"\nkeys = ["
        );
        for (kid, k, revoked) in keys {
            s += &format!(
                "{{ id = \"{kid}\", revoked = {revoked}, pem = \"\"\"\n{}\"\"\" }},",
                k.public_pem()
            );
        }
        s + "]\n"
    }

    #[test]
    fn reads_keys_per_app() {
        let a = KeyPair::generate();
        let b = KeyPair::generate();
        let text = file(
            &(entry("com.a.app", &[("k", &a, false)])
                + &entry("com.b.app", &[("old", &a, true), ("new", &b, false)])),
        );
        let ring = parse(&text).unwrap();
        assert_eq!(ring.apps.len(), 2, "{:?}", ring.skipped);
        assert_eq!(ring.usable("com.a.app").unwrap().len(), 1);
        let bk = ring.usable("com.b.app").unwrap();
        assert_eq!(bk.len(), 1);
        assert_eq!(bk[0].id, "new");
        assert!(matches!(ring.usable("com.c.app"), Err(Error::NoKey(_))));
    }

    #[test]
    fn bad_entries_are_skipped_alone() {
        let a = KeyPair::generate();
        let text = file(
            &(entry("com.a.app", &[("k", &a, false)])
                + "[[apps]]\nid = \"com.bad.app\"\noci = \"ghcr.io/o/bad\"\nkeys = [{ id = \"k\", pem = \"garbage\" }]\n"
                + "[[apps]]\nid = \"com.nokeys.app\"\noci = \"ghcr.io/o/x\"\n"
                + &entry("com.revoked.app", &[("k", &a, true)])
                + "[[apps]]\nid = \"com.old.app\"\nsource = \"github:o/r\"\n"),
        );
        let ring = parse(&text).unwrap();
        assert_eq!(ring.apps.keys().collect::<Vec<_>>(), vec!["com.a.app"]);
        assert_eq!(ring.skipped.len(), 3, "{:?}", ring.skipped);
    }

    #[test]
    fn twice_listed_trusts_neither() {
        let a = KeyPair::generate();
        let b = KeyPair::generate();
        let text = file(
            &(entry("com.a.app", &[("k", &a, false)]) + &entry("com.a.app", &[("k", &b, false)])),
        );
        let ring = parse(&text).unwrap();
        assert!(ring.apps.is_empty());
    }

    #[test]
    fn format_one_has_no_keys_and_three_is_refused() {
        assert!(parse("format = 1\nname = \"x\"").unwrap().apps.is_empty());
        assert!(parse("format = 3\nname = \"x\"").is_err());
    }

    #[test]
    fn oci_references() {
        assert!(oci_reference("ghcr.io/dimmarr/tvos-jellyfin"));
        assert!(oci_reference("127.0.0.1:5000/a/b"));
        assert!(!oci_reference("ghcr.io/a/b:1.0"));
        assert!(!oci_reference("ghcr.io/a/b@sha256:00"));
        assert!(!oci_reference("dimmarr/jellyfin"));
        assert!(!oci_reference("ghcr.io/A/b"));
    }
}
