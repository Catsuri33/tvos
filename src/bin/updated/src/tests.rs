//! The service end to end, on an OCI layout, a fake boot control and files
//! standing in for partitions.

use super::*;
use crate::boot::fake::Fake;
use crate::boot::Reboot;
use crate::slot::Slot;
use matte_app_trust::sign::KeyPair;
use matte_oci::{Layout, OCI_INDEX, OCI_MANIFEST};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BOARD: &str = "intel";

fn tempdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("matte-updated-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        a => a,
    }
}

fn rootfs(version: &str) -> Vec<u8> {
    let mut v = format!("hsqs {version} ").into_bytes();
    v.resize(64 * 1024, 0x5A);
    v
}

/// A release in the layout at `dir`, tagged `version`, for `board`; signed
/// with `key` unless None. `claims`: the version its manifest says.
fn publish(dir: &Path, version: &str, claims: &str, board: &str, key: Option<&KeyPair>) {
    let l = Layout::create(dir, version).unwrap();
    let root = rootfs(version);
    let rd = l.put_blob(&root).unwrap();
    let kernel = format!("kernel {version}").into_bytes();
    let kd = l.put_blob(&kernel).unwrap();
    let cd = l.put_blob(b"{}").unwrap();
    let m = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_MANIFEST,
        "artifactType": fetch::ARTIFACT_TYPE,
        "config": {"mediaType": "application/vnd.oci.empty.v1+json", "digest": cd, "size": 2},
        "layers": [
            {"mediaType": fetch::ROOTFS, "digest": rd, "size": root.len()},
            {"mediaType": boot::KERNEL, "digest": kd, "size": kernel.len()},
        ],
        "annotations": {"org.matte.board": board, "org.opencontainers.image.version": claims},
    }))
    .unwrap();
    let md = l.put_manifest(&m, None).unwrap();
    if let Some(k) = key {
        let sig = k.sign(&m, "example/system");
        l.put_blob(sig.payload.as_bytes()).unwrap();
        l.put_manifest(sig.manifest.as_bytes(), Some(&matte_oci::signature_tag(&md)))
            .unwrap();
    }
    let index = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": OCI_INDEX,
        "manifests": [{
            "mediaType": OCI_MANIFEST, "digest": md, "size": m.len(),
            "platform": {"architecture": arch(), "os": "linux"},
            "annotations": {"org.matte.board": board},
        }],
    }))
    .unwrap();
    l.put_manifest(&index, Some(version)).unwrap();
}

struct World {
    dir: PathBuf,
    fake: Fake,
    restarts: std::sync::Arc<Mutex<Vec<Reboot>>>,
}

impl World {
    fn new(name: &str) -> World {
        let dir = tempdir(name);
        for d in ["etc/update-keys", "state", "run", "oci"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("system_a"), rootfs("0.2.0")).unwrap();
        std::fs::write(dir.join("system_b"), vec![0xEE; 256 * 1024]).unwrap();
        World {
            dir,
            fake: Fake::new(Slot::A),
            restarts: Default::default(),
        }
    }

    fn trust(&self, id: &str, k: &KeyPair) {
        std::fs::write(self.dir.join(format!("etc/update-keys/{id}.pem")), k.public_pem()).unwrap();
    }

    fn paths(&self) -> Paths {
        Paths {
            etc: self.dir.join("etc"),
            state: self.dir.join("state"),
            run: self.dir.join("run"),
            cmdline: self.dir.join("cmdline"),
            credentials: self.dir.join("credentials.json"),
            settings: self.dir.join("settings.toml"),
        }
    }

    fn daemon(&self, current: Slot, boot_id: &str) -> Daemon {
        let paths = self.paths();
        let mut fake = self.fake.clone();
        fake.current = Some(current);
        let dir = self.dir.clone();
        let oci = self.dir.join("oci");
        let restarts = self.restarts.clone();
        Daemon {
            cfg: Config {
                file: config::File {
                    reference: format!("oci:{}", oci.display()),
                    ..Default::default()
                },
                board: BOARD.into(),
                version: "0.2.0".parse().unwrap(),
            },
            boot: Some(Box::new(fake)),
            unsupported: None,
            shared: Shared::new(state::Persisted::load(&paths.state)),
            slot_device: Box::new(move |s| Ok(dir.join(s.label()))),
            open: Box::new(|r| matte_oci::open(r, &[]).map_err(|e| e.to_string())),
            restart: Box::new(move |how| restarts.lock().unwrap().push(how)),
            keys: config::keys(&paths.etc.join("update-keys")),
            boot_id: boot_id.into(),
            paths,
        }
    }

    fn slot_b(&self) -> Vec<u8> {
        std::fs::read(self.dir.join("system_b")).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn state_of(d: &Daemon) -> api::State {
    d.status().state
}

#[test]
fn check_write_trial_keep() {
    let w = World::new("flow");
    let key = KeyPair::generate();
    w.trust("2026-12", &key);
    publish(&w.dir.join("oci"), "0.2.1", "0.2.1", BOARD, Some(&key));
    let mut d = w.daemon(Slot::A, "boot-1");
    assert!(!d.startup());
    d.check().unwrap();
    assert_eq!(state_of(&d), api::State::Ready, "{:?}", d.status().reason);
    assert_eq!(d.status().available.as_deref(), Some("0.2.1"));
    assert_eq!(&w.slot_b()[..rootfs("0.2.1").len()], &rootfs("0.2.1")[..]);
    assert_eq!(w.fake.calls(), vec![format!("install b {}", "kernel 0.2.1".len())]);
    // Checking again downloads nothing more.
    d.check().unwrap();
    assert_eq!(w.fake.calls().len(), 1);

    d.reboot_into_update().unwrap();
    assert_eq!(w.fake.calls()[1], "try b");
    assert_eq!(*w.restarts.lock().unwrap(), vec![Reboot::Plain]);

    // The trial boot, on B.
    let mut d = w.daemon(Slot::B, "boot-2");
    assert!(d.startup());
    assert_eq!(state_of(&d), api::State::Trial);
    // A check during the trial does nothing.
    d.check().unwrap();
    assert_eq!(state_of(&d), api::State::Trial);
    d.watch_trial(|_| true, || Some(0), Duration::ZERO);
    assert_eq!(w.fake.calls()[2], "good b");
    assert_eq!(state_of(&d), api::State::Idle);
    let p = state::Persisted::load(&w.paths().state);
    assert!(p.trial.is_none() && p.ready.is_none());
}

#[test]
fn a_trial_that_never_reaches_home_goes_back_and_is_not_offered_again() {
    let w = World::new("rollback");
    let key = KeyPair::generate();
    w.trust("k", &key);
    publish(&w.dir.join("oci"), "0.2.1", "0.2.1", BOARD, Some(&key));
    let mut d = w.daemon(Slot::A, "boot-1");
    d.startup();
    d.check().unwrap();
    d.reboot_into_update().unwrap();

    // On B: no Home within the time: restart.
    let mut d = w.daemon(Slot::B, "boot-2");
    assert!(d.startup());
    d.watch_trial(|_| false, || Some(0), Duration::ZERO);
    assert_eq!(w.restarts.lock().unwrap().last(), Some(&Reboot::Plain));
    assert!(!w.fake.calls().iter().any(|c| c.starts_with("good")));

    // Back on A by itself.
    let mut d = w.daemon(Slot::A, "boot-3");
    assert!(!d.startup());
    let s = d.status();
    assert_eq!(s.rolled_back.as_deref(), Some("0.2.1"));
    let p = state::Persisted::load(&w.paths().state);
    assert_eq!(p.failed, vec!["0.2.1".parse().unwrap()]);
    assert!(p.trial.is_none() && p.ready.is_none());
    // Not again.
    d.check().unwrap();
    assert_eq!(state_of(&d), api::State::Idle);
    // A newer one is.
    publish(&w.dir.join("oci"), "0.2.2", "0.2.2", BOARD, Some(&key));
    d.check().unwrap();
    assert_eq!(d.status().available.as_deref(), Some("0.2.2"));
    assert_eq!(state_of(&d), api::State::Ready);
}

#[test]
fn a_crash_looping_shell_goes_back() {
    let w = World::new("crashloop");
    let mut p = state::Persisted::default();
    p.trial = Some(state::Trial {
        version: "0.2.1".parse().unwrap(),
        slot: Slot::B,
        from: "0.2.0".parse().unwrap(),
        boot_id: "boot-1".into(),
    });
    p.save(&w.paths().state).unwrap();
    let mut d = w.daemon(Slot::B, "boot-2");
    assert!(d.startup());
    let n = std::cell::Cell::new(0);
    d.watch_trial(|_| true, || { n.set(n.get() + 3); Some(n.get()) }, Duration::ZERO);
    assert_eq!(w.restarts.lock().unwrap().len(), 1);
    assert!(w.fake.calls().is_empty());
}

#[test]
fn a_reboot_that_did_not_happen_is_not_a_failure() {
    let w = World::new("same-boot");
    let key = KeyPair::generate();
    w.trust("k", &key);
    publish(&w.dir.join("oci"), "0.2.1", "0.2.1", BOARD, Some(&key));
    let mut d = w.daemon(Slot::A, "boot-1");
    d.startup();
    d.check().unwrap();
    d.reboot_into_update().unwrap();
    // The service restarts in the same boot.
    let mut d = w.daemon(Slot::A, "boot-1");
    assert!(!d.startup());
    assert_eq!(state_of(&d), api::State::Ready);
    assert!(state::Persisted::load(&w.paths().state).failed.is_empty());
}

fn refused(w: &World, key_dir_setup: impl FnOnce(&World), publish_with: impl FnOnce(&Path)) -> String {
    key_dir_setup(w);
    publish_with(&w.dir.join("oci"));
    let mut d = w.daemon(Slot::A, "boot-1");
    d.startup();
    let _ = d.check();
    let s = d.status();
    assert_eq!(s.state, api::State::Failed, "{s:?}");
    assert!(w.fake.calls().is_empty(), "nothing installed");
    assert_ne!(&w.slot_b()[..4], b"hsqs", "slot B holds no system");
    s.reason.unwrap_or_default()
}

#[test]
fn signatures_are_required() {
    let good = KeyPair::generate();
    let other = KeyPair::generate();
    // Wrong key.
    let w = World::new("sig-wrong");
    let r = refused(&w, |w| w.trust("k", &good), |d| publish(d, "0.2.1", "0.2.1", BOARD, Some(&other)));
    assert!(r.contains("signature"), "{r}");
    // Revoked key.
    let w = World::new("sig-revoked");
    let r = refused(
        &w,
        |w| {
            w.trust("old", &good);
            w.trust("new", &other);
            std::fs::write(w.dir.join("etc/update-keys/revoked"), "old\n").unwrap();
        },
        |d| publish(d, "0.2.1", "0.2.1", BOARD, Some(&good)),
    );
    assert!(r.contains("signature"), "{r}");
    // Every key revoked: nothing installs at all.
    let w = World::new("sig-none");
    let r = refused(
        &w,
        |w| {
            w.trust("old", &good);
            std::fs::write(w.dir.join("etc/update-keys/revoked"), "old\n").unwrap();
        },
        |d| publish(d, "0.2.1", "0.2.1", BOARD, Some(&good)),
    );
    assert!(r.contains("no system key"), "{r}");
    // Unsigned.
    let w = World::new("sig-unsigned");
    let r = refused(&w, |w| w.trust("k", &good), |d| publish(d, "0.2.1", "0.2.1", BOARD, None));
    assert!(r.contains("signature"), "{r}");
    // Signed, but tagged as another version than it says it is.
    let w = World::new("sig-retagged");
    let r = refused(&w, |w| w.trust("k", &good), |d| publish(d, "0.2.1", "0.1.9", BOARD, Some(&good)));
    assert!(r.contains("says it is"), "{r}");
    // Another board's release only.
    let w = World::new("sig-board");
    let r = refused(&w, |w| w.trust("k", &good), |d| publish(d, "0.2.1", "0.2.1", "amd", Some(&good)));
    assert!(r.contains("no manifest for this box"), "{r}");
}

#[test]
fn a_tampered_layer_leaves_the_running_system_alone() {
    let w = World::new("tampered");
    let key = KeyPair::generate();
    w.trust("k", &key);
    publish(&w.dir.join("oci"), "0.2.1", "0.2.1", BOARD, Some(&key));
    // The root layer's bytes change under its digest.
    let d = matte_oci::digest(&rootfs("0.2.1"));
    let blob = w.dir.join("oci/blobs/sha256").join(&d[7..]);
    let mut evil = rootfs("0.2.1");
    evil[40_000] ^= 0xFF;
    std::fs::write(&blob, &evil).unwrap();
    let a_before = std::fs::read(w.dir.join("system_a")).unwrap();
    let mut daemon = w.daemon(Slot::A, "boot-1");
    daemon.startup();
    daemon.check().unwrap();
    let s = daemon.status();
    assert_eq!(s.state, api::State::Failed);
    assert!(s.reason.unwrap().contains("download"));
    assert_eq!(&w.slot_b()[..4096], &[0u8; 4096], "slot B marked bad");
    assert_eq!(std::fs::read(w.dir.join("system_a")).unwrap(), a_before);
    assert!(w.fake.calls().is_empty());
    assert!(state::Persisted::load(&w.paths().state).ready.is_none());
}

#[test]
fn channels_and_no_downgrade() {
    let w = World::new("channels");
    let key = KeyPair::generate();
    w.trust("k", &key);
    publish(&w.dir.join("oci"), "0.2.1-rc.1", "0.2.1-rc.1", BOARD, Some(&key));
    let mut d = w.daemon(Slot::A, "boot-1");
    d.startup();
    d.check().unwrap();
    assert_eq!(state_of(&d), api::State::Idle, "stable doesn't take an rc");
    d.shared.update(|i| i.p.channel = matte_release::Channel::Beta);
    d.check().unwrap();
    assert_eq!(state_of(&d), api::State::Ready);
    assert_eq!(d.status().available.as_deref(), Some("0.2.1-rc.1"));
}

#[test]
fn automatic_only_once_set_up_and_while_on() {
    let w = World::new("automatic");
    let file = w.paths().settings;
    let mut r = matte_settings::Reader::at(file.clone());
    assert!(!daemon::automatic(&mut r), "a new box, before setup");
    let mut s = matte_settings::Settings {
        setup_version: matte_settings::SETUP_VERSION,
        ..Default::default()
    };
    std::fs::write(&file, toml::to_string(&s).unwrap()).unwrap();
    assert!(daemon::automatic(&mut r), "on by default once set up");
    s.automatic_updates = false;
    // Another size: the reader sees the change without waiting a second.
    std::fs::write(&file, toml::to_string(&s).unwrap() + "\n").unwrap();
    assert!(!daemon::automatic(&mut r), "the viewer turned it off");
}

#[test]
fn the_shipped_system_keys_load() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../external/board/common/rootfs-overlay/etc/matte/update-keys");
    let keys = config::keys(&dir).expect("the image's system keys");
    assert!(!keys.is_empty());
}
