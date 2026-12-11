//! Early mounts: the data partition, its ext4 features, the host name.

use super::*;

pub(super) fn mount(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: &str,
) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(target);
    let c = |s: &str| {
        std::ffi::CString::new(s)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
    };
    let (s, t, f, d) = (c(source)?, c(target)?, c(fstype)?, c(data)?);
    let r = unsafe {
        libc::mount(
            s.as_ptr(),
            t.as_ptr(),
            f.as_ptr(),
            flags,
            d.as_ptr() as *const _,
        )
    };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EBUSY) {
            return Ok(()); // already mounted (e.g. devtmpfs by the kernel)
        }
        return Err(e);
    }
    Ok(())
}

/// Disk of a block device: its parent for a partition, itself otherwise.
pub(super) fn disk_of(name: &str) -> Option<String> {
    let dir = std::fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()?;
    if dir.join("partition").exists() {
        Some(dir.parent()?.file_name()?.to_string_lossy().into_owned())
    } else {
        Some(name.to_string())
    }
}

/// The disk the root filesystem is a partition of, or `None` when root is a
/// whole disk (QEMU's virtio root) and its data disk is a separate one.
pub(super) fn root_disk() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata("/").ok()?.dev();
    let (ma, mi) = (libc::major(dev), libc::minor(dev));
    let dir = std::fs::canonicalize(format!("/sys/dev/block/{ma}:{mi}")).ok()?;
    if !dir.join("partition").exists() {
        return None;
    }
    Some(dir.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// May a filesystem on `disk` be mounted by label? Only from the disk the
/// system booted from: booting from a USB stick on a PC must never mount
/// (and write to) a partition of the PC's own disk that happens to share
/// the label.
pub(super) fn label_allowed(disk: Option<&str>, root_disk: Option<&str>) -> bool {
    match root_disk {
        Some(root) => disk == Some(root),
        None => true,
    }
}

/// An ext4 feature's bit in the superblock's `s_feature_ro_compat`
/// (fs/ext4/ext4.h), and the inode size it needs.
pub(super) fn ro_compat_bit(feature: &str) -> Option<(u32, u16)> {
    match feature {
        "quota" => Some((0x0100, 0)),
        // Project ids live in the inode's extra space.
        "project" => Some((0x2000, 256)),
        "verity" => Some((0x8000, 0)),
        _ => None,
    }
}

/// The features of `wanted` that the ext4 superblock `sb` (its first 1024
/// bytes) lacks and can take; the ones it can't, with why.
pub(super) fn missing_features(sb: &[u8], wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let ro_compat = u32::from_le_bytes([sb[0x64], sb[0x65], sb[0x66], sb[0x67]]);
    let inode_size = u16::from_le_bytes([sb[0x58], sb[0x59]]);
    let (mut add, mut cannot) = (Vec::new(), Vec::new());
    for f in wanted {
        match ro_compat_bit(f) {
            None => cannot.push(format!("{f}: not a feature init knows")),
            Some((bit, _)) if ro_compat & bit != 0 => {}
            Some((_, need)) if inode_size < need => cannot.push(format!(
                "{f}: needs {need}-byte inodes, this filesystem has {inode_size}"
            )),
            Some(_) => add.push(f.clone()),
        }
    }
    (add, cannot)
}

/// Give the unmounted ext4 filesystem on `dev` the features it lacks.
/// Failing leaves it as it was: it is mounted anyway, and what needs the
/// features says so (appd refuses installs without fs-verity).
pub(super) fn add_ext4_features(dev: &str, wanted: &[String]) {
    use std::io::{Read, Seek, SeekFrom};
    let mut sb = [0u8; 1024];
    let read = std::fs::File::open(dev).and_then(|mut f| {
        f.seek(SeekFrom::Start(1024))?;
        f.read_exact(&mut sb)
    });
    if let Err(e) = read {
        return log::error!("{dev}: can't read its superblock: {e}");
    }
    if u16::from_le_bytes([sb[0x38], sb[0x39]]) != 0xEF53 {
        return;
    }
    let (add, cannot) = missing_features(&sb, wanted);
    for c in cannot {
        log::warn!("{dev}: {c}");
    }
    if add.is_empty() {
        return;
    }
    log::info!("{dev}: adding ext4 features {}", add.join(","));
    match Command::new("/sbin/tune2fs")
        .args(["-O", &add.join(","), dev])
        .output()
    {
        Ok(o) if o.status.success() => log::info!("{dev}: now has {}", add.join(",")),
        Ok(o) => log::error!(
            "{dev}: tune2fs -O {} failed: {}",
            add.join(","),
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => log::error!("{dev}: no tune2fs ({e})"),
    }
}

/// Find the block device whose ext4 filesystem has this label. No udev, so
/// no /dev/disk/by-label: read each superblock ourselves.
pub(super) fn find_by_label(label: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let root = root_disk();
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/block")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| label_allowed(disk_of(n).as_deref(), root.as_deref()))
        .collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let dev = format!("/dev/{name}");
        let mut f = std::fs::File::open(&dev).ok()?;
        let mut sb = [0u8; 136];
        f.seek(SeekFrom::Start(1024)).ok()?;
        f.read_exact(&mut sb).ok()?;
        let magic = u16::from_le_bytes([sb[0x38], sb[0x39]]);
        let name_bytes = &sb[0x78..0x88];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(16);
        (magic == 0xEF53 && &name_bytes[..end] == label.as_bytes()).then_some(dev)
    })
}

/// Whether every mount that may fall back to a tmpfs is the real one: false
/// when the data partition didn't mount (safe mode, decision 0055).
pub(super) fn early_mounts(cfg: &Config) -> bool {
    let mut persistent = true;
    let nosuid = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    for (src, tgt, fs, flags, data) in [
        ("proc", "/proc", "proc", nosuid, ""),
        ("sysfs", "/sys", "sysfs", nosuid, ""),
        ("devtmpfs", "/dev", "devtmpfs", libc::MS_NOSUID, "mode=0755"),
        (
            "tmpfs",
            "/run",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            "mode=0755,size=32m",
        ),
        (
            "tmpfs",
            "/tmp",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            "mode=1777,size=64m",
        ),
    ] {
        if let Err(e) = mount(src, tgt, fs, flags, data) {
            log::error!("mount {tgt}: {e}");
        }
    }
    for m in &cfg.mount {
        let mut flags = libc::MS_NOATIME | libc::MS_NOSUID | libc::MS_NODEV;
        let mut data = Vec::new();
        let mut bind = false;
        for o in m.options.split(',').filter(|o| !o.is_empty()) {
            match o {
                "ro" => flags |= libc::MS_RDONLY,
                "noexec" => flags |= libc::MS_NOEXEC,
                "bind" => bind = true,
                other => data.push(other),
            }
        }
        if bind {
            // A folder of a mount made above, mounted again with flags of
            // its own (a bind mount takes the source's, then is remounted
            // with these): /data/apps runs the installed apps' programs,
            // the rest of /data stays noexec.
            let r = std::fs::create_dir_all(&m.source)
                .and_then(|()| mount(&m.source, &m.target, "", libc::MS_BIND, ""))
                .and_then(|()| {
                    mount(
                        "",
                        &m.target,
                        "",
                        libc::MS_REMOUNT | libc::MS_BIND | flags,
                        "",
                    )
                });
            match r {
                Ok(()) => log::info!("bound {} on {}", m.source, m.target),
                Err(e) => log::error!("bind {} on {}: {e}", m.source, m.target),
            }
            continue;
        }
        let source = match m.source.strip_prefix("LABEL=") {
            Some(label) => find_by_label(label).unwrap_or_else(|| {
                log::error!("no filesystem labelled {label}");
                m.source.clone()
            }),
            None => m.source.clone(),
        };
        if !m.ext4_features.is_empty() && source.starts_with("/dev/") {
            add_ext4_features(&source, &m.ext4_features);
        }
        let mount_it = || mount(&source, &m.target, &m.fstype, flags, &data.join(","));
        match mount_it() {
            Ok(()) => {
                log::info!("mounted {source} on {}", m.target);
                // Before anything below it is bound or made (decision 0054).
                if Path::new(&m.target) == matte_settings::data_dir() {
                    crate::reset::at_boot(&source, m, &mount_it);
                    // A restore from a backup (decision 0056), after a
                    // reset: Erase everything then restore is a clean slate.
                    matte_backup::apply_staged(Path::new(&m.target));
                }
            }
            Err(e) if m.fallback_tmpfs => {
                persistent = false;
                log::error!(
                    "mount {} on {}: {e}; using tmpfs, changes will not persist",
                    m.source,
                    m.target
                );
                let _ = mount(
                    "tmpfs",
                    &m.target,
                    "tmpfs",
                    libc::MS_NOSUID | libc::MS_NODEV,
                    "size=16m",
                );
            }
            Err(e) => log::error!("mount {} on {}: {e}", m.source, m.target),
        }
    }
    let _ = std::fs::create_dir_all("/run/matte");
    let _ = std::fs::create_dir_all("/run/log");
    persistent
}

pub(super) fn set_hostname(name: &str) {
    let r = unsafe { libc::sethostname(name.as_ptr() as *const _, name.len()) };
    if r != 0 {
        log::warn!("sethostname: {}", std::io::Error::last_os_error());
    }
}
