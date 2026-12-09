//! Opaque handles over one location (the viewer's drives), resolved with
//! `openat2` beneath its root: no `..`, no symlinks, no magic links.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use matte_api::storage::{Entry, Kind, LIST_PAGE};

/// Handles one connection may hold.
const MAX_HANDLES: usize = 100_000;
const ROOT: &str = "media";

pub struct Handles {
    root: OwnedFd,
    /// handle → path relative to the root ("" is the root).
    paths: HashMap<String, String>,
    next: u64,
    salt: u64,
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 255
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !n.chars().any(char::is_control)
}

fn openat2(dir: &OwnedFd, rel: &str, flags: i32, mode: u64) -> io::Result<OwnedFd> {
    let path = CString::new(if rel.is_empty() { "." } else { rel }).map_err(io::Error::other)?;
    // struct open_how { u64 flags, mode, resolve } (libc's is non-exhaustive).
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC | libc::O_NOCTTY) as u64,
        mode,
        resolve: libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            path.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

fn fstat(fd: &OwnedFd) -> io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

impl Handles {
    pub fn new(root: &Path) -> io::Result<Self> {
        let f = std::fs::File::open(root)?;
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            ^ (std::process::id() as u64) << 32;
        let mut h = Self {
            root: f.into(),
            paths: HashMap::new(),
            next: 0,
            salt,
        };
        h.paths.insert(ROOT.into(), String::new());
        Ok(h)
    }

    fn issue(&mut self, rel: String) -> String {
        if let Some((h, _)) = self.paths.iter().find(|(_, p)| **p == rel) {
            return h.clone();
        }
        if self.paths.len() >= MAX_HANDLES {
            // Old ones go; the app lists again.
            self.paths.retain(|h, _| h == ROOT);
        }
        self.next += 1;
        let h = format!(
            "{:016x}{:08x}",
            self.salt.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ self.next,
            self.next
        );
        self.paths.insert(h.clone(), rel);
        h
    }

    fn path(&self, handle: &str) -> io::Result<&str> {
        self.paths
            .get(handle)
            .map(String::as_str)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))
    }

    pub fn root_entry(&self) -> Entry {
        Entry {
            handle: ROOT.into(),
            name: "Drives".into(),
            kind: Kind::Directory,
            size: None,
        }
    }

    /// A page of a folder's entries (files and folders only), by name.
    pub fn list(&mut self, handle: &str, offset: usize) -> io::Result<(Vec<Entry>, bool)> {
        let rel = self.path(handle)?.to_string();
        let dir = openat2(&self.root, &rel, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let mut names = Vec::new();
        unsafe {
            let dup = libc::dup(dir.as_raw_fd());
            let d = libc::fdopendir(dup);
            if d.is_null() {
                libc::close(dup);
                return Err(io::Error::last_os_error());
            }
            loop {
                let e = libc::readdir64(d);
                if e.is_null() {
                    break;
                }
                let name = CStr::from_ptr((*e).d_name.as_ptr())
                    .to_string_lossy()
                    .to_string();
                if name != "." && name != ".." && valid_name(&name) {
                    names.push(name);
                }
                if names.len() > 100_000 {
                    break;
                }
            }
            libc::closedir(d);
        }
        names.sort();
        let truncated = names.len() > offset + LIST_PAGE;
        let mut out = Vec::new();
        for name in names.into_iter().skip(offset).take(LIST_PAGE) {
            let c = CString::new(name.as_str()).map_err(io::Error::other)?;
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::fstatat(
                    dir.as_raw_fd(),
                    c.as_ptr(),
                    &mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                continue;
            }
            let kind = match st.st_mode & libc::S_IFMT {
                libc::S_IFREG => Kind::File,
                libc::S_IFDIR => Kind::Directory,
                _ => continue, // links, devices, sockets: not shown
            };
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let size = (kind == Kind::File).then_some(st.st_size as i64);
            out.push(Entry {
                handle: self.issue(child),
                name,
                kind,
                size,
            });
        }
        Ok((out, truncated))
    }

    /// A file's fd, and its size.
    pub fn open(&self, handle: &str, write: bool) -> io::Result<(OwnedFd, i64)> {
        let rel = self.path(handle)?;
        let flags = if write { libc::O_RDWR } else { libc::O_RDONLY };
        let fd = openat2(&self.root, rel, flags, 0)?;
        let st = fstat(&fd)?;
        if st.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        Ok((fd, st.st_size as i64))
    }

    /// A new file in a folder, opened read-write.
    pub fn create(&mut self, directory: &str, name: &str) -> io::Result<(OwnedFd, String)> {
        let rel = self.path(directory)?.to_string();
        let child = if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        };
        let fd = openat2(
            &self.root,
            &child,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o644,
        )?;
        Ok((fd, self.issue(child)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn tree(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("matte-storaged-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("media/usb1/films")).unwrap();
        std::fs::write(d.join("media/usb1/films/a.mkv"), "film").unwrap();
        std::fs::write(d.join("secret"), "outside").unwrap();
        std::os::unix::fs::symlink(d.join("secret"), d.join("media/usb1/link")).unwrap();
        std::os::unix::fs::symlink("../../secret", d.join("media/usb1/rel")).unwrap();
        d
    }

    #[test]
    fn walk_open_and_never_leave() {
        let d = tree("walk");
        let mut h = Handles::new(&d.join("media")).unwrap();
        let (root, _) = h.list("media", 0).unwrap();
        assert_eq!(
            root.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["usb1"]
        );
        let (usb, _) = h.list(&root[0].handle, 0).unwrap();
        // Links are not listed.
        assert_eq!(
            usb.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["films"]
        );
        let (films, _) = h.list(&usb[0].handle, 0).unwrap();
        let (fd, size) = h.open(&films[0].handle, false).unwrap();
        assert_eq!(size, 4);
        let mut s = String::new();
        std::fs::File::from(fd).read_to_string(&mut s).unwrap();
        assert_eq!(s, "film");
        // A handle is only one we issued.
        assert!(h.open("../secret", false).is_err());
        assert!(h.list("nonexistent", 0).is_err());
        // Paths are never taken from the app; even if a handle pointed at a
        // link, openat2 refuses it.
        let forged = h.issue("usb1/link".into());
        assert!(h.open(&forged, false).is_err());
        let forged = h.issue("usb1/rel".into());
        assert!(h.open(&forged, false).is_err());
        let forged = h.issue("../secret".into());
        assert!(h.open(&forged, false).is_err());
        // A folder isn't a file.
        assert!(h.open(&usb[0].handle, false).is_err());
    }

    #[test]
    fn create_and_names() {
        let d = tree("create");
        let mut h = Handles::new(&d.join("media")).unwrap();
        let (root, _) = h.list("media", 0).unwrap();
        let (_, handle) = h.create(&root[0].handle, "new.txt").unwrap();
        assert!(h.create(&root[0].handle, "new.txt").is_err());
        assert!(h.open(&handle, true).is_ok());
        for bad in ["", ".", "..", "a/b", "x\n"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }
}
