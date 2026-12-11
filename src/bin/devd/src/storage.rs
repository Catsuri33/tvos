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
use matte_ipc::{Volume, VolumeState};
use matte_policy::StoragePolicy;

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
    // Optical discs. UDF first: DVDs carry an ISO 9660 bridge next to it,
    // with shorter names.
    if is_udf(head) {
        return p("udf", udf_label(read_at));
    }
    if at(head, ISO_PVD + 1, 5) == Some(b"CD001") {
        return p("iso9660", at(head, ISO_PVD + 40, 32).and_then(text_label));
    }
    None
}

/// Where an ISO 9660 / UDF volume recognition sequence starts (sector 16
/// of 2048 bytes), and the ISO 9660 primary volume descriptor with it.
const ISO_PVD: usize = 32768;
const SECTOR: usize = 2048;

/// UDF: its volume recognition sequence (sectors from 16 on) has an NSR02
/// or NSR03 descriptor.
fn is_udf(head: &[u8]) -> bool {
    (0..16).any(|i| {
        matches!(
            at(head, ISO_PVD + i * SECTOR + 1, 5),
            Some(b"NSR02") | Some(b"NSR03")
        )
    })
}

/// A UDF "dstring": its first byte says 8-bit or UTF-16BE characters,
/// its last how many bytes are used.
fn dstring(d: &[u8]) -> Option<String> {
    let used = (*d.last()? as usize).min(d.len() - 1);
    if used < 2 {
        return None;
    }
    let s = match d[0] {
        8 => d[1..used].iter().map(|&c| c as char).collect(),
        16 => {
            let units: Vec<u16> = d[1..used]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let s = s.trim_end_matches(['\0', ' ']).trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// The UDF volume's name: its logical volume identifier (what other
/// systems show), else the primary volume descriptor's. Both are in the
/// main volume descriptor sequence the anchor at sector 256 points to.
fn udf_label(read_at: impl Fn(u64, &mut [u8]) -> io::Result<()>) -> Option<String> {
    let mut anchor = [0u8; 32];
    read_at(256 * SECTOR as u64, &mut anchor).ok()?;
    if u16le(&anchor, 0)? != 2 {
        return None;
    }
    let len = (u32le(&anchor, 16)? as usize).min(32 * SECTOR);
    let loc = u32le(&anchor, 20)? as u64;
    let mut vds = vec![0u8; len - len % SECTOR];
    read_at(loc * SECTOR as u64, &mut vds).ok()?;
    let mut primary = None;
    for d in vds.chunks_exact(SECTOR) {
        match u16le(d, 0)? {
            // Logical volume descriptor.
            6 => {
                if let Some(l) = at(d, 84, 128).and_then(dstring) {
                    return Some(l);
                }
            }
            // Primary volume descriptor.
            1 => primary = at(d, 24, 32).and_then(dstring),
            // Terminating descriptor.
            8 => break,
            _ => {}
        }
    }
    primary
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

/// An optical drive (SCSI peripheral type 5: CD, DVD, Blu-ray).
pub fn is_optical(disk: &str) -> bool {
    std::fs::read_to_string(Path::new("/sys/class/block").join(disk).join("device/type"))
        .is_ok_and(|t| t.trim() == "5")
}

/// How often the kernel asks an optical drive whether a disc went in or
/// out (ms). Without it, most drives say nothing (only SATA drives with
/// asynchronous notification do): the kernel polls, devd still only waits
/// for its uevents.
const MEDIA_POLL_MS: &str = "2000";

/// Have the kernel report discs going in and out of `disk`.
fn watch_media(disk: &str) {
    let f = Path::new("/sys/block").join(disk).join("events_poll_msecs");
    if std::fs::read_to_string(&f).is_ok_and(|v| v.trim() != MEDIA_POLL_MS) {
        if let Err(e) = std::fs::write(&f, MEDIA_POLL_MS) {
            log::warn!("storage: {disk}: can't watch for discs: {e}");
        }
    }
}

/// Open `dev`'s tray (CDROMEJECT).
fn eject_drive(dev: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    const CDROMEJECT: libc::c_ulong = 0x5309;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(dev)?;
    use std::os::fd::AsRawFd;
    if unsafe { libc::ioctl(f.as_raw_fd(), CDROMEJECT as _, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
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

// ----------------------------------------------------- saving to drives ----

/// A plain file name: what `Save` writes at the top of a drive.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
}

/// Mounts the drive at `target` again, read-only or writable, with the
/// flags devd always uses.
fn remount(target: &Path, options: &str, read_only: bool) -> io::Result<()> {
    let mut flags =
        libc::MS_REMOUNT | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC | libc::MS_NOATIME;
    if read_only {
        flags |= libc::MS_RDONLY;
    }
    let c = |s: &str| CString::new(s).map_err(io::Error::other);
    let (tgt, data) = (c(&target.to_string_lossy())?, c(options)?);
    let none = c("")?;
    let r = unsafe {
        libc::mount(
            none.as_ptr(),
            tgt.as_ptr(),
            none.as_ptr(),
            flags,
            data.as_ptr() as *const libc::c_void,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Copies `src` to `<dir>/<name>`, a new file there: written under a
/// temporary name, synced, then renamed, so a drive pulled out meanwhile
/// never holds half a file under that name.
fn copy_synced(src: &Path, dir: &Path, name: &str) -> io::Result<()> {
    let dest = dir.join(name);
    if dest.symlink_metadata().is_ok() {
        return Err(io::Error::from_raw_os_error(libc::EEXIST));
    }
    let part = dir.join(format!(".{name}.part"));
    let r = (|| {
        let mut out = File::options().write(true).create_new(true).open(&part)?;
        io::copy(&mut File::open(src)?, &mut out)?;
        out.sync_all()?;
        std::fs::rename(&part, &dest)?;
        File::open(dir)?.sync_all()
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

fn free_space(path: &Path) -> Option<u64> {
    let c = CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0)
        .then(|| st.f_bavail as u64 * st.f_frsize as u64)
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
            // The kernel closes an open tray whenever the drive is opened:
            // probing it right after an eject would pull the disc back in.
            // Only the viewer closes a tray.
            if let Err(e) = std::fs::write("/proc/sys/dev/cdrom/autoclose", "0") {
                if e.kind() != io::ErrorKind::NotFound {
                    log::warn!("storage: can't keep trays open: {e}");
                }
            }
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
        let optical = is_optical(name);
        if optical && self.manage {
            // Empty or not, so the disc that goes in is seen.
            watch_media(name);
        }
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
            // An empty optical drive (sysfs can still say the last
            // disc's size for a moment).
            Err(e) if e.raw_os_error() == Some(libc::ENOMEDIUM) => {
                log::info!("storage: {name}: no disc");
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
                optical,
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

    /// Whether `disk` is an optical drive whose mounted disc is still the
    /// one in it (same size, format and label).
    fn same_disc(&self, disk: &str) -> bool {
        let Some(v) = self.volumes.get(disk) else {
            return false;
        };
        if !v.optical || !matches!(v.state, VolumeState::Mounted { .. }) {
            return false;
        }
        if Sysfs.size_bytes(disk) != v.size_bytes {
            return false;
        }
        matches!(
            probe_device(&Path::new("/dev").join(disk)),
            Ok(Some(p)) if p.fstype == v.fstype && p.label == v.label
        )
    }

    /// Take the disc in `id` out: unmount it, then open the tray. Asked by
    /// an app (the DVD/Blu-ray app's Eject), or by the drive when its
    /// button is pressed while the disc is mounted (the kernel keeps the
    /// tray locked then, so a disc in use isn't pulled out).
    pub fn eject(&mut self, id: &str) -> Result<(), String> {
        let Some(v) = self.volumes.get(id) else {
            return Err("There's no disc here".into());
        };
        if !v.optical {
            return Err("Only discs can be ejected".into());
        }
        if !self.manage {
            return Err("devd doesn't manage drives here".into());
        }
        if let VolumeState::Mounted { path, .. } = &v.state {
            let c = CString::new(path.as_str()).map_err(|e| e.to_string())?;
            if unsafe { libc::umount2(c.as_ptr(), 0) } != 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(libc::EBUSY) {
                    return Err("Something is still reading the disc".into());
                }
                if e.raw_os_error() != Some(libc::EINVAL) {
                    return Err(e.to_string());
                }
            }
            let _ = std::fs::remove_dir(path);
        }
        self.volumes.remove(id);
        let disk = Sysfs.disk_of(id).unwrap_or_else(|| id.to_string());
        log::info!("storage: {id} unmounted, ejecting {disk}");
        if let Err(e) = eject_drive(&Path::new("/dev").join(&disk)) {
            log::warn!("storage: {disk}: eject: {e}");
            // Still in: back in the list, mounted again.
            self.add(id);
            return Err(format!("The drive didn't open: {e}"));
        }
        Ok(())
    }

    /// Copies `<exports>/<name>` onto volume `id` (decision 0056): the
    /// drive is mounted writable for the copy only, then read-only again,
    /// whatever happened. The file leaves `exports` once it is on the drive.
    pub fn save(&mut self, id: &str, name: &str, exports: &Path) -> Result<(), String> {
        if !valid_name(name) {
            return Err("Not a file name".into());
        }
        let Some(v) = self.volumes.get(id) else {
            return Err("That drive isn't plugged in any more".into());
        };
        let VolumeState::Mounted { path, .. } = &v.state else {
            return Err("That drive can't be used".into());
        };
        if v.optical {
            return Err("Discs can't be written to".into());
        }
        let options = self
            .policy
            .fs(&v.fstype)
            .map(|f| f.options.clone())
            .unwrap_or_default();
        let (target, src) = (PathBuf::from(path), exports.join(name));
        if !src.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(format!("Nothing to save as {name}"));
        }
        let writable = self.policy.read_only;
        if writable {
            remount(&target, &options, false).map_err(|e| match e.raw_os_error() {
                // The device itself is read-only: an SD card's lock switch.
                Some(libc::EACCES | libc::EROFS) => "The drive is write-protected".to_string(),
                _ => format!("The drive can't be written to: {e}"),
            })?;
        }
        let copied = copy_synced(&src, &target, name);
        if writable {
            if let Err(e) = remount(&target, &options, true) {
                log::error!("storage: {id}: still writable: {e}");
            }
        }
        copied.map_err(|e| match e.raw_os_error() {
            Some(libc::EEXIST) => format!("There already is a {name} on the drive"),
            Some(libc::ENOSPC) => "The drive is full".into(),
            _ => e.to_string(),
        })?;
        let _ = std::fs::remove_file(&src);
        log::info!("storage: {id}: {name} saved");
        // Less room on it now.
        if let Some(v) = self.volumes.get_mut(id) {
            if let VolumeState::Mounted { free_bytes, .. } = &mut v.state {
                *free_bytes = free_space(&target).unwrap_or(*free_bytes);
            }
        }
        Ok(())
    }

    /// Media changed on a disk (card swapped in a reader): look again at the
    /// disk and its partitions.
    pub fn change(&mut self, disk: &str) -> bool {
        // A drive reports a change the first time it is asked, and after a
        // reset: the same disc, still there, stays mounted.
        if self.same_disc(disk) {
            return false;
        }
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
    fn probes_iso9660_with_its_label() {
        let mut b = head();
        b[ISO_PVD] = 1;
        b[ISO_PVD + 1..ISO_PVD + 6].copy_from_slice(b"CD001");
        b[ISO_PVD + 40..ISO_PVD + 72].copy_from_slice(b"HOLIDAYS_2024                   ");
        assert_eq!(
            probe(&b, no_read),
            Some(Probe {
                fstype: "iso9660".into(),
                label: Some("HOLIDAYS_2024".into())
            })
        );
    }

    #[test]
    fn probes_udf_before_its_iso9660_bridge() {
        // A bridge disc: ISO 9660's descriptors, then UDF's recognition
        // sequence (BEA01, NSR02, TEA01).
        let mut b = head();
        b[ISO_PVD + 1..ISO_PVD + 6].copy_from_slice(b"CD001");
        for (i, id) in [b"BEA01", b"NSR02", b"TEA01"].iter().enumerate() {
            let at = ISO_PVD + (i + 2) * SECTOR + 1;
            b[at..at + 5].copy_from_slice(*id);
        }
        // Its anchor at sector 256 points to a volume descriptor sequence
        // at sector 32: a primary descriptor, a logical volume descriptor
        // naming it in UTF-16, the end.
        let mut disc = vec![0u8; 300 * SECTOR];
        disc[256 * SECTOR..256 * SECTOR + 2].copy_from_slice(&2u16.to_le_bytes());
        disc[256 * SECTOR + 16..256 * SECTOR + 20]
            .copy_from_slice(&(3 * SECTOR as u32).to_le_bytes());
        disc[256 * SECTOR + 20..256 * SECTOR + 24].copy_from_slice(&32u32.to_le_bytes());
        let pvd = 32 * SECTOR;
        disc[pvd..pvd + 2].copy_from_slice(&1u16.to_le_bytes());
        disc[pvd + 24] = 8;
        disc[pvd + 25..pvd + 31].copy_from_slice(b"SHORT_");
        disc[pvd + 24 + 31] = 7;
        let lvd = 33 * SECTOR;
        disc[lvd..lvd + 2].copy_from_slice(&6u16.to_le_bytes());
        disc[lvd + 84] = 16;
        let name: Vec<u8> = "Copper Coast"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        disc[lvd + 85..lvd + 85 + name.len()].copy_from_slice(&name);
        disc[lvd + 84 + 127] = 1 + name.len() as u8;
        disc[34 * SECTOR..34 * SECTOR + 2].copy_from_slice(&8u16.to_le_bytes());
        let read_at = |off: u64, buf: &mut [u8]| {
            let off = off as usize;
            buf.copy_from_slice(&disc[off..off + buf.len()]);
            Ok(())
        };
        assert_eq!(
            probe(&b, read_at),
            Some(Probe {
                fstype: "udf".into(),
                label: Some("Copper Coast".into())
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

    #[test]
    fn save_takes_plain_names_only() {
        assert!(valid_name("matte-2026-12-11.matte-backup"));
        let long = "x".repeat(201);
        for bad in ["", ".hidden", "../x", "a/b", "a\\b", "a\0b", &long] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn copy_never_overwrites_and_leaves_no_part() {
        let d = std::env::temp_dir().join(format!("matte-devd-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("drive")).unwrap();
        std::fs::write(d.join("b.matte-backup"), "backup").unwrap();
        let (src, drive) = (d.join("b.matte-backup"), d.join("drive"));
        copy_synced(&src, &drive, "b.matte-backup").unwrap();
        let copied = std::fs::read_to_string(drive.join("b.matte-backup")).unwrap();
        assert_eq!(copied, "backup");
        let again = copy_synced(&src, &drive, "b.matte-backup");
        assert_eq!(again.unwrap_err().raw_os_error(), Some(libc::EEXIST));
        let names: Vec<_> = std::fs::read_dir(&drive)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["b.matte-backup"]);
    }
}
