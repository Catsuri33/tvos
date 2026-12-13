//! appd's database (decision 0038): one JSON file, written whole to a
//! temporary file, synced, then renamed. One writer: appd.

use crate::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

/// The first uid given to an app (decision 0037). Never reused.
pub const UID_BASE: u32 = 200_000;
/// The last one: 2^31 - 1 stays clear of the overflow uid.
pub const UID_LAST: u32 = 2_000_000_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Db {
    pub format: u32,
    /// Every app id that was ever installed keeps its uids here, even after
    /// it is removed, so a uid never changes hands. Two per app (decision
    /// 0037): this one is root inside its user namespace (owns nothing,
    /// never has a capability), the next one is the app's own (1000
    /// inside, owner of its data).
    pub uids: BTreeMap<String, u32>,
    pub next_uid: u32,
    pub apps: BTreeMap<String, AppRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppRecord {
    /// The OCI reference it was installed from (repository, no tag).
    pub source: String,
    /// The repository whose keys it is checked with.
    #[serde(default)]
    pub repository: Option<String>,
    /// The app that asked for it to be installed (decision 0060): the only
    /// one, besides the system, that may update or uninstall it, and whose
    /// keys check it. `None`: installed before appd kept it, by the App
    /// Store ([`AppRecord::installer`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_by: Option<String>,
    pub versions: BTreeMap<String, VersionRecord>,
    /// The version launched; `current` on disk is the truth, this follows.
    pub current: String,
    /// The version before an update, until the update passed its first
    /// launch (decision 0038). Rolled back to if it doesn't.
    #[serde(default)]
    pub previous: Option<String>,
    /// The current version hasn't sent Ready on a launch yet.
    #[serde(default)]
    pub unproven: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRecord {
    /// The OCI manifest's digest.
    pub digest: String,
    /// `payload.erofs`'s fs-verity digest; `None` only where the
    /// filesystem has no fs-verity and policy allows that (tests).
    pub verity: Option<String>,
    pub installed_at: u64,
}

pub const FORMAT: u32 = 1;

/// Who installed the apps whose record says nothing: the App Store, the
/// only installer before decision 0060.
pub const FIRST_INSTALLER: &str = "matte.store";

impl AppRecord {
    /// The app that installed it.
    pub fn installer(&self) -> &str {
        self.installed_by.as_deref().unwrap_or(FIRST_INSTALLER)
    }
}

impl Db {
    pub fn load(path: &Path) -> Result<Db, Error> {
        match std::fs::read(path) {
            Ok(b) => {
                let db: Db = serde_json::from_slice(&b)
                    .map_err(|e| Error::Io(format!("{}: {e}", path.display())))?;
                if db.format != FORMAT {
                    return Err(Error::Io(format!(
                        "{}: format {}, not {FORMAT}",
                        path.display(),
                        db.format
                    )));
                }
                Ok(db)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Db {
                format: FORMAT,
                next_uid: UID_BASE,
                ..Default::default()
            }),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| Error::Io(e.to_string()))?;
        write_atomic(path, &bytes)
    }

    /// The app's own uid, its pair given now if it never had one.
    pub fn uid(&mut self, id: &str) -> Result<u32, Error> {
        Ok(self.root_uid(id)? + 1)
    }

    /// The host uid of root inside the app's user namespace.
    pub fn root_uid(&mut self, id: &str) -> Result<u32, Error> {
        if let Some(u) = self.uids.get(id) {
            return Ok(*u);
        }
        if self.next_uid < UID_BASE {
            self.next_uid = UID_BASE;
        }
        if self.next_uid > UID_LAST {
            return Err(Error::State("no uid left".into()));
        }
        let u = self.next_uid;
        self.next_uid += 2;
        self.uids.insert(id.to_string(), u);
        Ok(u)
    }
}

/// Write a file whole: temporary file, fsync, rename, fsync the folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("db")
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    sync_dir(dir)
}

pub fn sync_dir(dir: &Path) -> Result<(), Error> {
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uids_are_never_reused() {
        let mut db = Db::load(Path::new("/nonexistent/db.json")).unwrap();
        let a = db.uid("a.b").unwrap();
        let b = db.uid("c.d").unwrap();
        assert_eq!(a, UID_BASE + 1);
        assert_eq!(db.root_uid("a.b").unwrap(), UID_BASE);
        assert_eq!(b, UID_BASE + 3);
        assert_eq!(db.uid("a.b").unwrap(), a);
        db.apps.remove("a.b");
        assert_eq!(db.uid("e.f").unwrap(), UID_BASE + 5);
    }

    #[test]
    fn round_trip() {
        let dir = crate::tests::tempdir("db");
        let p = dir.join("db.json");
        let mut db = Db::load(&p).unwrap();
        db.uid("a.b").unwrap();
        db.save(&p).unwrap();
        assert_eq!(Db::load(&p).unwrap(), db);
    }
}
