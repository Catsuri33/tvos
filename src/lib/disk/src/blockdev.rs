//! Block devices: their size, telling the kernel a partition grew, and
//! where a partition sits in sysfs (no udev, so no /dev/disk/by-*).

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

const BLKSSZGET: libc::c_ulong = 0x1268;
const BLKPG: libc::c_ulong = 0x1269;
const BLKGETSIZE64: libc::c_ulong = 0x8008_1272;
const BLKFLSBUF: libc::c_ulong = 0x1261;
const BLKPG_RESIZE_PARTITION: libc::c_int = 3;

/// The size in bytes of a block device, or of a regular file (an image).
pub fn size(f: &File) -> io::Result<u64> {
    let meta = f.metadata()?;
    if !std::os::unix::fs::FileTypeExt::is_block_device(&meta.file_type()) {
        return Ok(meta.len());
    }
    let mut n: u64 = 0;
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKGETSIZE64 as _, &mut n) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n)
}

/// The logical sector size of a block device; 512 for a regular file.
pub fn sector_size(f: &File) -> u64 {
    let mut n: libc::c_int = 0;
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKSSZGET as _, &mut n) } == 0 && n > 0 {
        n as u64
    } else {
        512
    }
}

/// Drop the kernel's cached blocks of a device, so a read comes from the
/// disk (checking what was written, not what is in memory).
pub fn flush_buffers(f: &File) -> io::Result<()> {
    if unsafe { libc::ioctl(f.as_raw_fd(), BLKFLSBUF as _, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[repr(C)]
struct BlkpgPartition {
    start: i64,
    length: i64,
    pno: libc::c_int,
    devname: [u8; 64],
    volname: [u8; 64],
}

#[repr(C)]
struct BlkpgIoctlArg {
    op: libc::c_int,
    flags: libc::c_int,
    datalen: libc::c_int,
    data: *mut libc::c_void,
}

/// Tell the kernel partition `number` of the disk `disk` now spans these
/// bytes (`BLKPG_RESIZE_PARTITION`); works while other partitions of the
/// disk are mounted, and on the partition itself before it is.
pub fn resize_partition(disk: &File, number: u32, start: u64, length: u64) -> io::Result<()> {
    let mut p = BlkpgPartition {
        start: start as i64,
        length: length as i64,
        pno: number as libc::c_int,
        devname: [0; 64],
        volname: [0; 64],
    };
    let mut arg = BlkpgIoctlArg {
        op: BLKPG_RESIZE_PARTITION,
        flags: 0,
        datalen: std::mem::size_of::<BlkpgPartition>() as libc::c_int,
        data: &mut p as *mut _ as *mut libc::c_void,
    };
    if unsafe { libc::ioctl(disk.as_raw_fd(), BLKPG as _, &mut arg) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A partition's place: its disk's name ("mmcblk0") and its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub disk: String,
    pub number: u32,
}

/// The disk and number of the block device `name` ("sda3"), from sysfs
/// under `sys` (normally "/sys"); `None` for a whole disk.
pub fn place_in(sys: &Path, name: &str) -> Option<Place> {
    let dir = std::fs::canonicalize(sys.join("class/block").join(name)).ok()?;
    let number = std::fs::read_to_string(dir.join("partition"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let disk = dir.parent()?.file_name()?.to_string_lossy().into_owned();
    Some(Place { disk, number })
}

/// The block device ("sda3") of partition `number` of `disk`, from sysfs.
pub fn partition_in(sys: &Path, disk: &str, number: u32) -> Option<String> {
    let dir = sys.join("class/block").join(disk);
    let dir = std::fs::canonicalize(dir).ok()?;
    std::fs::read_dir(&dir).ok()?.flatten().find_map(|e| {
        let n: u32 = std::fs::read_to_string(e.path().join("partition"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        (n == number).then(|| e.file_name().to_string_lossy().into_owned())
    })
}

/// The partition the running root filesystem is on; `None` when root is
/// a whole disk (QEMU's `-kernel` board) or not a block device.
pub fn root_place() -> Option<Place> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata("/").ok()?.dev();
    let (ma, mi) = (libc::major(dev), libc::minor(dev));
    let dir = std::fs::canonicalize(format!("/sys/dev/block/{ma}:{mi}")).ok()?;
    place_in(Path::new("/sys"), &dir.file_name()?.to_string_lossy())
}

/// `/dev/<name>`.
pub fn dev(name: &str) -> PathBuf {
    Path::new("/dev").join(name)
}

/// Partition `number` of `disk` as a `/dev` path.
pub fn partition(disk: &str, number: u32) -> Option<PathBuf> {
    partition_in(Path::new("/sys"), disk, number).map(|n| dev(&n))
}
