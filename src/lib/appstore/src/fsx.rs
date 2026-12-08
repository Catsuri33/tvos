//! What the kernel does for appd on files: fs-verity (decision 0038) and
//! ext4 project quotas. Raw ioctls: libc doesn't name them.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

// _IOW('f', 133, struct fsverity_enable_arg), 128 bytes.
const FS_IOC_ENABLE_VERITY: libc::c_ulong = 0x4080_6685;
// _IOWR('f', 134, struct fsverity_digest), 4 bytes.
const FS_IOC_MEASURE_VERITY: libc::c_ulong = 0xc004_6686;
// _IOR / _IOW('X', 31 / 32, struct fsxattr), 28 bytes.
const FS_IOC_FSGETXATTR: libc::c_ulong = 0x801c_581f;
const FS_IOC_FSSETXATTR: libc::c_ulong = 0x401c_5820;
const FS_XFLAG_PROJINHERIT: u32 = 0x0000_0200;
const FS_VERITY_HASH_ALG_SHA256: u32 = 1;

#[repr(C)]
struct EnableArg {
    version: u32,
    hash_algorithm: u32,
    block_size: u32,
    salt_size: u32,
    salt_ptr: u64,
    sig_size: u32,
    reserved1: u32,
    sig_ptr: u64,
    reserved2: [u64; 11],
}

#[repr(C)]
struct Digest {
    algorithm: u16,
    size: u16,
    digest: [u8; 64],
}

#[repr(C)]
#[derive(Default)]
struct FsXattr {
    xflags: u32,
    extsize: u32,
    nextents: u32,
    projid: u32,
    cowextsize: u32,
    pad: [u8; 8],
}

/// Turn on fs-verity for a file (closed for writing first: the kernel
/// refuses while a writer has it open). From then on it is read-only and
/// every page read is checked.
pub fn enable_verity(path: &Path) -> io::Result<()> {
    let f = File::open(path)?;
    // The Merkle tree's block can't be larger than the filesystem's (a
    // small ext4 has 1 KiB blocks) nor than a page.
    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(f.as_raw_fd(), &mut sfs) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let block_size = (sfs.f_bsize as u32).clamp(1024, 4096);
    let arg = EnableArg {
        version: 1,
        hash_algorithm: FS_VERITY_HASH_ALG_SHA256,
        block_size,
        salt_size: 0,
        salt_ptr: 0,
        sig_size: 0,
        reserved1: 0,
        sig_ptr: 0,
        reserved2: [0; 11],
    };
    let r = unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_ENABLE_VERITY as _, &arg) };
    if r != 0 {
        let e = io::Error::last_os_error();
        // Already enabled: fine, measure says what it is.
        if e.raw_os_error() != Some(libc::EEXIST) {
            return Err(e);
        }
    }
    Ok(())
}

/// The fs-verity digest of a file, `sha256:<hex>`; an error if fs-verity
/// isn't on for it.
pub fn measure_verity(path: &Path) -> io::Result<String> {
    let f = File::open(path)?;
    measure_verity_fd(&f)
}

pub fn measure_verity_fd(f: &File) -> io::Result<String> {
    let mut d = Digest {
        algorithm: 0,
        size: 64,
        digest: [0; 64],
    };
    let r = unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_MEASURE_VERITY as _, &mut d) };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    if d.algorithm as u32 != FS_VERITY_HASH_ALG_SHA256 || d.size != 32 {
        return Err(io::Error::other("fs-verity digest isn't SHA-256"));
    }
    Ok(format!(
        "sha256:{}",
        d.digest[..32]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}

/// Put a folder in an ext4 project, its new files and folders inheriting
/// it.
pub fn set_project(dir: &Path, project: u32) -> io::Result<()> {
    let f = File::open(dir)?;
    let mut x = FsXattr::default();
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FSGETXATTR as _, &mut x) } != 0 {
        return Err(io::Error::last_os_error());
    }
    x.projid = project;
    x.xflags |= FS_XFLAG_PROJINHERIT;
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FSSETXATTR as _, &x) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The block device a path's filesystem is on, from mountinfo.
fn device_of(path: &Path) -> io::Result<String> {
    let info = std::fs::read_to_string("/proc/self/mountinfo")?;
    let path = path.canonicalize()?;
    let mut best: Option<(usize, String)> = None;
    for line in info.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let Some(sep) = f.iter().position(|x| *x == "-") else {
            continue;
        };
        let (Some(mp), Some(src)) = (f.get(4), f.get(sep + 2)) else {
            continue;
        };
        if path.starts_with(mp) && best.as_ref().is_none_or(|(l, _)| mp.len() >= *l) {
            best = Some((mp.len(), src.to_string()));
        }
    }
    best.map(|b| b.1)
        .ok_or_else(|| io::Error::other("no mount found"))
}

#[repr(C)]
#[derive(Default)]
struct DqBlk {
    bhardlimit: u64,
    bsoftlimit: u64,
    curspace: u64,
    ihardlimit: u64,
    isoftlimit: u64,
    curinodes: u64,
    btime: u64,
    itime: u64,
    valid: u32,
}

const Q_SETQUOTA: i32 = 0x800008;
const PRJQUOTA: i32 = 2;
const QIF_BLIMITS: u32 = 1;
const QIF_ILIMITS: u32 = 4;

/// Limit a project to `bytes` (and 100k inodes), on the filesystem `path`
/// is on. Needs the `quota,project` ext4 features and root.
pub fn set_project_limit(path: &Path, project: u32, bytes: u64) -> io::Result<()> {
    let dev = std::ffi::CString::new(device_of(path)?).map_err(io::Error::other)?;
    let blocks = bytes.div_ceil(1024); // quota blocks are 1 KiB
    let q = DqBlk {
        bhardlimit: blocks,
        bsoftlimit: blocks,
        ihardlimit: 100_000,
        isoftlimit: 100_000,
        valid: QIF_BLIMITS | QIF_ILIMITS,
        ..Default::default()
    };
    let cmd = (Q_SETQUOTA << 8) | (PRJQUOTA & 0xff);
    let r = unsafe {
        libc::quotactl(
            cmd,
            dev.as_ptr(),
            project as i32,
            (&q as *const DqBlk) as *mut libc::c_char,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
