//! inotify on one directory, so a process sleeps until a file appears or
//! changes instead of looking again on a timer.
//!
//! - `DirWatch`: the events of one directory, to wait on or to add to a
//!   `poll` set;
//! - `wait_for`: block until a file exists (a service's socket, the system
//!   bus);
//! - `on_change`: call a function whenever a file is written or replaced
//!   (the settings file, which the shell replaces with a rename);
//! - `Uevents`: the kernel's device events, filtered by subsystem.
//!
//! The kernels Matte builds always have inotify (`CONFIG_INOTIFY_USER`).
//! Where it is missing (an odd development kernel), `wait_for` and
//! `on_change` say so in the log and fall back to looking every second:
//! slower, never stuck.

use std::ffi::{CString, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use libc::{IN_ATTRIB, IN_CLOSE_WRITE, IN_CREATE, IN_DELETE, IN_MOVED_FROM, IN_MOVED_TO};

/// How often the fallbacks look when inotify can't be had.
const FALLBACK: Duration = Duration::from_secs(1);

/// inotify on one directory.
pub struct DirWatch(OwnedFd);

impl DirWatch {
    /// Watch `dir` for the events in `mask` (`IN_CREATE | IN_MOVED_TO`...).
    pub fn new(dir: &Path, mask: u32) -> io::Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let c = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(io::Error::other)?;
        if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), mask) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(fd))
    }

    /// The names the pending events are about (without waiting). An event
    /// on the directory itself, or a queue overflow, gives an empty name:
    /// "something changed, look again".
    pub fn drain(&self) -> Vec<OsString> {
        let mut names = Vec::new();
        // Room for many events; aligned for inotify_event.
        let mut buf = vec![0u64; 512];
        loop {
            let n =
                unsafe { libc::read(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len() * 8) };
            if n <= 0 {
                return names;
            }
            let bytes =
                unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n as usize) };
            let head = std::mem::size_of::<libc::inotify_event>();
            let mut at = 0;
            while at + head <= bytes.len() {
                let ev = unsafe {
                    std::ptr::read_unaligned(bytes[at..].as_ptr().cast::<libc::inotify_event>())
                };
                let name = &bytes[at + head..(at + head + ev.len as usize).min(bytes.len())];
                let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                names.push(OsString::from_vec(name.to_vec()));
                at += head + ev.len as usize;
            }
        }
    }

    /// Wait for events up to `timeout` (`None`: as long as it takes), then
    /// return their names (empty after a timeout).
    pub fn wait(&self, timeout: Option<Duration>) -> Vec<OsString> {
        let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as i32);
        let mut pfd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut pfd, 1, ms) } > 0 {
            self.drain()
        } else {
            Vec::new()
        }
    }
}

impl AsRawFd for DirWatch {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// The directory a file is in, and its name in it.
fn split(path: &Path) -> Option<(PathBuf, OsString)> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Some((dir, path.file_name()?.to_os_string()))
}

/// Block until `path` exists, up to `timeout` (`None`: as long as it
/// takes). Returns whether it exists. Its directory must exist.
pub fn wait_for(path: &Path, timeout: Option<Duration>) -> bool {
    let deadline = timeout.map(|t| Instant::now() + t);
    let left = || deadline.map(|d| d.saturating_duration_since(Instant::now()));
    let Some((dir, name)) = split(path) else {
        return path.exists();
    };
    let watch = match DirWatch::new(&dir, IN_CREATE | IN_MOVED_TO) {
        Ok(w) => Some(w),
        Err(e) => {
            log::warn!("{}: no inotify ({e}); looking every second", dir.display());
            None
        }
    };
    loop {
        // After the watch is set up: a file made in between isn't missed.
        if path.exists() {
            return true;
        }
        if left().is_some_and(|l| l.is_zero()) {
            return false;
        }
        match &watch {
            Some(w) => {
                let names = w.wait(left());
                if names.iter().any(|n| *n == name || n.is_empty()) {
                    continue;
                }
            }
            None => std::thread::sleep(left().map_or(FALLBACK, |l| l.min(FALLBACK))),
        }
    }
}

/// Call `f` (on a thread of its own) whenever `path` is written, replaced
/// by a rename, or removed. `path`'s directory is created if missing.
pub fn on_change(path: &Path, f: impl Fn() + Send + 'static) -> io::Result<()> {
    let (dir, name) = split(path).ok_or_else(|| io::Error::other("not a file path"))?;
    std::fs::create_dir_all(&dir)?;
    let watch = DirWatch::new(&dir, IN_CLOSE_WRITE | IN_MOVED_TO | IN_DELETE);
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("watch".into())
        .spawn(move || match watch {
            Ok(w) => loop {
                let names = w.wait(None);
                if names.iter().any(|n| *n == name || n.is_empty()) {
                    f();
                }
            },
            Err(e) => {
                log::warn!("{}: no inotify ({e}); looking every second", dir.display());
                let stamp = |p: &Path| {
                    std::fs::metadata(p)
                        .ok()
                        .and_then(|m| Some((m.modified().ok()?, m.len())))
                };
                let mut last = stamp(&path);
                loop {
                    std::thread::sleep(FALLBACK);
                    let now = stamp(&path);
                    if now != last {
                        last = now;
                        f();
                    }
                }
            }
        })?;
    Ok(())
}

/// Kernel uevents (netlink): devices coming and going, for a service that
/// follows a few subsystems (sound cards, CEC adapters). Any number of
/// processes may listen; devd stays the one that acts on USB devices.
pub struct Uevents(OwnedFd);

impl Uevents {
    pub fn open() -> io::Result<Self> {
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                libc::NETLINK_KOBJECT_UEVENT,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as u16;
        addr.nl_groups = 1; // kernel uevents
        let r = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                &addr as *const _ as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_nl>() as u32,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(fd))
    }

    /// Read the pending uevents (without waiting): was any about a device
    /// of one of `subsystems`? A lost burst (the queue overflowed) counts
    /// as yes: look again.
    pub fn drain(&self, subsystems: &[&str]) -> bool {
        let mut buf = vec![0u8; 8192];
        let mut any = false;
        loop {
            let n =
                unsafe { libc::recv(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 {
                if io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) {
                    any = true;
                    continue;
                }
                return any;
            }
            if n == 0 {
                return any;
            }
            any |= buf[..n as usize]
                .split(|b| *b == 0)
                .filter_map(|kv| kv.strip_prefix(b"SUBSYSTEM="))
                .any(|sub| subsystems.iter().any(|s| s.as_bytes() == sub));
        }
    }
}

impl AsRawFd for Uevents {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("matte-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn wait_for_sees_a_file_made_later() {
        let d = tmp("wait");
        let f = d.join("svc.sock");
        assert!(
            !wait_for(&f, Some(Duration::from_millis(50))),
            "times out while absent"
        );
        let g = f.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            std::fs::write(&g, b"").unwrap();
        });
        let start = Instant::now();
        assert!(wait_for(&f, Some(Duration::from_secs(5))));
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "woken by the event, not a timer"
        );
        t.join().unwrap();
        assert!(wait_for(&f, Some(Duration::ZERO)), "already there");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn on_change_hears_writes_and_renames_of_that_file_only() {
        let d = tmp("change");
        let f = d.join("settings.toml");
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        on_change(&f, move || {
            m.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let settle = || std::thread::sleep(Duration::from_millis(100));
        std::fs::write(d.join("other"), b"x").unwrap();
        settle();
        assert_eq!(n.load(Ordering::SeqCst), 0, "another file");
        std::fs::write(d.join("settings.toml.tmp"), b"a = 1").unwrap();
        std::fs::rename(d.join("settings.toml.tmp"), &f).unwrap();
        settle();
        assert!(n.load(Ordering::SeqCst) >= 1, "replaced by a rename");
        let before = n.load(Ordering::SeqCst);
        std::fs::write(&f, b"a = 2").unwrap();
        settle();
        assert!(n.load(Ordering::SeqCst) > before, "written in place");
        let _ = std::fs::remove_dir_all(d);
    }
}
