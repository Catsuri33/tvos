//! The store: install, update, rollback, remove, crashes (decision 0038).

use crate::pack::{self, Signature};
use crate::store::*;
use crate::tests::{manifest_json, payload, tempdir, ID};
use crate::{unpack, Error};
use std::path::{Path, PathBuf};
use matte_app_trust::sign::KeyPair;
use matte_app_trust::{self as trust, RepoKey};

const STORE: &str = crate::db::FIRST_INSTALLER;

/// mkfs.erofs if there is one (Buildroot's host build or the host's), else
/// a converter that keeps the checked tar: the store logic is the same.
fn converter() -> Box<dyn Converter> {
    let candidates = [
        std::env::var("MATTE_MKFS_EROFS").unwrap_or_default(),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../output/qemu/host/bin/mkfs.erofs"
        )
        .into(),
        "/usr/bin/mkfs.erofs".into(),
    ];
    for c in candidates {
        if !c.is_empty() && Path::new(&c).exists() {
            return Box::new(MkfsErofs {
                mkfs: c.into(),
                limits: unpack::Limits::default(),
            });
        }
    }
    eprintln!("no mkfs.erofs: images are tars in these tests");
    Box::new(TarOnly)
}

struct TarOnly;
impl Converter for TarOnly {
    fn convert(&self, blob: &Path, image: &Path) -> Result<unpack::Stats, Error> {
        let out = std::fs::File::create(image)?;
        unpack::convert(std::fs::File::open(blob)?, out, unpack::Limits::default())
    }
}

fn policy() -> Policy {
    Policy {
        require_verity: false,
        as_root: false,
        reserved_ids: vec!["matte.files".into()],
        ..Default::default()
    }
}

struct Fixture {
    dir: PathBuf,
    key: KeyPair,
    store: Store,
    conv: Box<dyn Converter>,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let dir = tempdir(name);
        let store = Store::open(&dir.join("appd"), policy()).unwrap();
        Fixture {
            dir,
            key: KeyPair::generate(),
            store,
            conv: converter(),
        }
    }

    fn repo(&self) -> Vec<RepoKey> {
        vec![self.key.repo_key("k")]
    }

    /// Publish `version` of the app into its own layout; returns the ref.
    fn publish(&self, version: &str, marker: &str) -> String {
        let layout = self.dir.join(format!("oci-{version}-{marker}"));
        let p = payload(&self.dir.join(format!("p-{version}-{marker}")), marker);
        pack::artifact(
            &layout,
            version,
            &manifest_json(ID, version),
            &p,
            "r",
            Signature::Referrer(&self.key),
        )
        .unwrap();
        format!("oci:{}:{version}", layout.display())
    }

    fn install(&mut self, reference: &str) -> Result<Installed, Error> {
        self.install_as(STORE, reference)
    }

    fn install_as(&mut self, installer: &str, reference: &str) -> Result<Installed, Error> {
        let repo = self.repo();
        let keys = move |id: &str| trust::usable_keys(id, if id == ID { &repo } else { &[] });
        let mut src = matte_oci::open(reference, &[]).unwrap();
        let mut seen = Vec::new();
        let r = self
            .store
            .install(installer, src.as_mut(), &keys, self.conv.as_ref(), &mut |d, t| {
                seen.push((d, t))
            });
        if r.is_ok() {
            assert_eq!(
                seen.last().map(|x| x.0),
                seen.last().map(|x| x.1),
                "progress ends at total"
            );
        }
        r
    }

    fn launch(&mut self) -> Result<Launchable, Error> {
        let repo = self.repo();
        self.store
            .prepare_launch(ID, &move |id| trust::usable_keys(id, &repo))
    }

    fn reopen(&mut self) {
        self.store = Store::open(&self.dir.join("appd"), policy()).unwrap();
    }

    fn versions_on_disk(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.store.app_dir(ID).join("versions"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}

#[test]
fn install_lays_out_the_version() {
    let mut f = Fixture::new("install");
    let r = f.publish("1.0.0", "a");
    assert_eq!(
        f.install(&r).unwrap(),
        Installed::New {
            id: ID.into(),
            version: "1.0.0".into()
        }
    );
    let v = f.store.app_dir(ID).join("versions/1.0.0");
    for name in [OCI_MANIFEST, SIGNATURE, MANIFEST, PAYLOAD] {
        assert!(v.join(name).exists(), "{name}");
    }
    assert!(!v.join("payload.blob").exists());
    assert_eq!(
        std::fs::read_link(f.store.app_dir(ID).join("current")).unwrap(),
        Path::new("versions/1.0.0")
    );
    assert!(f.store.app_dir(ID).join("data").is_dir());
    assert!(f.store.app_dir(ID).join("cache").is_dir());
    let l = f.launch().unwrap();
    assert_eq!(l.version, "1.0.0");
    assert_eq!(l.uid, crate::db::UID_BASE + 1);
    assert_eq!(l.root_uid, crate::db::UID_BASE);
    assert!(!l.unproven);
    // The same artifact again: nothing to do.
    assert!(matches!(
        f.install(&r).unwrap(),
        Installed::Unchanged { .. }
    ));
    // The database survives a restart.
    f.reopen();
    assert_eq!(f.launch().unwrap().version, "1.0.0");
}

#[test]
fn the_image_is_a_real_erofs_with_the_skeleton() {
    let mkfs = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../output/qemu/host/bin/mkfs.erofs"
    );
    let dump = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../output/qemu/host/bin/dump.erofs"
    );
    if !Path::new(mkfs).exists() || !Path::new(dump).exists() {
        eprintln!("no erofs-utils (make host-erofs-utils): skipped");
        return;
    }
    let mut f = Fixture::new("erofs");
    let r = f.publish("1.0.0", "a");
    f.install(&r).unwrap();
    let image = f.store.app_dir(ID).join("versions/1.0.0").join(PAYLOAD);
    let ls = |p: &str| {
        let out = std::process::Command::new(dump)
            .args(["--ls", "--path", p])
            .arg(&image)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let root = ls("/");
    for d in ["app", "data", "cache", "tmp", "proc", "dev", "run", ".matte"] {
        assert!(root.contains(d), "{d} in {root}");
    }
    assert!(ls("/app/bin").contains("player"));
}

#[test]
fn update_keeps_the_old_until_ready_and_rolls_back() {
    let mut f = Fixture::new("update");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    std::fs::write(f.store.app_dir(ID).join("data/token"), "kept").unwrap();
    let r = f.install(&f.publish("1.1.0", "b")).unwrap();
    assert_eq!(
        r,
        Installed::Updated {
            id: ID.into(),
            from: "1.0.0".into(),
            to: "1.1.0".into()
        }
    );
    assert_eq!(f.versions_on_disk(), vec!["1.0.0", "1.1.0"]);
    assert!(f.launch().unwrap().unproven);
    // Its first launch failed: back to 1.0.0, 1.1.0 deleted, data kept.
    assert_eq!(f.store.rollback(ID).unwrap(), "1.0.0");
    assert_eq!(f.versions_on_disk(), vec!["1.0.0"]);
    assert_eq!(f.launch().unwrap().version, "1.0.0");
    assert_eq!(
        std::fs::read_to_string(f.store.app_dir(ID).join("data/token")).unwrap(),
        "kept"
    );
    assert!(
        f.store.rollback(ID).is_err(),
        "nothing left to roll back to"
    );

    // Again, and this time it sends Ready.
    f.install(&f.publish("1.2.0", "c")).unwrap();
    f.store.mark_ready(ID).unwrap();
    assert_eq!(f.versions_on_disk(), vec!["1.2.0"]);
    assert!(!f.launch().unwrap().unproven);
}

#[test]
fn downgrades_and_rewritten_versions_are_refused() {
    let mut f = Fixture::new("downgrade");
    f.install(&f.publish("1.1.0", "a")).unwrap();
    assert!(matches!(
        f.install(&f.publish("1.0.0", "x")),
        Err(Error::State(_))
    ));
    // Same version, other content.
    assert!(matches!(
        f.install(&f.publish("1.1.0", "other")),
        Err(Error::State(_))
    ));
    assert_eq!(f.versions_on_disk(), vec!["1.1.0"]);
}

#[test]
fn a_tampered_payload_leaves_nothing() {
    let mut f = Fixture::new("tampered");
    let r = f.publish("1.0.0", "a");
    // Swap the payload blob's bytes for others in the layout.
    let layout = PathBuf::from(r.trim_start_matches("oci:").rsplit_once(':').unwrap().0);
    let m: serde_json::Value = serde_json::from_slice(
        &std::fs::read(layout.join("blobs/sha256").join({
            let idx: serde_json::Value =
                serde_json::from_slice(&std::fs::read(layout.join("index.json")).unwrap()).unwrap();
            idx["manifests"][0]["digest"].as_str().unwrap()[7..].to_string()
        }))
        .unwrap(),
    )
    .unwrap();
    let pd = m["layers"][0]["digest"].as_str().unwrap();
    let path = layout.join("blobs/sha256").join(&pd[7..]);
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    assert!(matches!(
        f.install(&r),
        Err(Error::Oci(matte_oci::Error::Digest(_)))
    ));
    assert!(!f.store.app_dir(ID).exists());
    assert_eq!(
        std::fs::read_dir(f.store.root().join("tmp"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn reserved_ids_are_refused() {
    let mut f = Fixture::new("reserved");
    let layout = f.dir.join("oci-sys");
    pack::artifact(
        &layout,
        "1.0.0",
        &manifest_json("matte.files", "1.0.0"),
        &payload(&f.dir, "x"),
        "r",
        Signature::Referrer(&f.key),
    )
    .unwrap();
    let repo = vec![f.key.repo_key("k")];
    let keys = move |id: &str| trust::usable_keys(id, &repo);
    let mut src = matte_oci::open(&format!("oci:{}:1.0.0", layout.display()), &[]).unwrap();
    let e = f
        .store
        .install(STORE, src.as_mut(), &keys, f.conv.as_ref(), &mut |_, _| {})
        .unwrap_err();
    assert!(e.to_string().contains("system app"), "{e}");
}

#[test]
fn a_revoked_key_stops_the_installed_app() {
    let mut f = Fixture::new("revoked");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    let mut revoked = f.key.repo_key("k");
    revoked.revoked = true;
    let e = f
        .store
        .prepare_launch(ID, &move |id| {
            trust::usable_keys(id, std::slice::from_ref(&revoked))
        })
        .unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::NoKey(_))), "{e}");
    // A key rotated in, the app's signature made with the old one: stopped
    // too (it must be released again, signed with the new key).
    let new = KeyPair::generate();
    let mut old = f.key.repo_key("old");
    old.revoked = true;
    let ring = vec![old, new.repo_key("new")];
    let e = f
        .store
        .prepare_launch(ID, &move |id| trust::usable_keys(id, &ring))
        .unwrap_err();
    assert!(matches!(e, Error::Trust(trust::Error::BadSignature)), "{e}");
}

#[test]
fn changed_files_on_disk_stop_the_launch() {
    let mut f = Fixture::new("changed");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    let m = f.store.app_dir(ID).join("versions/1.0.0").join(MANIFEST);
    let text = std::fs::read_to_string(&m)
        .unwrap()
        .replace("\"network\"", "\"storage.shared.media:rw\"");
    std::fs::write(&m, text).unwrap();
    assert!(f.launch().is_err());
}

#[test]
fn remove_and_clear_data() {
    let mut f = Fixture::new("remove");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    let data = f.store.app_dir(ID).join("data");
    std::fs::create_dir(data.join("sub")).unwrap();
    std::fs::write(data.join("sub/x"), "x").unwrap();
    std::fs::write(f.store.app_dir(ID).join("cache/y"), "y").unwrap();
    f.store.clear_data(ID).unwrap();
    assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0);
    assert_eq!(
        std::fs::read_dir(f.store.app_dir(ID).join("cache"))
            .unwrap()
            .count(),
        0
    );
    let uid = f.store.db.uids[ID] + 1;
    f.store.remove(ID).unwrap();
    assert!(!f.store.app_dir(ID).exists());
    assert!(f.launch().is_err());
    // Installed again: the same uid, never another app's.
    f.install(&f.publish("1.0.0", "a")).unwrap();
    assert_eq!(f.launch().unwrap().uid, uid);
}

#[test]
fn crash_before_the_swap_keeps_the_old_version() {
    let mut f = Fixture::new("crash1");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    // A crash mid-update: a half-made version in tmp/, and one complete in
    // versions/ that `current` never pointed to.
    std::fs::create_dir_all(f.store.root().join("tmp/x-1.1.0")).unwrap();
    let orphan = f.store.app_dir(ID).join("versions/1.1.0");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join(PAYLOAD), "half").unwrap();
    f.reopen();
    assert_eq!(f.versions_on_disk(), vec!["1.0.0"]);
    assert_eq!(
        std::fs::read_dir(f.store.root().join("tmp"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(f.launch().unwrap().version, "1.0.0");
}

#[test]
fn crash_after_the_swap_adopts_the_new_version() {
    let mut f = Fixture::new("crash2");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    let db_before = std::fs::read(f.store.root().join("db.json")).unwrap();
    f.install(&f.publish("1.1.0", "b")).unwrap();
    // The power went before db.json was written.
    std::fs::write(f.store.root().join("db.json"), db_before).unwrap();
    f.reopen();
    let l = f.launch().unwrap();
    assert_eq!(l.version, "1.1.0");
    assert!(l.unproven, "an adopted update must still prove itself");
    // And it can still go back.
    assert_eq!(f.store.rollback(ID).unwrap(), "1.0.0");
}

#[test]
fn crash_during_a_first_install_leaves_no_app() {
    let mut f = Fixture::new("crash3");
    // versions/ made, `current` not yet.
    std::fs::create_dir_all(f.store.app_dir(ID).join("versions/1.0.0")).unwrap();
    f.reopen();
    assert!(!f.store.app_dir(ID).exists());
    assert!(f.launch().is_err());
}

/// A banner layer travels signed with the rest, and is kept next to the
/// manifest; anything but a PNG, or one too large, is refused.
#[test]
fn a_banner_layer_is_kept_and_checked() {
    let mut f = Fixture::new("banner");
    let publish = |f: &Fixture, version: &str, banner: &[u8]| {
        let layout = f.dir.join(format!("oci-banner-{version}"));
        let p = payload(&f.dir.join(format!("p-banner-{version}")), version);
        pack::artifact_with_banner(
            &layout,
            version,
            &manifest_json(ID, version),
            &p,
            Some(banner),
            "r",
            Signature::Referrer(&f.key),
        )
        .unwrap();
        format!("oci:{}:{version}", layout.display())
    };
    let png = b"\x89PNG\r\n\x1a\nnot really, but the shell decodes it, bounded";
    let r = publish(&f, "1.0.0", png);
    f.install(&r).unwrap();
    let kept = f.store.app_dir(ID).join("current").join(BANNER);
    assert_eq!(std::fs::read(&kept).unwrap(), png);

    let r = publish(&f, "1.1.0", b"GIF89a");
    let e = f.install(&r).unwrap_err();
    assert!(e.to_string().contains("isn't a PNG"), "{e}");
    let big = [&png[..8], &vec![0u8; 1024 * 1024][..]].concat();
    let r = publish(&f, "1.2.0", &big);
    let e = f.install(&r).unwrap_err();
    assert!(e.to_string().contains("banner"), "{e}");
    assert_eq!(f.versions_on_disk(), vec!["1.0.0"]);
}

#[test]
fn only_its_installer_updates_an_app() {
    let mut f = Fixture::new("installer");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    assert_eq!(f.store.db.apps[ID].installer(), STORE);
    let e = f
        .install_as("com.other.store", &f.publish("1.1.0", "b"))
        .unwrap_err();
    assert!(matches!(e, Error::Owner(..)), "{e}");
    assert_eq!(f.store.db.apps[ID].current, "1.0.0");
    // Its own installer updates it.
    f.install(&f.publish("1.1.0", "b")).unwrap();
    assert_eq!(f.store.db.apps[ID].current, "1.1.0");
}

#[test]
fn an_app_installed_before_installers_were_kept_is_the_stores() {
    let mut f = Fixture::new("installer-old");
    f.install(&f.publish("1.0.0", "a")).unwrap();
    f.store.db.apps.get_mut(ID).unwrap().installed_by = None;
    assert_eq!(f.store.db.apps[ID].installer(), STORE);
    f.install(&f.publish("1.1.0", "b")).unwrap();
    assert_eq!(f.store.db.apps[ID].installed_by.as_deref(), Some(STORE));
}
