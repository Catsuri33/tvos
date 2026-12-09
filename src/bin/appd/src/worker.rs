//! The unpack worker (decision 0038): `matte-appd --unpack <mkfs.erofs>`,
//! started by appd with the downloaded blob on stdin and the image file
//! (already created, owned by the worker's uid) as fd 3. It drops what it
//! can before it reads a byte, then pipes the checked tar into mkfs.erofs.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use matte_appstore::store::Converter;
use matte_appstore::{unpack, Error};

/// The uid the worker runs as on the box: not an app's, not root.
pub const UNPACK_UID: u32 = 199_999;

/// Limits on the worker process itself. No RLIMIT_FSIZE: mkfs.erofs
/// stages tar data far past the end of the image (sparse) and would be
/// killed; what goes in is capped by `unpack::Limits`, and the image's
/// size is checked after.
pub const MAX_IMAGE: u64 = 1536 * 1024 * 1024;
const MAX_AS: u64 = 1024 * 1024 * 1024;
const MAX_CPU_SECS: u64 = 600;

fn rlimit(res: libc::__rlimit_resource_t, v: u64) -> std::io::Result<()> {
    let l = libc::rlimit {
        rlim_cur: v,
        rlim_max: v,
    };
    if unsafe { libc::setrlimit(res, &l) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// In the child, before exec: no privileges left.
fn drop_privileges(as_root: bool) -> std::io::Result<()> {
    rlimit(libc::RLIMIT_AS, MAX_AS)?;
    rlimit(libc::RLIMIT_CPU, MAX_CPU_SECS)?;
    rlimit(libc::RLIMIT_CORE, 0)?;
    if as_root {
        unsafe {
            if libc::setgroups(0, std::ptr::null()) != 0
                || libc::setresgid(UNPACK_UID, UNPACK_UID, UNPACK_UID) != 0
                || libc::setresuid(UNPACK_UID, UNPACK_UID, UNPACK_UID) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// appd's side: run the worker for one payload.
pub struct Worker {
    pub exe: PathBuf,
    pub mkfs: PathBuf,
    /// Drop to UNPACK_UID (appd runs as root on the box; tests don't).
    pub as_root: bool,
}

impl Converter for Worker {
    fn convert(&self, blob: &Path, image: &Path) -> Result<unpack::Stats, Error> {
        let input = std::fs::File::open(blob)?;
        let out = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(image)?;
        if self.as_root {
            std::os::unix::fs::fchown(&out, Some(UNPACK_UID), Some(UNPACK_UID))?;
        }
        let out_fd: OwnedFd = out.into();
        let raw = out_fd.as_raw_fd();
        let as_root = self.as_root;
        let mut cmd = Command::new(&self.exe);
        cmd.arg("--unpack")
            .arg(&self.mkfs)
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            cmd.pre_exec(move || {
                if raw == 3 {
                    // dup2 onto itself keeps close-on-exec: clear it.
                    let flags = libc::fcntl(3, libc::F_GETFD);
                    libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                } else if libc::dup2(raw, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                drop_privileges(as_root)
            });
        }
        let out = cmd
            .output()
            .map_err(|e| Error::Io(format!("unpack worker: {e}")))?;
        drop(out_fd);
        let size = std::fs::metadata(image)?.len();
        if out.status.success() && size > MAX_IMAGE {
            return Err(Error::Payload(format!("the image is {size} bytes")));
        }
        if !out.status.success() {
            return Err(Error::Payload(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        serde_json::from_slice::<StatsOut>(&out.stdout)
            .map(|s| unpack::Stats {
                files: s.files,
                dirs: s.dirs,
                links: s.links,
                bytes: s.bytes,
            })
            .map_err(|e| Error::Io(format!("unpack worker said: {e}")))
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StatsOut {
    files: usize,
    dirs: usize,
    links: usize,
    bytes: u64,
}

/// The worker's side: `--unpack <mkfs.erofs>`. Exits 0 with its stats as
/// JSON on stdout, or 1 with why on stderr.
pub fn main(mkfs: &str) -> ! {
    let r = (|| -> Result<unpack::Stats, Error> {
        // fd 3 is the image; mkfs.erofs opens it by this path.
        let image = unsafe { OwnedFd::from_raw_fd(3) };
        let raw = image.as_raw_fd();
        let mut child = Command::new(mkfs);
        child
            .args([
                "--tar=f",
                "-T0",
                "--all-root",
                "--quiet",
                "/proc/self/fd/3",
                "/proc/self/fd/0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            child.pre_exec(move || {
                // Keep it at 3 in mkfs.erofs (exec closes CLOEXEC fds).
                let flags = libc::fcntl(raw, libc::F_GETFD);
                libc::fcntl(raw, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                Ok(())
            });
        }
        let mut child = child
            .spawn()
            .map_err(|e| Error::Io(format!("{mkfs}: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::Io("no pipe".into()))?;
        let blob = std::io::BufReader::new(std::io::stdin().lock().take(u64::MAX));
        let r = unpack::convert(
            blob,
            std::io::BufWriter::new(stdin),
            unpack::Limits::default(),
        );
        let out = child.wait_with_output()?;
        drop(image);
        // mkfs.erofs stopping early shows here as a broken pipe: its own
        // message says why.
        if !out.status.success() {
            return Err(Error::Payload(format!(
                "mkfs.erofs ({}): {}{}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim(),
                String::from_utf8_lossy(&out.stdout).trim()
            )));
        }
        let stats = r?;
        if !out.status.success() {
            return Err(Error::Payload(format!(
                "mkfs.erofs ({}): {}{}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim(),
                String::from_utf8_lossy(&out.stdout).trim()
            )));
        }
        Ok(stats)
    })();
    match r {
        Ok(s) => {
            let out = StatsOut {
                files: s.files,
                dirs: s.dirs,
                links: s.links,
                bytes: s.bytes,
            };
            println!("{}", serde_json::to_string(&out).unwrap_or_default());
            std::process::exit(0)
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
    }
}
