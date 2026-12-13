//! The Raspberry Pis: each slot's boot files (kernel, device trees,
//! overlays, cmdline.txt) in a folder of the boot partition, `a/` or `b/`,
//! which the firmware reads through `os_prefix`.
//!
//! - `config.txt` names the good slot; everything else is in `common.txt`,
//!   which it includes.
//! - Pi 4 and 5: `tryboot.txt` names the other slot, and a reboot with
//!   `0 tryboot` makes the firmware read it instead of config.txt, once.
//! - Pi 3: no tryboot, so config.txt is switched directly; a system that
//!   doesn't start means flashing the card again.
//!
//! config.txt is rewritten through a temporary file and a rename, the
//! previous one kept as `config-prev.txt`: FAT renames are not atomic, and
//! a torn config.txt would leave the firmware with its defaults.

use super::*;
use crate::slot::root_args;

/// What a slot's `cmdline.txt` in the kernel layer says in place of its
/// root and slot.
pub const ROOT_PLACEHOLDER: &str = "@ROOT@";

pub struct Pi {
    current: Slot,
    tryboot: bool,
    fs: BootFs,
    /// The Pi 3's MBR disk signature: its root is found by PARTUUID.
    mbr: Option<u32>,
}

/// The MBR disk signature of `disk` if its table is an MBR (the Pi 3).
pub fn mbr_signature(disk: &str) -> Option<u32> {
    let mut f = std::fs::File::open(matte_disk::blockdev::dev(disk)).ok()?;
    let m = matte_disk::mbr::Mbr::read(&mut f).ok()?;
    (!m.is_protective()).then(|| m.signature())
}

/// config.txt (or tryboot.txt) for a slot.
pub fn config_for(slot: Slot) -> String {
    format!(
        "# Written by matte-updated: the system that starts (decision 0054).\n\
         # The settings are in common.txt; the kernel, device trees, overlays\n\
         # and cmdline.txt in {l}/.\n\
         include common.txt\n\
         os_prefix={l}/\n",
        l = slot.letter()
    )
}

impl Pi {
    pub fn new(current: Slot, tryboot: bool, fs: BootFs, mbr: Option<u32>) -> Pi {
        Pi {
            current,
            tryboot,
            fs,
            mbr,
        }
    }
}

/// Unpack a tar of boot files into `dir`: regular files and folders only,
/// no absolute paths, no `..`.
fn unpack(layer: &[u8], dir: &Path) -> Result<(), String> {
    let mut a = tar::Archive::new(layer);
    let entries = a.entries().map_err(|e| format!("kernel layer: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("kernel layer: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("kernel layer: {e}"))?
            .into_owned();
        let safe = path.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
        if !safe {
            return Err(format!("kernel layer: {} is outside its folder", path.display()));
        }
        let to = dir.join(&path);
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                std::fs::create_dir_all(&to).map_err(|e| format!("{}: {e}", to.display()))?
            }
            tar::EntryType::Regular => {
                if let Some(p) = to.parent() {
                    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                let mut f = std::fs::File::create(&to).map_err(|e| format!("{}: {e}", to.display()))?;
                std::io::copy(&mut entry, &mut f).map_err(|e| format!("{}: {e}", to.display()))?;
                f.sync_all().map_err(|e| format!("{}: {e}", to.display()))?;
            }
            other => {
                return Err(format!(
                    "kernel layer: {} is a {other:?}, not a file",
                    path.display()
                ))
            }
        }
    }
    Ok(())
}

impl BootControl for Pi {
    fn name(&self) -> &'static str {
        if self.tryboot {
            "Raspberry Pi tryboot"
        } else {
            "Raspberry Pi (no tryboot)"
        }
    }

    fn current(&self) -> Slot {
        self.current
    }

    fn kernel_media_type(&self) -> &'static str {
        KERNEL_TAR
    }

    fn reboot(&self) -> Reboot {
        if self.tryboot {
            Reboot::Tryboot
        } else {
            Reboot::Plain
        }
    }

    fn rolls_back(&self) -> bool {
        self.tryboot
    }

    fn install_kernel(&mut self, slot: Slot, layer: &[u8]) -> Result<(), String> {
        if slot == self.current {
            return Err("never the running system's boot files".into());
        }
        let boot = self.fs.open()?;
        let l = slot.letter();
        let (new, live, old) = (
            boot.path().join(format!("{l}.new")),
            boot.path().join(l),
            boot.path().join(format!("{l}.old")),
        );
        let _ = std::fs::remove_dir_all(&new);
        let _ = std::fs::remove_dir_all(&old);
        std::fs::create_dir_all(&new).map_err(|e| format!("{}: {e}", new.display()))?;
        unpack(layer, &new)?;
        let cmdline = new.join("cmdline.txt");
        let text = std::fs::read_to_string(&cmdline)
            .map_err(|_| "kernel layer: no cmdline.txt".to_string())?;
        if !text.contains(ROOT_PLACEHOLDER) {
            return Err(format!("kernel layer: cmdline.txt has no {ROOT_PLACEHOLDER}"));
        }
        let text = text.replace(ROOT_PLACEHOLDER, &root_args(slot, self.mbr));
        write_file(&cmdline, text.trim_end().as_bytes())?;
        if live.exists() {
            std::fs::rename(&live, &old).map_err(|e| format!("{}: {e}", live.display()))?;
        }
        std::fs::rename(&new, &live).map_err(|e| format!("{}: {e}", new.display()))?;
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    }

    fn try_next_boot(&mut self, slot: Slot) -> Result<(), String> {
        if !self.tryboot {
            return self.mark_good(slot);
        }
        let boot = self.fs.open()?;
        write_file(&boot.path().join("tryboot.txt"), config_for(slot).as_bytes())
    }

    fn mark_good(&mut self, slot: Slot) -> Result<(), String> {
        let boot = self.fs.open()?;
        let config = boot.path().join("config.txt");
        let want = config_for(slot);
        if std::fs::read_to_string(&config).ok().as_deref() == Some(want.as_str()) {
            return Ok(());
        }
        if let Ok(old) = std::fs::read(&config) {
            write_file(&boot.path().join("config-prev.txt"), &old)?;
        }
        write_file(&config, want.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-updated-pi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn tryboot_flow() {
        let dir = tempdir("tryboot");
        std::fs::write(dir.join("config.txt"), config_for(Slot::A)).unwrap();
        let mut p = Pi::new(Slot::A, true, BootFs::Dir(dir.clone()), None);
        let layer = tar_of(&[
            ("Image", b"kernel"),
            ("overlays/vc4.dtbo", b"dt"),
            ("cmdline.txt", b"@ROOT@ ro rootwait quiet\n"),
        ]);
        assert!(p.install_kernel(Slot::A, &layer).is_err());
        p.install_kernel(Slot::B, &layer).unwrap();
        assert_eq!(std::fs::read(dir.join("b/Image")).unwrap(), b"kernel");
        assert_eq!(std::fs::read(dir.join("b/overlays/vc4.dtbo")).unwrap(), b"dt");
        assert_eq!(
            std::fs::read_to_string(dir.join("b/cmdline.txt")).unwrap(),
            "root=PARTLABEL=system_b matte.slot=b ro rootwait quiet"
        );
        // Installing again replaces the folder whole.
        p.install_kernel(Slot::B, &tar_of(&[("Image", b"k2"), ("cmdline.txt", b"@ROOT@")]))
            .unwrap();
        assert!(!dir.join("b/overlays").exists());
        assert!(!dir.join("b.new").exists() && !dir.join("b.old").exists());
        p.try_next_boot(Slot::B).unwrap();
        assert!(std::fs::read_to_string(dir.join("tryboot.txt"))
            .unwrap()
            .contains("os_prefix=b/"));
        assert!(std::fs::read_to_string(dir.join("config.txt"))
            .unwrap()
            .contains("os_prefix=a/"));
        assert_eq!(p.reboot(), Reboot::Tryboot);
        let mut p = Pi::new(Slot::B, true, BootFs::Dir(dir.clone()), None);
        p.mark_good(Slot::B).unwrap();
        assert!(std::fs::read_to_string(dir.join("config.txt"))
            .unwrap()
            .contains("os_prefix=b/"));
        assert!(std::fs::read_to_string(dir.join("config-prev.txt"))
            .unwrap()
            .contains("os_prefix=a/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pi3_switches_directly_and_finds_root_by_partuuid() {
        let dir = tempdir("pi3");
        std::fs::write(dir.join("config.txt"), config_for(Slot::A)).unwrap();
        let mut p = Pi::new(Slot::A, false, BootFs::Dir(dir.clone()), Some(0x7476f533));
        p.install_kernel(Slot::B, &tar_of(&[("Image", b"k"), ("cmdline.txt", b"@ROOT@ ro")]))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("b/cmdline.txt")).unwrap(),
            "root=PARTUUID=7476f533-03 matte.slot=b ro"
        );
        p.try_next_boot(Slot::B).unwrap();
        assert!(!dir.join("tryboot.txt").exists());
        assert!(std::fs::read_to_string(dir.join("config.txt"))
            .unwrap()
            .contains("os_prefix=b/"));
        assert!(!p.rolls_back());
        assert_eq!(p.reboot(), Reboot::Plain);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_layer_reaching_outside_is_refused() {
        let dir = tempdir("evil");
        let mut p = Pi::new(Slot::A, true, BootFs::Dir(dir.clone()), None);
        // tar::Builder refuses "..", so write the header by hand.
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"../escape.tx");
        h.set_size(1);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        let mut layer = h.as_bytes().to_vec();
        layer.extend_from_slice(&[b'x'; 512]);
        layer.extend_from_slice(&[0; 1024]);
        assert!(p.install_kernel(Slot::B, &layer).is_err());
        assert!(!dir.parent().unwrap().join("escape.tx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
