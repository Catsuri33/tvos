//! The data partition grown to the end of the disk on first boot
//! (decision 0054): the image ships it small, so it fits any card or
//! drive it is flashed to.
//!
//! 1. the partition table: the last partition extended to the disk's end
//!    (GPT: the backup table moved there first; MBR: entry 4);
//! 2. the kernel told (`BLKPG_RESIZE_PARTITION`);
//! 3. ext4 grown online (`EXT4_IOC_RESIZE_FS`): mostly metadata, fast;
//! 4. `<mount>/.grown` written, so the next boots skip all of it.
//!
//! Each step looks at what is there before changing it, so a power cut
//! anywhere leaves something the next boot finishes.

use super::*;
use matte_disk::{blockdev, Table};

const MARKER: &str = ".grown";
/// Partition ends aligned to 1 MiB (in 512-byte sectors, scaled below).
const ALIGN_BYTES: u64 = 1 << 20;
const EXT4_IOC_RESIZE_FS: libc::c_ulong = 0x4008_6610;

/// Grow `dev`, mounted on `target`, unless that was done before. Failing
/// leaves things as they were (and logged); the next boot tries again.
pub(super) fn once(dev: &str, target: &Path) {
    let marker = target.join(MARKER);
    if marker.exists() {
        return;
    }
    match grow(dev, target) {
        Ok(what) => {
            log::info!("{dev}: {what}");
            if let Err(e) = File::create(&marker).and_then(|f| f.sync_all()) {
                log::warn!("{}: {e}", marker.display());
            }
        }
        Err(e) => log::error!("{dev}: can't grow it: {e}"),
    }
}

fn grow(dev: &str, target: &Path) -> std::io::Result<String> {
    use std::io::Error;
    let name = Path::new(dev)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // A whole disk (QEMU's data disk): nothing to grow into.
    let Some(place) = blockdev::place_in(Path::new("/sys"), &name) else {
        return Ok("a whole disk, nothing to grow".into());
    };
    let disk_path = blockdev::dev(&place.disk);
    let mut disk = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&disk_path)?;
    let sector = blockdev::sector_size(&disk);
    let disk_sectors = blockdev::size(&disk)? / sector;
    let mut table = Table::read(&mut disk, sector)?;
    let last = table.partitions().into_iter().max_by_key(|p| p.last);
    if last.as_ref().map(|p| p.number) != Some(place.number) {
        return Err(Error::other("not the disk's last partition"));
    }
    let g = table.grow_last(&mut disk, disk_sectors, (ALIGN_BYTES / sector).max(1))?;
    disk.sync_all()?;
    let bytes = (g.last + 1 - g.first) * sector;
    // The kernel's idea of the partition, in 512-byte units.
    let known = std::fs::read_to_string(format!("/sys/class/block/{name}/size"))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|s| s * 512)
        .unwrap_or(0);
    if known < bytes {
        blockdev::resize_partition(&disk, place.number, g.first * sector, bytes)?;
    }
    let (block, blocks) = ext4_size(dev)?;
    let want = bytes / block;
    if want <= blocks {
        return Ok(format!(
            "fills its disk ({} MiB)",
            (blocks * block) >> 20
        ));
    }
    let dir = File::open(target)?;
    let n: u64 = want;
    if unsafe { libc::ioctl(dir.as_raw_fd(), EXT4_IOC_RESIZE_FS as _, &n) } != 0 {
        return Err(Error::last_os_error());
    }
    Ok(format!(
        "grown from {} MiB to {} MiB",
        (blocks * block) >> 20,
        (want * block) >> 20
    ))
}

/// The block size and block count of the ext4 filesystem on `dev`.
fn ext4_size(dev: &str) -> std::io::Result<(u64, u64)> {
    use std::io::{Seek, SeekFrom};
    let mut sb = [0u8; 1024];
    let mut f = File::open(dev)?;
    f.seek(SeekFrom::Start(1024))?;
    f.read_exact(&mut sb)?;
    ext4_geometry(&sb).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "not ext4")
    })
}

/// (block size, block count) from an ext4 superblock.
pub(super) fn ext4_geometry(sb: &[u8]) -> Option<(u64, u64)> {
    let le32 = |at: usize| u32::from_le_bytes(sb[at..at + 4].try_into().unwrap());
    if u16::from_le_bytes([sb[0x38], sb[0x39]]) != 0xEF53 {
        return None;
    }
    let block = 1024u64 << le32(0x18).min(6);
    let mut blocks = le32(0x04) as u64;
    // INCOMPAT_64BIT: the high half of the count.
    if le32(0x60) & 0x80 != 0 {
        blocks |= (le32(0x150) as u64) << 32;
    }
    Some((block, blocks))
}
