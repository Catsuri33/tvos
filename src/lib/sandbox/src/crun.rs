//! Running a container with crun (decision 0037): the bundle, the payload
//! mounted from its erofs on a loop device, and crun's commands. appd is
//! crun's parent; no systemd.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// crun's state folder.
pub const STATE: &str = "/run/appd/crun";

const LOOP_CTL_GET_FREE: libc::c_ulong = 0x4C82;
const LOOP_CONFIGURE: libc::c_ulong = 0x4C0A;
const LO_FLAGS_READ_ONLY: u32 = 1;
const LO_FLAGS_AUTOCLEAR: u32 = 4;

#[repr(C)]
struct LoopInfo64 {
    lo_device: u64,
    lo_inode: u64,
    lo_rdevice: u64,
    lo_offset: u64,
    lo_sizelimit: u64,
    lo_number: u32,
    lo_encrypt_type: u32,
    lo_encrypt_key_size: u32,
    lo_flags: u32,
    lo_file_name: [u8; 64],
    lo_crypt_name: [u8; 64],
    lo_encrypt_key: [u8; 32],
    lo_init: [u64; 2],
}

#[repr(C)]
struct LoopConfig {
    fd: u32,
    block_size: u32,
    info: LoopInfo64,
    reserved: [u64; 8],
}

/// Mount an erofs image read-only at `target` through a loop device that
/// goes away with the mount (autoclear).
pub fn mount_erofs(image: &Path, target: &Path) -> io::Result<()> {
    std::fs::create_dir_all(target)?;
    let ctl = File::options()
        .read(true)
        .write(true)
        .open("/dev/loop-control")?;
    let n = unsafe { libc::ioctl(ctl.as_raw_fd(), LOOP_CTL_GET_FREE as _) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let dev = format!("/dev/loop{n}");
    let loopdev = File::options().read(true).open(&dev)?;
    let backing = File::open(image)?;
    let mut cfg: LoopConfig = unsafe { std::mem::zeroed() };
    cfg.fd = backing.as_raw_fd() as u32;
    cfg.block_size = 4096;
    cfg.info.lo_flags = LO_FLAGS_READ_ONLY | LO_FLAGS_AUTOCLEAR;
    if unsafe { libc::ioctl(loopdev.as_raw_fd(), LOOP_CONFIGURE as _, &cfg) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let c = |s: &str| std::ffi::CString::new(s).map_err(io::Error::other);
    let (src, tgt, fs) = (c(&dev)?, c(&target.display().to_string())?, c("erofs")?);
    let flags = libc::MS_RDONLY | libc::MS_NODEV | libc::MS_NOSUID;
    if unsafe {
        libc::mount(
            src.as_ptr(),
            tgt.as_ptr(),
            fs.as_ptr(),
            flags,
            std::ptr::null(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // The loop device holds its own reference; ours can go.
    Ok(())
}

pub fn unmount(target: &Path) -> io::Result<()> {
    let t = std::ffi::CString::new(target.display().to_string()).map_err(io::Error::other)?;
    if unsafe { libc::umount2(t.as_ptr(), libc::MNT_DETACH) } != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EINVAL) && e.raw_os_error() != Some(libc::ENOENT) {
            return Err(e);
        }
    }
    Ok(())
}

/// One app's container.
pub struct Container {
    pub crun: PathBuf,
    pub id: String,
    pub bundle: PathBuf,
}

impl Container {
    /// crun's name for it: the app id is already a safe name.
    pub fn name(&self) -> &str {
        &self.id
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.crun);
        c.args(["--root", STATE]);
        c
    }

    /// Write the bundle's config.json.
    pub fn write_spec(&self, spec: &serde_json::Value) -> io::Result<()> {
        std::fs::create_dir_all(&self.bundle)?;
        std::fs::write(
            self.bundle.join("config.json"),
            serde_json::to_vec_pretty(spec).map_err(io::Error::other)?,
        )
    }

    /// `crun run`, in a Landlock domain (decision 0037), its output to
    /// `log`. Waiting on the child is waiting on the app.
    pub fn run(&self, log: File) -> io::Result<Child> {
        let mut c = self.cmd();
        c.args(["run", "--bundle"])
            .arg(&self.bundle)
            .arg(self.name())
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        unsafe {
            c.pre_exec(|| {
                // The app's own process group, so appd's signals don't
                // reach it by accident.
                libc::setsid();
                crate::landlock::scope().map(|_| ())
            });
        }
        c.spawn()
    }

    pub fn kill(&self, signal: &str) -> io::Result<()> {
        status(self.cmd().args(["kill", self.name(), signal]))
    }

    pub fn pause(&self) -> io::Result<()> {
        status(self.cmd().args(["pause", self.name()]))
    }

    pub fn resume(&self) -> io::Result<()> {
        status(self.cmd().args(["resume", self.name()]))
    }

    pub fn delete(&self) -> io::Result<()> {
        status(self.cmd().args(["delete", "--force", self.name()]))
    }
}

fn status(c: &mut Command) -> io::Result<()> {
    let out = c.stdin(Stdio::null()).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}
