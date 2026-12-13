//! UEFI boards: two boot entries, "Matte A" and "Matte B", written through
//! efivarfs (no efibootmgr).
//!
//! - Each entry starts its slot's kernel (`\EFI\matte\matte-<slot>.efi`,
//!   the EFI stub) with `root=PARTLABEL=system_<slot> matte.slot=<slot>`
//!   as its load options; the kernel puts its built-in line first.
//! - Trial: `BootNext`, which the firmware uses for one boot and deletes.
//!   A hang or a crash and a reboot fall back to `BootOrder`.
//! - Good: the slot's entry first in `BootOrder`, and its kernel copied to
//!   `\EFI\BOOT\BOOTX64.EFI`, for firmware that forgets its entries.
//!
//! A variable file is a 4-byte attribute word, then the value; the
//! firmware's own variables are immutable (`chattr +i`) until we clear it.

use super::*;

pub const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// Non-volatile, boot services, runtime.
const ATTRS: u32 = 0x7;
const LOAD_OPTION_ACTIVE: u32 = 1;
const FS_IOC_GETFLAGS: libc::c_ulong = 0x8008_6601;
const FS_IOC_SETFLAGS: libc::c_ulong = 0x4008_6602;
const FS_IMMUTABLE_FL: libc::c_long = 0x10;

/// Where the ESP is on its disk, for the entries' device path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EspPlace {
    pub number: u32,
    pub first: u64,
    pub sectors: u64,
    /// The GPT unique partition GUID, as stored.
    pub guid: [u8; 16],
}

impl EspPlace {
    /// Partition 1 of `disk`, from its GPT.
    pub fn read(disk: &str) -> Result<EspPlace, String> {
        let path = matte_disk::blockdev::dev(disk);
        let mut f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let sector = matte_disk::blockdev::sector_size(&f);
        let g = matte_disk::gpt::Gpt::read(&mut f, sector)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let p = g
            .partitions()
            .into_iter()
            .find(|p| p.number == 1)
            .ok_or("no partition 1")?;
        Ok(EspPlace {
            number: 1,
            first: p.first,
            sectors: p.sectors(),
            guid: p.guid,
        })
    }
}

pub struct Efi {
    current: Slot,
    slot_words: usize,
    vars: PathBuf,
    esp: BootFs,
    place: EspPlace,
}

pub fn description(slot: Slot) -> String {
    format!("Matte {slot}")
}

pub fn kernel_path(slot: Slot) -> String {
    format!("\\EFI\\matte\\matte-{}.efi", slot.letter())
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(|c| c.to_le_bytes())
        .collect()
}

/// An `EFI_LOAD_OPTION` (UEFI 2.10, 3.1.3): active, the description, a
/// device path (the ESP by its GPT GUID, then the file), and the kernel's
/// command line as optional data (UTF-16, as the EFI stub reads it).
pub fn load_option(desc: &str, esp: &EspPlace, file: &str, args: &str) -> Vec<u8> {
    let mut dp = vec![4u8, 1, 42, 0];
    dp.extend_from_slice(&esp.number.to_le_bytes());
    dp.extend_from_slice(&esp.first.to_le_bytes());
    dp.extend_from_slice(&esp.sectors.to_le_bytes());
    dp.extend_from_slice(&esp.guid);
    dp.extend_from_slice(&[0x02, 0x02]); // GPT, GUID signature
    let path = utf16z(file);
    let len = (4 + path.len()) as u16;
    dp.extend_from_slice(&[4, 4]);
    dp.extend_from_slice(&len.to_le_bytes());
    dp.extend_from_slice(&path);
    dp.extend_from_slice(&[0x7f, 0xff, 4, 0]);
    let mut o = Vec::new();
    o.extend_from_slice(&LOAD_OPTION_ACTIVE.to_le_bytes());
    o.extend_from_slice(&(dp.len() as u16).to_le_bytes());
    o.extend_from_slice(&utf16z(desc));
    o.extend_from_slice(&dp);
    o.extend_from_slice(&utf16z(args));
    o
}

/// A load option's description.
pub fn option_description(o: &[u8]) -> Option<String> {
    let units: Vec<u16> = o
        .get(6..)?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16(&units).ok()
}

impl Efi {
    pub fn new(current: Slot, slot_words: usize, vars: PathBuf, esp: BootFs, place: EspPlace) -> Efi {
        Efi {
            current,
            slot_words,
            vars,
            esp,
            place,
        }
    }

    fn var_path(&self, name: &str) -> PathBuf {
        self.vars.join(format!("{name}-{GLOBAL}"))
    }

    fn read_var(&self, name: &str) -> Option<Vec<u8>> {
        let b = std::fs::read(self.var_path(name)).ok()?;
        (b.len() >= 4).then(|| b[4..].to_vec())
    }

    fn mutable(&self, path: &Path) {
        let Ok(f) = std::fs::File::open(path) else {
            return;
        };
        let mut flags: libc::c_long = 0;
        let fd = std::os::fd::AsRawFd::as_raw_fd(&f);
        if unsafe { libc::ioctl(fd, FS_IOC_GETFLAGS as _, &mut flags) } == 0
            && flags & FS_IMMUTABLE_FL != 0
        {
            flags &= !FS_IMMUTABLE_FL;
            unsafe { libc::ioctl(fd, FS_IOC_SETFLAGS as _, &flags) };
        }
    }

    /// One write of the attributes and the value: efivarfs takes a
    /// variable whole or not at all.
    fn write_var(&self, name: &str, value: &[u8]) -> Result<(), String> {
        let path = self.var_path(name);
        self.mutable(&path);
        let mut b = ATTRS.to_le_bytes().to_vec();
        b.extend_from_slice(value);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(&b)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn delete_var(&self, name: &str) {
        let path = self.var_path(name);
        if path.exists() {
            self.mutable(&path);
            if let Err(e) = std::fs::remove_file(&path) {
                log::warn!("{}: {e}", path.display());
            }
        }
    }

    fn boot_order(&self) -> Vec<u16> {
        self.read_var("BootOrder")
            .unwrap_or_default()
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    fn set_boot_order(&self, order: &[u16]) -> Result<(), String> {
        let b: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
        self.write_var("BootOrder", &b)
    }

    /// Every `Boot####` variable: (number, value).
    fn entries(&self) -> Vec<(u16, Vec<u8>)> {
        let suffix = format!("-{GLOBAL}");
        let mut out: Vec<(u16, Vec<u8>)> = std::fs::read_dir(&self.vars)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let hex = n.strip_suffix(&suffix)?.strip_prefix("Boot")?;
                if hex.len() != 4 {
                    return None;
                }
                let num = u16::from_str_radix(hex, 16).ok()?;
                Some((num, self.read_var(&format!("Boot{hex}"))?))
            })
            .collect();
        out.sort();
        out
    }

    fn option_for(&self, slot: Slot) -> Vec<u8> {
        load_option(
            &description(slot),
            &self.place,
            &kernel_path(slot),
            &crate::slot::root_args(slot, None),
        )
    }

    /// The entries of both slots, made or rewritten as they should be; in
    /// `BootOrder`, ahead of everything, `good` first, if they weren't
    /// there. Returns (A's number, B's number).
    pub fn ensure_entries(&self, good: Slot) -> Result<(u16, u16), String> {
        let mut entries = self.entries();
        let mut nums = [0u16; 2];
        for (i, slot) in [Slot::A, Slot::B].into_iter().enumerate() {
            let want = self.option_for(slot);
            let desc = description(slot);
            let found = entries
                .iter()
                .find(|(_, v)| option_description(v).as_deref() == Some(desc.as_str()))
                .cloned();
            nums[i] = match found {
                Some((n, v)) => {
                    if v != want {
                        self.write_var(&format!("Boot{n:04X}"), &want)?;
                    }
                    n
                }
                None => {
                    let n = (0..=0xFFFFu16)
                        .find(|n| !entries.iter().any(|(e, _)| e == n))
                        .ok_or("no free boot entry number")?;
                    self.write_var(&format!("Boot{n:04X}"), &want)?;
                    log::info!("boot entry Boot{n:04X}: {desc}");
                    entries.push((n, want));
                    n
                }
            };
        }
        let mut order = self.boot_order();
        let (g, o) = match good {
            Slot::A => (nums[0], nums[1]),
            Slot::B => (nums[1], nums[0]),
        };
        let mut changed = false;
        if !order.contains(&o) {
            order.insert(0, o);
            changed = true;
        }
        if !order.contains(&g) {
            order.insert(0, g);
            changed = true;
        }
        if changed {
            self.set_boot_order(&order)?;
        }
        Ok((nums[0], nums[1]))
    }

    /// The slot whose entry comes first in `BootOrder`.
    fn good_slot(&self) -> Option<Slot> {
        let (mut a, mut b) = (None, None);
        for (n, v) in self.entries() {
            match option_description(&v) {
                Some(d) if d == description(Slot::A) => a = Some(n),
                Some(d) if d == description(Slot::B) => b = Some(n),
                _ => {}
            }
        }
        let order = self.boot_order();
        let pos = |x: Option<u16>| x.and_then(|n| order.iter().position(|&o| o == n));
        match (pos(a), pos(b)) {
            (Some(x), Some(y)) => Some(if x < y { Slot::A } else { Slot::B }),
            (Some(_), None) => Some(Slot::A),
            (None, Some(_)) => Some(Slot::B),
            _ => None,
        }
    }

    fn number(&self, slot: Slot) -> Result<u16, String> {
        let good = self.good_slot().unwrap_or(self.current);
        let (a, b) = self.ensure_entries(good)?;
        Ok(match slot {
            Slot::A => a,
            Slot::B => b,
        })
    }
}

impl BootControl for Efi {
    fn name(&self) -> &'static str {
        "UEFI"
    }

    fn current(&self) -> Slot {
        self.current
    }

    fn kernel_media_type(&self) -> &'static str {
        KERNEL
    }

    fn startup(&mut self) {
        let good = self.good_slot().unwrap_or(self.current);
        if let Err(e) = self.ensure_entries(good) {
            log::error!("boot entries: {e}");
        }
        if self.slot_words < 2 {
            log::warn!(
                "started without its boot entry's options (the firmware's fallback, \
                 EFI/BOOT/BOOTX64.EFI): the entries are made again for the next boot"
            );
        }
    }

    fn install_kernel(&mut self, slot: Slot, layer: &[u8]) -> Result<(), String> {
        if slot == self.current {
            return Err("never the running system's kernel".into());
        }
        let esp = self.esp.open()?;
        let rel = kernel_path(slot).replace('\\', "/");
        write_file(&esp.path().join(rel.trim_start_matches('/')), layer)
    }

    fn try_next_boot(&mut self, slot: Slot) -> Result<(), String> {
        let n = self.number(slot)?;
        self.write_var("BootNext", &n.to_le_bytes())
    }

    fn mark_good(&mut self, slot: Slot) -> Result<(), String> {
        let (a, b) = self.ensure_entries(slot)?;
        let (g, o) = match slot {
            Slot::A => (a, b),
            Slot::B => (b, a),
        };
        let mut order = self.boot_order();
        let at = order
            .iter()
            .position(|&n| n == g || n == o)
            .unwrap_or(0);
        order.retain(|&n| n != g && n != o);
        order.insert(at.min(order.len()), o);
        order.insert(at.min(order.len()), g);
        self.set_boot_order(&order)?;
        self.delete_var("BootNext");
        // The fallback copy.
        let esp = self.esp.open()?;
        let kernel = esp
            .path()
            .join(kernel_path(slot).replace('\\', "/").trim_start_matches('/'));
        match std::fs::read(&kernel) {
            Ok(k) => write_file(&esp.path().join("EFI/BOOT/BOOTX64.EFI"), &k)?,
            Err(e) => log::warn!("{}: {e}; the fallback copy stays as it was", kernel.display()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place() -> EspPlace {
        EspPlace {
            number: 1,
            first: 2048,
            sectors: 524288,
            guid: [0x11; 16],
        }
    }

    #[test]
    fn load_option_encoding() {
        let o = load_option("Matte A", &place(), "\\EFI\\matte\\matte-a.efi", "root=x");
        // Attributes, then the device path's length.
        assert_eq!(&o[0..4], &1u32.to_le_bytes());
        let dp_len = u16::from_le_bytes([o[4], o[5]]) as usize;
        let desc_len = (7 + 1) * 2;
        assert_eq!(option_description(&o).as_deref(), Some("Matte A"));
        let dp = &o[6 + desc_len..6 + desc_len + dp_len];
        // Hard drive node: type 4, subtype 1, 42 bytes, partition 1, its
        // start and size, the GUID, GPT, GUID signature.
        assert_eq!(&dp[0..4], &[4, 1, 42, 0]);
        assert_eq!(&dp[4..8], &1u32.to_le_bytes());
        assert_eq!(&dp[8..16], &2048u64.to_le_bytes());
        assert_eq!(&dp[16..24], &524288u64.to_le_bytes());
        assert_eq!(&dp[24..40], &[0x11; 16]);
        assert_eq!(&dp[40..42], &[2, 2]);
        // File path node, UTF-16 with its terminator.
        let path_len = ("\\EFI\\matte\\matte-a.efi".len() + 1) * 2;
        assert_eq!(&dp[42..44], &[4, 4]);
        assert_eq!(u16::from_le_bytes([dp[44], dp[45]]) as usize, 4 + path_len);
        assert_eq!(dp[46], b'\\');
        assert_eq!(dp[47], 0);
        // End node, then the command line.
        assert_eq!(&dp[dp.len() - 4..], &[0x7f, 0xff, 4, 0]);
        let args = &o[6 + desc_len + dp_len..];
        assert_eq!(args, utf16z("root=x").as_slice());
    }

    fn efi(dir: &Path, current: Slot) -> Efi {
        let vars = dir.join("vars");
        let esp = dir.join("esp");
        std::fs::create_dir_all(&vars).unwrap();
        std::fs::create_dir_all(esp.join("EFI/BOOT")).unwrap();
        Efi::new(current, 2, vars, BootFs::Dir(esp), place())
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-updated-efi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn entries_trial_and_good() {
        let dir = tempdir("flow");
        let mut e = efi(&dir, Slot::A);
        // The firmware's own entry (Windows, a USB stick) and order.
        e.write_var("Boot0000", &load_option("Other", &place(), "\\x.efi", ""))
            .unwrap();
        e.set_boot_order(&[0]).unwrap();
        e.startup();
        let order = e.boot_order();
        assert_eq!(order.len(), 3);
        assert_eq!(order[2], 0, "ours go first, the firmware's after");
        assert_eq!(e.good_slot(), Some(Slot::A));
        let raw = std::fs::read(e.var_path("BootOrder")).unwrap();
        assert_eq!(&raw[..4], &7u32.to_le_bytes(), "attributes first");
        // Again: nothing changes.
        e.startup();
        assert_eq!(e.boot_order(), order);

        e.install_kernel(Slot::B, b"kernel b").unwrap();
        assert!(e.install_kernel(Slot::A, b"x").is_err());
        assert_eq!(
            std::fs::read(dir.join("esp/EFI/matte/matte-b.efi")).unwrap(),
            b"kernel b"
        );
        e.try_next_boot(Slot::B).unwrap();
        let next = e.read_var("BootNext").unwrap();
        let b_num = order[1];
        assert_eq!(next, b_num.to_le_bytes());
        // Still A by BootOrder: a failed trial comes back to it.
        assert_eq!(e.good_slot(), Some(Slot::A));

        // The trial worked, running B.
        let mut e = efi(&dir, Slot::B);
        e.mark_good(Slot::B).unwrap();
        assert_eq!(e.good_slot(), Some(Slot::B));
        assert_eq!(e.boot_order(), vec![order[1], order[0], 0]);
        assert!(e.read_var("BootNext").is_none());
        assert_eq!(
            std::fs::read(dir.join("esp/EFI/BOOT/BOOTX64.EFI")).unwrap(),
            b"kernel b"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_entry_is_rewritten() {
        let dir = tempdir("stale");
        let e = efi(&dir, Slot::A);
        e.write_var(
            "Boot0003",
            &load_option("Matte A", &place(), "\\old.efi", "root=/dev/sda2"),
        )
        .unwrap();
        let (a, _) = e.ensure_entries(Slot::A).unwrap();
        assert_eq!(a, 3);
        assert_eq!(e.read_var("Boot0003").unwrap(), e.option_for(Slot::A));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
