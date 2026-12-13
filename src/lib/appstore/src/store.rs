//! Installed apps on disk (decision 0038): install, update, roll back,
//! remove, clear data, and the checks before a launch.
//!
//! ```text
//! <root>/db.json
//! <root>/apps/<id>/current -> versions/<version>
//! <root>/apps/<id>/versions/<version>/{oci-manifest.json, cosign-signature.json,
//!                                       manifest.json, payload.erofs}
//! <root>/apps/<id>/{data,cache}/
//! <root>/tmp/
//! ```
//!
//! Crash safety: a version is complete in `tmp/` before it is renamed
//! into `versions/`; `current` is swapped with a rename; `db.json` is
//! written last, and [`Store::open`] makes the database agree with the
//! disk again (the disk wins).

use crate::db::{self, AppRecord, Db, VersionRecord};
use crate::head::{self, Head};
use crate::{fsx, unpack, Error};
use std::path::{Path, PathBuf};
use matte_app_manifest as am;
use matte_app_trust::{self as trust, PublicKey, SignatureArtifact};
use matte_oci::Source;

pub const OCI_MANIFEST: &str = "oci-manifest.json";
pub const SIGNATURE: &str = "cosign-signature.json";
pub const MANIFEST: &str = "manifest.json";
pub const PAYLOAD: &str = "payload.erofs";
/// The banner layer, as it came (a PNG), when the artifact has one.
pub const BANNER: &str = "banner.png";

/// Turns a downloaded payload blob into an erofs image.
pub trait Converter {
    fn convert(&self, blob: &Path, image: &Path) -> Result<unpack::Stats, Error>;
}

/// The checked tar piped into `mkfs.erofs --tar=f`, in this process.
/// appd runs it inside its unpack worker (decision 0038).
pub struct MkfsErofs {
    pub mkfs: PathBuf,
    pub limits: unpack::Limits,
}

impl Converter for MkfsErofs {
    fn convert(&self, blob: &Path, image: &Path) -> Result<unpack::Stats, Error> {
        use std::process::{Command, Stdio};
        let mut child = Command::new(&self.mkfs)
            .args(["--tar=f", "-T0", "--all-root", "--quiet"])
            .arg(image)
            .arg("/proc/self/fd/0")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::Io(format!("{}: {e}", self.mkfs.display())))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::Io("no stdin".into()))?;
        let blob = std::io::BufReader::new(std::fs::File::open(blob)?);
        let r = unpack::convert(blob, std::io::BufWriter::new(stdin), self.limits);
        let out = child.wait_with_output()?;
        let stats = r?;
        if !out.status.success() {
            return Err(Error::Payload(format!(
                "mkfs.erofs: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(stats)
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    /// Refuse to install or launch without fs-verity (the box: true).
    pub require_verity: bool,
    /// chown data/cache to the app's uid, project quotas (root only).
    pub as_root: bool,
    /// Limits of data/ and cache/, in bytes (decision 0038's defaults).
    pub data_quota: u64,
    pub cache_quota: u64,
    /// Ids no installed app can take (system apps).
    pub reserved_ids: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            require_verity: true,
            as_root: true,
            data_quota: 512 * 1024 * 1024,
            cache_quota: 1024 * 1024 * 1024,
            reserved_ids: Vec::new(),
        }
    }
}

pub struct Store {
    root: PathBuf,
    pub db: Db,
    pub policy: Policy,
}

/// What a launch needs, checked.
#[derive(Debug, Clone)]
pub struct Launchable {
    pub id: String,
    pub version: String,
    pub manifest: am::Manifest,
    pub image: PathBuf,
    /// The app's own host uid (1000 inside).
    pub uid: u32,
    /// The host uid of root inside its user namespace.
    pub root_uid: u32,
    pub data: PathBuf,
    pub cache: PathBuf,
    /// The version's first launch after an update: it must send Ready.
    pub unproven: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    New {
        id: String,
        version: String,
    },
    Updated {
        id: String,
        from: String,
        to: String,
    },
    /// That exact artifact is already the current version.
    Unchanged {
        id: String,
        version: String,
    },
}

fn sanitize(id: &str) -> Result<&str, Error> {
    // Ids go into paths: only what the manifest rules allow.
    if am::valid_id(id) {
        Ok(id)
    } else {
        Err(Error::State(format!("{id:?} isn't an app id")))
    }
}

impl Store {
    /// Open (or create) the store at `root`, and make the database agree
    /// with the disk after a crash.
    pub fn open(root: &Path, policy: Policy) -> Result<Store, Error> {
        std::fs::create_dir_all(root.join("apps"))?;
        let tmp = root.join("tmp");
        if tmp.exists() {
            std::fs::remove_dir_all(&tmp)?;
        }
        std::fs::create_dir_all(&tmp)?;
        let db = Db::load(&root.join("db.json"))?;
        let mut s = Store {
            root: root.to_path_buf(),
            db,
            policy,
        };
        s.reconcile()?;
        Ok(s)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn app_dir(&self, id: &str) -> PathBuf {
        self.root.join("apps").join(id)
    }

    fn version_dir(&self, id: &str, version: &str) -> PathBuf {
        self.app_dir(id).join("versions").join(version)
    }

    fn save(&self) -> Result<(), Error> {
        self.db.save(&self.root.join("db.json"))
    }

    /// The version `current` points to on disk.
    fn current_on_disk(&self, id: &str) -> Option<String> {
        let t = std::fs::read_link(self.app_dir(id).join("current")).ok()?;
        let v = t.strip_prefix("versions").ok()?.to_str()?.to_string();
        am::parse_version(&v).map(|_| v)
    }

    /// The disk wins: a `current` the database doesn't know (a crash after
    /// the swap) is adopted; versions nobody points to are deleted; an app
    /// folder with no `current` is a crashed first install, deleted.
    fn reconcile(&mut self) -> Result<(), Error> {
        let mut changed = false;
        let dirs: Vec<String> = std::fs::read_dir(self.root.join("apps"))?
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        for id in dirs {
            if !am::valid_id(&id) {
                continue;
            }
            let Some(cur) = self.current_on_disk(&id) else {
                log::warn!("{id}: no current version, removing what was left");
                std::fs::remove_dir_all(self.app_dir(&id))?;
                if self.db.apps.remove(&id).is_some() {
                    changed = true;
                }
                continue;
            };
            let known = self
                .db
                .apps
                .get(&id)
                .is_some_and(|a| a.versions.contains_key(&cur));
            if !known {
                log::warn!("{id}: adopting {cur}, installed before a crash");
                let vdir = self.version_dir(&id, &cur);
                let oci = std::fs::read(vdir.join(OCI_MANIFEST))?;
                let verity = fsx::measure_verity(&vdir.join(PAYLOAD)).ok();
                let rec = self.db.apps.entry(id.clone()).or_insert_with(|| AppRecord {
                    source: String::new(),
                    repository: None,
                    installed_by: None,
                    versions: Default::default(),
                    current: cur.clone(),
                    previous: None,
                    unproven: true,
                });
                rec.versions.insert(
                    cur.clone(),
                    VersionRecord {
                        digest: trust::digest(&oci),
                        verity,
                        installed_at: db::now(),
                    },
                );
                if rec.current != cur {
                    rec.previous = Some(rec.current.clone());
                    rec.current = cur.clone();
                    rec.unproven = true;
                }
                changed = true;
            }
            let vroot = self.app_dir(&id).join("versions");
            let rec = self
                .db
                .apps
                .get_mut(&id)
                .ok_or_else(|| Error::Io("lost".into()))?;
            if rec.current != cur {
                rec.current = cur.clone();
                changed = true;
            }
            // Versions on disk: keep current and previous only.
            let keep: Vec<String> = [Some(rec.current.clone()), rec.previous.clone()]
                .into_iter()
                .flatten()
                .collect();
            for e in std::fs::read_dir(&vroot)?.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !keep.contains(&name) {
                    std::fs::remove_dir_all(e.path())?;
                }
            }
            let before = rec.versions.len();
            rec.versions.retain(|v, _| keep.contains(v));
            if let Some(p) = rec.previous.clone() {
                if !vroot.join(&p).exists() {
                    rec.previous = None;
                    rec.versions.remove(&p);
                    changed = true;
                }
            }
            changed |= before != rec.versions.len();
        }
        // Apps the database has and the disk doesn't.
        let gone: Vec<String> = self
            .db
            .apps
            .keys()
            .filter(|id| !self.app_dir(id).exists())
            .cloned()
            .collect();
        for id in gone {
            self.db.apps.remove(&id);
            changed = true;
        }
        if changed {
            self.save()?;
        }
        Ok(())
    }

    /// Install or update from `src` for `installer` (the app that asked),
    /// checked with `keys` (the repository's keys for an id). An app
    /// another installer installed is refused (decision 0060). `progress`
    /// gets (downloaded, total).
    pub fn install(
        &mut self,
        installer: &str,
        src: &mut dyn Source,
        keys: &dyn Fn(&str) -> Result<Vec<PublicKey>, trust::Error>,
        converter: &dyn Converter,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Installed, Error> {
        let head = head::fetch(src, keys)?;
        let m = &head.manifest;
        let id = sanitize(&m.id)?.to_string();
        if self.policy.reserved_ids.contains(&id) {
            return Err(Error::State(format!("{id} is a system app's id")));
        }
        if am::Arch::this() != Some(m.arch) {
            return Err(Error::State(format!(
                "{id} is built for {:?}, not this box",
                m.arch
            )));
        }
        if let Some(rec) = self.db.apps.get(&id) {
            if rec.installer() != installer {
                return Err(Error::Owner(id, rec.installer().to_string()));
            }
        }
        let from = self.db.apps.get(&id).map(|a| a.current.clone());
        if let (Some(f), Some(rec)) = (&from, self.db.apps.get(&id)) {
            let cur = am::parse_version(f).unwrap_or_default();
            let new = m.version_numbers();
            if new == cur {
                let same = rec
                    .versions
                    .get(f)
                    .is_some_and(|v| trust::digest_eq(&v.digest, &head.oci_manifest.digest));
                return if same {
                    Ok(Installed::Unchanged {
                        id,
                        version: m.version.clone(),
                    })
                } else {
                    Err(Error::State(format!(
                        "{id} {} is installed with other content: a release must change its version",
                        m.version
                    )))
                };
            }
            if new < cur {
                return Err(Error::State(format!(
                    "{id} {} is older than the installed {f}",
                    m.version
                )));
            }
        }

        // Download and convert in a folder of its own under tmp/.
        let work = self.root.join("tmp").join(format!("{id}-{}", m.version));
        if work.exists() {
            std::fs::remove_dir_all(&work)?;
        }
        std::fs::create_dir_all(&work)?;
        let r = self.build_version(src, &head, converter, &work, progress);
        let verity = match r {
            Ok(v) => v,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&work);
                return Err(e);
            }
        };

        // Into place.
        let app = self.app_dir(&id);
        std::fs::create_dir_all(app.join("versions"))?;
        let vdir = self.version_dir(&id, &m.version);
        if vdir.exists() {
            // A version left by an earlier attempt, not current.
            std::fs::remove_dir_all(&vdir)?;
        }
        std::fs::rename(&work, &vdir)?;
        db::sync_dir(&app.join("versions"))?;
        let uid = self.db.uid(&id)?;
        self.prepare_private_dirs(&id, uid)?;
        self.swap_current(&id, &m.version)?;

        let rec = self.db.apps.entry(id.clone()).or_insert_with(|| AppRecord {
            source: String::new(),
            repository: None,
            installed_by: None,
            versions: Default::default(),
            current: m.version.clone(),
            previous: None,
            unproven: false,
        });
        rec.source = src.describe();
        rec.installed_by = Some(installer.to_string());
        rec.versions.insert(
            m.version.clone(),
            VersionRecord {
                digest: head.oci_manifest.digest.clone(),
                verity,
                installed_at: db::now(),
            },
        );
        // An update keeps one version to go back to; an older previous
        // (an update of an update not yet launched) goes.
        if let Some(old_prev) = rec.previous.take() {
            if Some(&old_prev) != from.as_ref() {
                rec.versions.remove(&old_prev);
                let _ = std::fs::remove_dir_all(
                    self.root
                        .join("apps")
                        .join(&id)
                        .join("versions")
                        .join(&old_prev),
                );
            }
        }
        rec.previous = from.clone();
        rec.current = m.version.clone();
        rec.unproven = from.is_some();
        self.save()?;
        Ok(match from {
            Some(f) => Installed::Updated {
                id,
                from: f,
                to: m.version.clone(),
            },
            None => Installed::New {
                id,
                version: m.version.clone(),
            },
        })
    }

    /// Download, convert, enable fs-verity and write the head files into
    /// `work`. Returns the fs-verity digest.
    fn build_version(
        &self,
        src: &mut dyn Source,
        head: &Head,
        converter: &dyn Converter,
        work: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Option<String>, Error> {
        // 5. The payload, its digest checked as it streams, on disk (not in
        // memory, unlike the old App Store).
        let blob_path = work.join("payload.blob");
        {
            let f = std::fs::File::create(&blob_path)?;
            let mut w = Progress {
                inner: std::io::BufWriter::new(f),
                done: 0,
                total: head.payload.size,
                cb: progress,
            };
            src.blob_to(&head.payload.digest, head.payload.size, &mut w)
                .map_err(Error::Oci)?;
            use std::io::Write;
            w.inner.flush()?;
        }
        // Its banner: signed like the rest, a PNG, kept as it is (the shell
        // decodes it, bounded, for Home's tile).
        if let Some(b) = &head.banner {
            let bytes = src
                .blob(&b.digest, b.size, am::MAX_BANNER_BYTES)
                .map_err(Error::Oci)?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(Error::Artifact("its banner isn't a PNG".into()));
            }
            let p = work.join(BANNER);
            std::fs::write(&p, &bytes)?;
            std::fs::File::open(&p)?.sync_all()?;
        }
        let image = work.join(PAYLOAD);
        converter.convert(&blob_path, &image)?;
        std::fs::remove_file(&blob_path)?;
        std::fs::File::open(&image)?.sync_all()?;
        let verity = match fsx::enable_verity(&image).and_then(|_| fsx::measure_verity(&image)) {
            Ok(d) => Some(d),
            Err(e) if self.policy.require_verity => {
                return Err(Error::Io(format!(
                    "fs-verity can't be turned on for the app ({e}): the data partition needs the ext4 verity feature (decision 0038)"
                )))
            }
            Err(e) => {
                log::warn!("no fs-verity ({e}); allowed by policy");
                None
            }
        };
        let sig =
            serde_json::to_vec_pretty(&head.signature).map_err(|e| Error::Io(e.to_string()))?;
        for (name, bytes) in [
            (OCI_MANIFEST, &head.oci_manifest.bytes[..]),
            (SIGNATURE, &sig[..]),
            (MANIFEST, &head.config[..]),
        ] {
            let p = work.join(name);
            std::fs::write(&p, bytes)?;
            std::fs::File::open(&p)?.sync_all()?;
        }
        db::sync_dir(work)?;
        Ok(verity)
    }

    fn prepare_private_dirs(&self, id: &str, uid: u32) -> Result<(), Error> {
        use std::os::unix::fs::PermissionsExt;
        for (name, quota) in [
            ("data", self.policy.data_quota),
            ("cache", self.policy.cache_quota),
        ] {
            let d = self.app_dir(id).join(name);
            if !d.exists() {
                std::fs::create_dir(&d)?;
            }
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
            if self.policy.as_root {
                std::os::unix::fs::chown(&d, Some(uid), Some(uid))?;
                // Without the ext4 features the app runs without a limit.
                if let Err(e) =
                    fsx::set_project(&d, uid).and_then(|_| fsx::set_project_limit(&d, uid, quota))
                {
                    log::warn!("{id}: no quota on {name} ({e})");
                }
            }
        }
        Ok(())
    }

    fn swap_current(&self, id: &str, version: &str) -> Result<(), Error> {
        let app = self.app_dir(id);
        let tmp = app.join(".current.new");
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(Path::new("versions").join(version), &tmp)?;
        std::fs::rename(&tmp, app.join("current"))?;
        db::sync_dir(&app)
    }

    /// Remember which repository's keys check this app from now on.
    pub fn set_repository(&mut self, id: &str, repository: &str) -> Result<(), Error> {
        if let Some(rec) = self.db.apps.get_mut(id) {
            if rec.repository.as_deref() != Some(repository) {
                rec.repository = Some(repository.to_string());
                self.save()?;
            }
        }
        Ok(())
    }

    /// The update passed its first launch: the version before it goes.
    pub fn mark_ready(&mut self, id: &str) -> Result<(), Error> {
        let Some(rec) = self.db.apps.get_mut(id) else {
            return Ok(());
        };
        if !rec.unproven {
            return Ok(());
        }
        rec.unproven = false;
        if let Some(p) = rec.previous.take() {
            rec.versions.remove(&p);
            let dir = self.root.join("apps").join(id).join("versions").join(&p);
            self.save()?;
            let _ = std::fs::remove_dir_all(dir);
            return Ok(());
        }
        self.save()
    }

    /// Go back to the version before the current one, deleting the
    /// current. Returns the version now current.
    pub fn rollback(&mut self, id: &str) -> Result<String, Error> {
        let id = sanitize(id)?;
        let rec = self
            .db
            .apps
            .get(id)
            .ok_or_else(|| Error::State(format!("{id} isn't installed")))?;
        let to = rec
            .previous
            .clone()
            .ok_or_else(|| Error::State(format!("{id} has no version to go back to")))?;
        let bad = rec.current.clone();
        self.swap_current(id, &to)?;
        let rec = self
            .db
            .apps
            .get_mut(id)
            .ok_or_else(|| Error::Io("lost".into()))?;
        rec.versions.remove(&bad);
        rec.current = to.clone();
        rec.previous = None;
        rec.unproven = false;
        self.save()?;
        let _ = std::fs::remove_dir_all(self.version_dir(id, &bad));
        Ok(to)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), Error> {
        let id = sanitize(id)?;
        if !self.db.apps.contains_key(id) && !self.app_dir(id).exists() {
            return Err(Error::State(format!("{id} isn't installed")));
        }
        // Out of the way in one rename, then deleted: a crash leaves it in
        // tmp/, emptied at the next start.
        let dir = self.app_dir(id);
        if dir.exists() {
            let gone = self.root.join("tmp").join(format!("removed-{id}"));
            std::fs::rename(&dir, &gone)?;
            db::sync_dir(&self.root.join("apps"))?;
            std::fs::remove_dir_all(&gone)?;
        }
        self.db.apps.remove(id);
        self.save()
    }

    pub fn clear_data(&mut self, id: &str) -> Result<(), Error> {
        let id = sanitize(id)?;
        if !self.db.apps.contains_key(id) {
            return Err(Error::State(format!("{id} isn't installed")));
        }
        for name in ["data", "cache"] {
            let d = self.app_dir(id).join(name);
            for e in std::fs::read_dir(&d)? {
                let p = e?.path();
                if p.is_dir() && !p.is_symlink() {
                    std::fs::remove_dir_all(&p)?;
                } else {
                    std::fs::remove_file(&p)?;
                }
            }
        }
        Ok(())
    }

    /// Everything a launch needs, checked again: the signature with today's
    /// keys (a revoked key stops the app), the payload's fs-verity digest.
    pub fn prepare_launch(
        &mut self,
        id: &str,
        keys: &dyn Fn(&str) -> Result<Vec<PublicKey>, trust::Error>,
    ) -> Result<Launchable, Error> {
        let id = sanitize(id)?.to_string();
        let rec = self
            .db
            .apps
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::State(format!("{id} isn't installed")))?;
        let version = rec.current.clone();
        let vrec = rec
            .versions
            .get(&version)
            .ok_or_else(|| Error::State(format!("{id} {version} is missing")))?;
        let vdir = self.version_dir(&id, &version);
        let oci = std::fs::read(vdir.join(OCI_MANIFEST))?;
        let config = std::fs::read(vdir.join(MANIFEST))?;
        let sig: SignatureArtifact = serde_json::from_slice(&std::fs::read(vdir.join(SIGNATURE))?)
            .map_err(|e| Error::Io(format!("{SIGNATURE}: {e}")))?;
        if !trust::digest_eq(&trust::digest(&oci), &vrec.digest) {
            return Err(Error::Artifact("the stored manifest was changed".into()));
        }
        let keys = keys(&id).map_err(Error::Trust)?;
        let (manifest, _) = head::recheck(&oci, &config, &sig, &keys)?;
        if manifest.id != id || manifest.version != version {
            return Err(Error::Artifact(
                "the stored manifest is another app's".into(),
            ));
        }
        let image = vdir.join(PAYLOAD);
        match (&vrec.verity, fsx::measure_verity(&image)) {
            (Some(want), Ok(got)) if trust::digest_eq(want, &got) => {}
            (Some(_), Ok(_)) => return Err(Error::Artifact("the payload was changed".into())),
            (Some(_), Err(e)) => {
                return Err(Error::Artifact(format!(
                    "the payload has lost fs-verity ({e})"
                )))
            }
            (None, _) if self.policy.require_verity => {
                return Err(Error::Artifact("the payload has no fs-verity".into()))
            }
            (None, _) => {}
        }
        let root_uid = *self
            .db
            .uids
            .get(&id)
            .ok_or_else(|| Error::State(format!("{id} has no uid")))?;
        Ok(Launchable {
            id: id.clone(),
            version,
            manifest,
            image,
            uid: root_uid + 1,
            root_uid,
            data: self.app_dir(&id).join("data"),
            cache: self.app_dir(&id).join("cache"),
            unproven: rec.unproven,
        })
    }
}

struct Progress<'a, W> {
    inner: W,
    done: u64,
    total: u64,
    cb: &'a mut dyn FnMut(u64, u64),
}

impl<W: std::io::Write> std::io::Write for Progress<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        let before = self.done * 20 / self.total.max(1);
        self.done += n as u64;
        // Every 5 %.
        if self.done * 20 / self.total.max(1) != before || self.done == self.total {
            (self.cb)(self.done, self.total);
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
