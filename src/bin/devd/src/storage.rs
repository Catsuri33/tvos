//! Storage volumes: which block devices are drives the user plugged in (as
//! opposed to the system disk), what is on them, and mounting them as
//! `policy/storage.toml` says.
//!
//! The system disk is recognised by what the system mounted at boot: every
//! disk holding a filesystem from /proc/self/mountinfo is off limits, all of
//! its partitions included (on the AMD box that also covers the EFI
//! partition). Labels in `system_labels` are excluded wherever they appear.

use std::collections::{BTreeMap, HashSet};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use tvos_ipc::{Volume, VolumeState};
use tvos_policy::StoragePolicy;

// ---------------------------------------------------------------- probe ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// Kernel filesystem name for the ones we can mount (vfat, exfat, ntfs3,
    /// ext4); a descriptive name for the others (btrfs, swap, ...).
    pub fstype: String,
    pub label: Option<String>,
}

/// Bytes needed from the start of the device to recognise every format below
/// (the btrfs superblock magic is at 64 KiB + 64).
pub const PROBE_LEN: usize = 0x10048;

fn at(b: &[u8], off: usize, len: usize) -> Option<&[u8]> {
    b.get(off..off + len)
}

fn u16le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(at(b, off, 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(at(b, off, 4)?.try_into().ok()?))
}

fn text_label(raw: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(raw);
    let s = s.trim_end_matches(['\0', ' ']).trim();
    (!s.is_empty() && s != "NO NAME").then(|| s.to_string())
}

/// Identify the filesystem from the first [`PROBE_LEN`] bytes. `read_at`
/// fetches more of the device when a format keeps its label elsewhere
/// (exFAT).
pub fn probe(head: &[u8], read_at: impl Fn(u64, &mut [u8]) -> io::Result<()>) -> Option<Probe> {
    let p = |fstype: &str, label: Option<String>| {
        Some(Probe {
            fstype: fstype.into(),
            label,
        })
    };
    // ext2/3/4: one driver mounts all three.
    if u16le(head, 1024 + 0x38) == Some(0xEF53) {
        return p("ext4", at(head, 1024 + 0x78, 16).and_then(text_label));
    }
    if at(head, 3, 8) == Some(b"EXFAT   ") {
        return p("exfat", exfat_label(head, read_at));
    }
    if at(head, 3, 8) == Some(b"NTFS    ") {
        // The NTFS label lives in the $Volume MFT record; not worth parsing.
        return p("ntfs3", None);
    }
    if at(head, 510, 2) == Some(&[0x55, 0xAA]) {
        if at(head, 82, 5) == Some(b"FAT32") {
            return p("vfat", at(head, 71, 11).and_then(text_label));
        }
        if at(head, 54, 3) == Some(b"FAT") {
            return p("vfat", at(head, 43, 11).and_then(text_label));
        }
    }
    if at(head, 0, 4) == Some(b"hsqs") {
        return p("squashfs", None);
    }
    if at(head, 0, 4) == Some(b"XFSB") {
        return p("xfs", at(head, 108, 12).and_then(text_label));
    }
    if at(head, 0x10040, 8) == Some(b"_BHRfS_M") {
        return p("btrfs", None);
    }
    if at(head, 4096 - 10, 10) == Some(b"SWAPSPACE2") {
        return p("swap", None);
    }
    if at(head, 32769, 5) == Some(b"CD001") {
        return p("iso9660", None);
    }
    None
}

/// exFAT keeps its label as a "volume label" entry (type 0x83) in the root
/// directory.
fn exfat_label(head: &[u8], read_at: impl Fn(u64, &mut [u8]) -> io::Result<()>) -> Option<String> {
    let heap = u32le(head, 88)? as u64;
    let root = u32le(head, 96)? as u64;
    let bps = *head.get(108)? as u32;
    let spc = *head.get(109)? as u32;
    if !(9..=12).contains(&bps) || spc > 25 || root < 2 {
        return None;
    }
    let cluster = (1u64 << (bps + spc)).min(64 * 1024) as usize;
    let off = (heap + ((root - 2) << spc)) << bps;
    let mut buf = vec![0u8; cluster];
    read_at(off, &mut buf).ok()?;
    for e in buf.chunks_exact(32) {
        match e[0] {
            0x00 => break,
            0x83 => {
                let n = (e[1] as usize).min(11);
                let units: Vec<u16> = (0..n)
                    .map(|i| u16::from_le_bytes([e[2 + 2 * i], e[3 + 2 * i]]))
                    .collect();
                let s = String::from_utf16_lossy(&units);
                return (!s.trim().is_empty()).then(|| s.trim().to_string());
            }
            _ => {}
        }
    }
    None
}

fn probe_device(dev: &Path) -> io::Result<Option<Probe>> {
    let f = File::open(dev)?;
    let mut head = vec![0u8; PROBE_LEN];
    // Short devices (tiny partitions) just leave the tail zeroed.
    let mut got = 0;
    while got < head.len() {
        match f.read_at(&mut head[got..], got as u64)? {
            0 => break,
            n => got += n,
        }
    }
    Ok(probe(&head, |off, buf| f.read_exact_at(buf, off)))
}

// --------------------------------------------------------- system disks ----

/// `major:minor` and mount point of every mounted filesystem.
pub fn parse_mountinfo(text: &str) -> Vec<((u32, u32), String)> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            let (_, _, devno, _, mountpoint) =
                (f.next()?, f.next()?, f.next()?, f.next()?, f.next()?);
            let (ma, mi) = devno.split_once(':')?;
            Some((
                (ma.parse().ok()?, mi.parse().ok()?),
                mountpoint.replace("\\040", " "),
            ))
        })
        .collect()
}

/// The sysfs view of block devices, so the rules can be tested on a fake.
pub trait BlockSys {
    /// Every block device name (disks and partitions).
    fn names(&self) -> Vec<String>;
    /// Disk a device belongs to (itself for a whole disk).
    fn disk_of(&self, name: &str) -> Option<String>;
    fn is_partition(&self, name: &str) -> bool;
    /// Backed by hardware (has a `device` link), not loop/ram/zram/dm.
    fn is_physical(&self, disk: &str) -> bool;
    fn size_bytes(&self, name: &str) -> u64;
    /// Device name for a `major:minor` number.
    fn name_of(&self, devno: (u32, u32)) -> Option<String>;
}

pub struct Sysfs;

impl Sysfs {
    fn dir(name: &str) -> Option<PathBuf> {
        std::fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()
    }
}

impl BlockSys for Sysfs {
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir("/sys/class/block")
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
    fn disk_of(&self, name: &str) -> Option<String> {
        let dir = Self::dir(name)?;
        if dir.join("partition").exists() {
            Some(dir.parent()?.file_name()?.to_string_lossy().into_owned())
        } else {
            Some(name.to_string())
        }
    }
    fn is_partition(&self, name: &str) -> bool {
        Self::dir(name).is_some_and(|d| d.join("partition").exists())
    }
    fn is_physical(&self, disk: &str) -> bool {
        Self::dir(disk).is_some_and(|d| d.join("device").exists())
    }
    fn size_bytes(&self, name: &str) -> u64 {
        Self::dir(name)
            .and_then(|d| std::fs::read_to_string(d.join("size")).ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
            * 512
    }
    fn name_of(&self, (ma, mi): (u32, u32)) -> Option<String> {
        let p = std::fs::canonicalize(format!("/sys/dev/block/{ma}:{mi}")).ok()?;
        Some(p.file_name()?.to_string_lossy().into_owned())
    }
}

/// Disks holding something the system mounted (mount points under our own
/// `mount_root` don't count: those are drives devd mounted before a restart).
pub fn system_disks(
    sys: &dyn BlockSys,
    mounts: &[((u32, u32), String)],
    mount_root: &Path,
) -> HashSet<String> {
    mounts
        .iter()
        .filter(|(_, mp)| !Path::new(mp).starts_with(mount_root))
        .filter_map(|(devno, _)| sys.name_of(*devno))
        .filter_map(|n| sys.disk_of(&n))
        .collect()
}

/// Should this block device be looked at as a user drive?
pub fn is_candidate(sys: &dyn BlockSys, system: &HashSet<String>, name: &str) -> bool {
    let Some(disk) = sys.disk_of(name) else {
        return false;
    };
    if system.contains(&disk) || !sys.is_physical(&disk) || sys.size_bytes(name) == 0 {
        return false;
    }
    if !sys.is_partition(name) {
        // A whole disk counts only without a partition table ("superfloppy"
        // sticks); otherwise its partitions are the candidates.
        let has_parts = sys
            .names()
            .iter()
            .any(|n| n != name && sys.is_partition(n) && sys.disk_of(n).as_deref() == Some(name));
        if has_parts {
            return false;
        }
    }
    true
}

// --------------------------------------------------------------- volumes ----

pub struct Storage {
    policy: StoragePolicy,
    manage: bool,
    system: HashSet<String>,
    volumes: BTreeMap<String, Volume>,
}

impl Storage {
    pub fn new(policy: StoragePolicy, manage: bool) -> Self {
        Self {
            policy,
            manage,
            system: HashSet::new(),
            volumes: BTreeMap::new(),
        }
    }

    pub fn volumes(&self) -> Vec<Volume> {
        self.volumes.values().cloned().collect()
    }

    /// Boot: forget mounts from a previous run, find the system disks, then
    /// look at every block device.
    pub fn scan(&mut self) {
        if self.manage {
            self.clear_mount_root();
        }
        let mounts = std::fs::read_to_string("/proc/self/mountinfo")
            .map(|t| parse_mountinfo(&t))
            .unwrap_or_default();
        self.system = system_disks(&Sysfs, &mounts, &self.policy.mount_root);
        let mut sys: Vec<&String> = self.system.iter().collect();
        sys.sort();
        log::info!("storage: system disks {sys:?} are never shown");
        for name in Sysfs.names() {
            self.add(&name);
        }
    }

    /// After lost uevents: drop volumes whose device is gone, add the new
    /// ones. Mounts that are still there are kept.
    pub fn rescan(&mut self) -> bool {
        let present = Sysfs.names();
        let gone: Vec<String> = self
            .volumes
            .keys()
            .filter(|n| !present.contains(n))
            .cloned()
            .collect();
        let mut changed = false;
        for n in gone {
            changed |= self.remove(&n);
        }
        for n in present {
            changed |= self.add(&n);
        }
        changed
    }

    fn clear_mount_root(&self) {
        let Ok(dir) = std::fs::read_dir(&self.policy.mount_root) else {
            return;
        };
        for e in dir.flatten() {
            if let Ok(c) = CString::new(e.path().as_os_str().as_encoded_bytes()) {
                unsafe { libc::umount2(c.as_ptr(), libc::MNT_DETACH) };
            }
            let _ = std::fs::remove_dir(e.path());
        }
    }

    /// A block device appeared. Returns whether the volume list changed.
    pub fn add(&mut self, name: &str) -> bool {
        if self.volumes.contains_key(name) || !is_candidate(&Sysfs, &self.system, name) {
            return false;
        }
        let dev = Path::new("/dev").join(name);
        let probe = match probe_device(&dev) {
            Ok(Some(p)) => p,
            Ok(None) => {
                log::info!("storage: {name}: no filesystem found");
                return false;
            }
            Err(e) => {
                log::warn!("storage: {name}: {e}");
                return false;
            }
        };
        if probe
            .label
            .as_ref()
            .is_some_and(|l| self.policy.system_labels.contains(l))
        {
            log::info!(
                "storage: {name}: label {:?} belongs to the system, skipped",
                probe.label
            );
            return false;
        }
        let fs = self.policy.fs(&probe.fstype);
        let format = fs
            .map(|f| f.name.clone())
            .unwrap_or_else(|| probe.fstype.clone());
        let state = match fs {
            None => VolumeState::Unsupported,
            Some(_) if !self.manage => VolumeState::NotMounted,
            Some(fs) => match self.mount(name, &dev, &fs.fstype, &fs.options) {
                Ok(state) => state,
                Err(e) => VolumeState::Failed {
                    message: e.to_string(),
                },
            },
        };
        log::info!("storage: {name}: {format} {:?} -> {state:?}", probe.label);
        self.volumes.insert(
            name.to_string(),
            Volume {
                id: name.to_string(),
                label: probe.label,
                fstype: probe.fstype,
                format,
                size_bytes: Sysfs.size_bytes(name),
                state,
            },
        );
        true
    }

    fn mount(
        &self,
        name: &str,
        dev: &Path,
        fstype: &str,
        options: &str,
    ) -> io::Result<VolumeState> {
        let target = self.policy.mount_root.join(name);
        std::fs::create_dir_all(&target)?;
        let mut flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC | libc::MS_NOATIME;
        if self.policy.read_only {
            flags |= libc::MS_RDONLY;
        }
        let c = |s: &str| CString::new(s).map_err(io::Error::other);
        let (src, tgt) = (c(&dev.to_string_lossy())?, c(&target.to_string_lossy())?);
        let (fst, data) = (c(fstype)?, c(options)?);
        let r = unsafe {
            libc::mount(
                src.as_ptr(),
                tgt.as_ptr(),
                fst.as_ptr(),
                flags,
                data.as_ptr() as *const libc::c_void,
            )
        };
        if r != 0 {
            let e = io::Error::last_os_error();
            let _ = std::fs::remove_dir(&target);
            return Err(e);
        }
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        let free = if unsafe { libc::statvfs(tgt.as_ptr(), &mut st) } == 0 {
            st.f_bavail as u64 * st.f_frsize as u64
        } else {
            0
        };
        Ok(VolumeState::Mounted {
            path: target.to_string_lossy().into_owned(),
            read_only: self.policy.read_only,
            free_bytes: free,
        })
    }

    /// A block device went away (drive unplugged, card pulled).
    pub fn remove(&mut self, name: &str) -> bool {
        let Some(v) = self.volumes.remove(name) else {
            return false;
        };
        if let VolumeState::Mounted { path, .. } = &v.state {
            // Lazy: the device is already gone, and the shell may still have
            // a directory open.
            if let Ok(c) = CString::new(path.as_str()) {
                unsafe { libc::umount2(c.as_ptr(), libc::MNT_DETACH) };
            }
            let _ = std::fs::remove_dir(path);
        }
        log::info!("storage: {name} removed");
        true
    }

    /// Media changed on a disk (card swapped in a reader): look again at the
    /// disk and its partitions.
    pub fn change(&mut self, disk: &str) -> bool {
        let known: Vec<String> = self.volumes.keys().cloned().collect();
        let (stale, fresh) = on_disk(&Sysfs, &known, disk);
        let mut changed = false;
        for n in stale {
            changed |= self.remove(&n);
        }
        for n in fresh {
            changed |= self.add(&n);
        }
        changed
    }
}

/// When the media in `disk` changed: the volumes to drop (on that disk, or
/// whose device is gone) and the devices to look at again.
pub fn on_disk(sys: &dyn BlockSys, volumes: &[String], disk: &str) -> (Vec<String>, Vec<String>) {
    let stale = volumes
        .iter()
        .filter(|n| sys.disk_of(n).is_none_or(|d| d == disk) || n.as_str() == disk)
        .cloned()
        .collect();
    let fresh = sys
        .names()
        .into_iter()
        .filter(|n| n == disk || sys.disk_of(n).as_deref() == Some(disk))
        .collect();
    (stale, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn no_read(_: u64, _: &mut [u8]) -> io::Result<()> {
        Err(io::ErrorKind::UnexpectedEof.into())
    }

    fn head() -> Vec<u8> {
        vec![0u8; PROBE_LEN]
    }

    #[test]
    fn probes_ext4_with_label() {
        let mut b = head();
        b[1024 + 0x38..1024 + 0x3a].copy_from_slice(&0xEF53u16.to_le_bytes());
        b[1024 + 0x78..1024 + 0x7c].copy_from_slice(b"data");
        assert_eq!(
            probe(&b, no_read),
            Some(Probe {
                fstype: "ext4".into(),
                label: Some("data".into())
            })
        );
    }

    #[test]
    fn probes_fat32_and_fat16() {
        let mut b = head();
        b[510] = 0x55;
        b[511] = 0xAA;
        b[82..90].copy_from_slice(b"FAT32   ");
        b[71..82].copy_from_slice(b"MOVIES     ");
        assert_eq!(
            probe(&b, no_read),
            Some(Probe {
                fstype: "vfat".into(),
                label: Some("MOVIES".into())
            })
        );

        let mut b = head();
        b[510] = 0x55;
        b[511] = 0xAA;
        b[54..62].copy_from_slice(b"FAT16   ");
        b[43..54].copy_from_slice(b"NO NAME    ");
        assert_eq!(
            probe(&b, no_read),
            Some(Probe {
                fstype: "vfat".into(),
                label: None
            })
        );
    }

    #[test]
    fn mbr_alone_is_not_a_filesystem() {
        let mut b = head();
        b[510] = 0x55;
        b[511] = 0xAA;
        assert_eq!(probe(&b, no_read), None);
    }

    #[test]
    fn probes_exfat_label_from_root_directory() {
        let mut b = head();
        b[3..11].copy_from_slice(b"EXFAT   ");
        b[88..92].copy_from_slice(&64u32.to_le_bytes()); // cluster heap at sector 64
        b[96..100].copy_from_slice(&4u32.to_le_bytes()); // root dir in cluster 4
        b[108] = 9; // 512-byte sectors
        b[109] = 3; // 8 sectors per cluster
        let root_off = (64 + (2 << 3)) << 9;
        let mut dev = vec![0u8; root_off + 4096];
        dev[root_off + 32] = 0x83;
        dev[root_off + 33] = 4;
        for (i, ch) in "Trip".encode_utf16().enumerate() {
            dev[root_off + 34 + 2 * i..root_off + 36 + 2 * i].copy_from_slice(&ch.to_le_bytes());
        }
        dev[root_off] = 0x81; // allocation bitmap entry before the label
        let read = |off: u64, buf: &mut [u8]| {
            buf.copy_from_slice(&dev[off as usize..off as usize + buf.len()]);
            Ok(())
        };
        assert_eq!(
            probe(&b, read),
            Some(Probe {
                fstype: "exfat".into(),
                label: Some("Trip".into())
            })
        );
    }

    #[test]
    fn recognises_formats_it_will_not_mount() {
        let mut b = head();
        b[0..4].copy_from_slice(b"hsqs");
        assert_eq!(probe(&b, no_read).unwrap().fstype, "squashfs");
        let mut b = head();
        b[4086..4096].copy_from_slice(b"SWAPSPACE2");
        assert_eq!(probe(&b, no_read).unwrap().fstype, "swap");
    }

    #[test]
    fn parses_mountinfo() {
        let t = "22 1 253:0 / / ro,relatime - squashfs /dev/root ro\n\
                 25 22 253:16 / /data rw,noexec - ext4 /dev/vdb rw\n\
                 30 22 0:5 / /dev rw - devtmpfs devtmpfs rw\n";
        let m = parse_mountinfo(t);
        assert_eq!(m[0], ((253, 0), "/".to_string()));
        assert_eq!(m[1], ((253, 16), "/data".to_string()));
    }

    /// (disk, is_partition, physical, size, devno)
    type Entry = (&'static str, bool, bool, u64, (u32, u32));
    /// name -> entry
    struct Fake(HashMap<&'static str, Entry>);

    impl BlockSys for Fake {
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = self.0.keys().map(|s| s.to_string()).collect();
            v.sort();
            v
        }
        fn disk_of(&self, n: &str) -> Option<String> {
            self.0.get(n).map(|e| e.0.to_string())
        }
        fn is_partition(&self, n: &str) -> bool {
            self.0.get(n).is_some_and(|e| e.1)
        }
        fn is_physical(&self, d: &str) -> bool {
            self.0.get(d).is_some_and(|e| e.2)
        }
        fn size_bytes(&self, n: &str) -> u64 {
            self.0.get(n).map_or(0, |e| e.3)
        }
        fn name_of(&self, devno: (u32, u32)) -> Option<String> {
            self.0
                .iter()
                .find(|(_, e)| e.4 == devno)
                .map(|(n, _)| n.to_string())
        }
    }

    #[test]
    fn system_disks_and_their_partitions_are_never_candidates() {
        // AMD layout: nvme0n1 holds EFI (p1), rootfs (p2) and data (p3);
        // a USB stick sda with one partition; a card reader with no card; a loop device.
        let sys = Fake(HashMap::from([
            ("nvme0n1", ("nvme0n1", false, true, 500 << 30, (259, 0))),
            ("nvme0n1p1", ("nvme0n1", true, true, 64 << 20, (259, 1))),
            ("nvme0n1p2", ("nvme0n1", true, true, 1 << 30, (259, 2))),
            ("nvme0n1p3", ("nvme0n1", true, true, 400 << 30, (259, 3))),
            ("sda", ("sda", false, true, 16 << 30, (8, 0))),
            ("sda1", ("sda", true, true, 16 << 30, (8, 1))),
            ("sdb", ("sdb", false, true, 0, (8, 16))),
            ("loop0", ("loop0", false, false, 1 << 20, (7, 0))),
        ]));
        let mounts = vec![
            ((259, 2), "/".to_string()),
            ((259, 3), "/data".to_string()),
            ((8, 1), "/run/media/sda1".to_string()),
        ];
        let system = system_disks(&sys, &mounts, Path::new("/run/media"));
        assert_eq!(
            system,
            HashSet::from(["nvme0n1".to_string()]),
            "our own mounts don't make a disk system"
        );
        let cands: Vec<String> = sys
            .names()
            .into_iter()
            .filter(|n| is_candidate(&sys, &system, n))
            .collect();
        assert_eq!(cands, vec!["sda1".to_string()]);
    }

    #[test]
    fn qemu_layout_root_and_data_on_separate_disks() {
        let sys = Fake(HashMap::from([
            ("vda", ("vda", false, true, 10 << 20, (253, 0))),
            ("vdb", ("vdb", false, true, 64 << 20, (253, 16))),
            ("sda", ("sda", false, true, 32 << 20, (8, 0))), // stick without a partition table
        ]));
        let mounts = vec![
            ((253, 0), "/".to_string()),
            ((253, 16), "/data".to_string()),
        ];
        let system = system_disks(&sys, &mounts, Path::new("/run/media"));
        let cands: Vec<String> = sys
            .names()
            .into_iter()
            .filter(|n| is_candidate(&sys, &system, n))
            .collect();
        assert_eq!(cands, vec!["sda".to_string()]);
    }

    #[test]
    fn media_change_drops_the_disks_volumes_and_looks_again() {
        let sys = Fake(HashMap::from([
            ("sda", ("sda", false, true, 1 << 30, (8, 0))),
            ("sda1", ("sda", true, true, 1 << 29, (8, 1))),
            ("sdb1", ("sdb", true, true, 1 << 29, (8, 17))),
        ]));
        // sda2 vanished with the old card; sdb1 is on another disk.
        let known = vec!["sda1".to_string(), "sda2".to_string(), "sdb1".to_string()];
        let (stale, fresh) = on_disk(&sys, &known, "sda");
        assert_eq!(stale, vec!["sda1", "sda2"]);
        assert_eq!(fresh, vec!["sda", "sda1"]);
    }
}
