//! The payload, from the downloaded `tar+zstd` blob to the tar
//! `mkfs.erofs --tar=f` reads (decisions 0035, 0038).
//!
//! Runs in appd's unpack worker (no capability, its own uid, rlimits), never
//! in appd itself. Every entry is checked and rewritten: only folders,
//! regular files and symlinks; no `..`, no absolute paths, nothing under
//! the paths the sandbox mounts over; modes normalized to 0644/0755, owner
//! root, time 0. Sizes are capped before they are written.

use crate::Error;
use std::collections::BTreeSet;
use std::io::{Read, Write};

/// Limits on what one payload may unpack to.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// All files together, unpacked.
    pub total_bytes: u64,
    pub entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total_bytes: 1024 * 1024 * 1024,
            entries: 100_000,
        }
    }
}

/// Every payload's `/etc/resolv.conf`: a link to the host's DNS servers.
/// A payload can't bring its own.
pub const RESOLV_CONF: &str = "etc/resolv.conf";
const RESOLV_TARGET: &str = "/run/dns/resolv.conf";

/// Top-level folders the sandbox mounts over (decision 0037): the system
/// adds them empty; a payload can't bring its own.
pub const RESERVED: &[&str] = &["data", "cache", "tmp", "proc", "dev", "run", "sys", ".matte"];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stats {
    pub files: usize,
    pub dirs: usize,
    pub links: usize,
    pub bytes: u64,
}

/// A `Read` that fails past `limit` bytes: the decompressor can't be made
/// to produce more than the tar may hold (a zip bomb stops here).
struct Capped<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            // One more byte would cross the cap: refuse rather than truncate.
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => Err(std::io::Error::other("the payload unpacks to too much")),
            };
        }
        let max = buf.len().min(self.left.min(usize::MAX as u64) as usize);
        let n = self.inner.read(&mut buf[..max])?;
        self.left -= n as u64;
        Ok(n)
    }
}

/// A path from the archive, made relative and checked. `None`: refused.
pub fn clean_path(raw: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(raw).ok()?;
    if s.len() > 4096 || s.contains('\0') {
        return None;
    }
    let mut parts = Vec::new();
    for c in s.split('/') {
        match c {
            "" | "." => continue,
            ".." => return None,
            c if c.len() > 255 => return None,
            c if c.chars().any(char::is_control) => return None,
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Some(String::new()); // the root itself
    }
    if RESERVED.contains(&parts[0]) || parts.join("/") == RESOLV_CONF {
        return None;
    }
    Some(parts.join("/"))
}

fn header(kind: tar::EntryType, mode: u32, size: u64) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(kind);
    h.set_mode(mode);
    h.set_size(size);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(0);
    h
}

fn bad(s: impl Into<String>) -> Error {
    Error::Payload(s.into())
}

/// Read the compressed payload from `blob`, write the checked tar to `out`,
/// with the skeleton folders added.
pub fn convert(blob: impl Read, out: impl Write, limits: Limits) -> Result<Stats, Error> {
    let decoder =
        ruzstd::decoding::StreamingDecoder::new(blob).map_err(|e| bad(format!("not zstd: {e}")))?;
    // Headers and padding on top of the files: 1 KiB per entry is plenty.
    let cap = limits.total_bytes + (limits.entries as u64) * 1024 + 1024 * 1024;
    let mut archive = tar::Archive::new(Capped {
        inner: decoder,
        left: cap,
    });
    let mut w = tar::Builder::new(out);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stats = Stats::default();

    // The skeleton first.
    for d in RESERVED {
        w.append_data(
            &mut header(tar::EntryType::Directory, 0o755, 0),
            d,
            std::io::empty(),
        )?;
        seen.insert((*d).to_string());
    }
    // The host's DNS servers, there with the network permission (the
    // sandbox mounts its folder, decision 0037).
    w.append_data(
        &mut header(tar::EntryType::Directory, 0o755, 0),
        "etc",
        std::io::empty(),
    )?;
    w.append_link(
        &mut header(tar::EntryType::Symlink, 0o777, 0),
        RESOLV_CONF,
        RESOLV_TARGET,
    )?;
    seen.insert("etc".into());
    seen.insert(RESOLV_CONF.into());

    let entries = archive
        .entries()
        .map_err(|e| bad(format!("not a tar: {e}")))?;
    for (n, entry) in entries.enumerate() {
        if n >= limits.entries {
            return Err(bad(format!("more than {} entries", limits.entries)));
        }
        let mut e = entry.map_err(|e| bad(format!("entry {n}: {e}")))?;
        let raw = e.path_bytes().into_owned();
        let path = clean_path(&raw).ok_or_else(|| {
            bad(format!(
                "path {:?} isn't allowed",
                String::from_utf8_lossy(&raw)
            ))
        })?;
        if path.is_empty() {
            continue; // "./"
        }
        let kind = e.header().entry_type();
        let mode = e.header().mode().unwrap_or(0o644);
        // Parents the archive didn't list.
        let mut parent = String::new();
        for c in path
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map(|x| x.1)
            .unwrap_or(&[])
        {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(c);
            if seen.insert(parent.clone()) {
                w.append_data(
                    &mut header(tar::EntryType::Directory, 0o755, 0),
                    &parent,
                    std::io::empty(),
                )?;
                stats.dirs += 1;
            }
        }
        if !seen.insert(path.clone()) {
            // A folder listed after a file under it was made is fine;
            // anything else twice is ambiguous.
            if kind.is_dir() {
                continue;
            }
            return Err(bad(format!("{path} is in the archive twice")));
        }
        match kind {
            tar::EntryType::Directory => {
                w.append_data(&mut header(kind, 0o755, 0), &path, std::io::empty())?;
                stats.dirs += 1;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                let size = e.header().size().map_err(|e| bad(e.to_string()))?;
                stats.bytes += size;
                if stats.bytes > limits.total_bytes {
                    return Err(bad(format!("more than {} bytes", limits.total_bytes)));
                }
                let m = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                // Exactly `size` bytes: the builder copies what it is given.
                let mut take = (&mut e).take(size);
                w.append_data(
                    &mut header(tar::EntryType::Regular, m, size),
                    &path,
                    &mut take,
                )
                .map_err(|e| bad(format!("{path}: {e}")))?;
                stats.files += 1;
            }
            tar::EntryType::Symlink => {
                let target = e
                    .link_name_bytes()
                    .ok_or_else(|| bad(format!("{path}: a link to nothing")))?
                    .into_owned();
                if target.is_empty() || target.len() > 4096 || target.contains(&0) {
                    return Err(bad(format!("{path}: bad link target")));
                }
                let target = std::str::from_utf8(&target)
                    .map_err(|_| bad(format!("{path}: bad link target")))?;
                // Resolved by the kernel inside the container's root, so it
                // can't leave the image; still never into reserved paths
                // a payload isn't allowed to shadow by name.
                w.append_link(
                    &mut header(tar::EntryType::Symlink, 0o777, 0),
                    &path,
                    target,
                )?;
                stats.links += 1;
            }
            // PAX and GNU extension headers are consumed by the reader.
            other => {
                return Err(bad(format!("{path}: {other:?} entries aren't allowed")));
            }
        }
    }
    w.finish()?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_of(build: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        build(&mut b);
        crate::pack::zstd(&b.into_inner().unwrap())
    }

    fn file(b: &mut tar::Builder<Vec<u8>>, path: &str, mode: u32, data: &[u8]) {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(mode);
        h.set_size(data.len() as u64);
        // Bypass the builder's own path checks: hostile archives don't.
        h.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
        h.set_cksum();
        b.append(&h, data).unwrap();
    }

    fn entries(tar: &[u8]) -> Vec<(String, tar::EntryType, u32, u64)> {
        let mut a = tar::Archive::new(tar);
        a.entries()
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let h = e.header();
                (
                    e.path().unwrap().display().to_string(),
                    h.entry_type(),
                    h.mode().unwrap(),
                    h.uid().unwrap(),
                )
            })
            .collect()
    }

    fn run(blob: &[u8]) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        convert(blob, &mut out, Limits::default())?;
        Ok(out)
    }

    #[test]
    fn a_good_payload_is_normalized() {
        let blob = tar_of(|b| {
            file(b, "app/bin/player", 0o4777, b"#!");
            file(b, "./app/share/x.png", 0o666, b"png");
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            b.append_link(&mut h, "app/current", "/app/bin").unwrap();
        });
        let out = run(&blob).unwrap();
        let e = entries(&out);
        let find = |p: &str| {
            e.iter()
                .find(|x| x.0 == p)
                .unwrap_or_else(|| panic!("{p}: {e:?}"))
                .clone()
        };
        assert_eq!(find("app/bin/player").2, 0o755); // setuid gone
        assert_eq!(find("app/share/x.png").2, 0o644); // world-write gone
        assert_eq!(find("app/bin").1, tar::EntryType::Directory); // parent added
        assert_eq!(find("app/current").1, tar::EntryType::Symlink);
        for d in RESERVED {
            assert_eq!(find(d).1, tar::EntryType::Directory);
        }
        assert_eq!(find(RESOLV_CONF).1, tar::EntryType::Symlink);
        assert!(e.iter().all(|x| x.3 == 0));
    }

    /// `/etc/resolv.conf` is the system's link; the rest of `/etc` is the
    /// app's.
    #[test]
    fn resolv_conf_is_the_systems() {
        let blob = tar_of(|b| file(b, "etc/resolv.conf", 0o644, b"nameserver 6.6.6.6"));
        assert!(run(&blob).is_err());
        let blob = tar_of(|b| file(b, "etc/ssl/cert.pem", 0o644, b"pem"));
        let out = run(&blob).unwrap();
        assert!(entries(&out).iter().any(|x| x.0 == "etc/ssl/cert.pem"));
    }

    #[test]
    fn escapes_and_specials_are_refused() {
        for path in [
            "../etc/passwd",
            "app/../../x",
            "data/x",
            "proc/self",
            ".matte/init",
            "dev/null",
        ] {
            let blob = tar_of(|b| file(b, path, 0o644, b"x"));
            assert!(run(&blob).is_err(), "{path}");
        }
        for kind in [
            tar::EntryType::Char,
            tar::EntryType::Block,
            tar::EntryType::Fifo,
        ] {
            let blob = tar_of(|b| {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(kind);
                h.set_size(0);
                h.set_path("app/dev").unwrap();
                h.set_cksum();
                b.append(&h, std::io::empty()).unwrap();
            });
            assert!(run(&blob).is_err(), "{kind:?}");
        }
        let blob = tar_of(|b| {
            file(b, "app/a", 0o644, b"x");
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Link);
            h.set_size(0);
            b.append_link(&mut h, "app/b", "app/a").unwrap();
        });
        assert!(run(&blob).is_err(), "hard link");
        let blob = tar_of(|b| {
            file(b, "app/a", 0o644, b"x");
            file(b, "app/a", 0o644, b"y");
        });
        assert!(run(&blob).is_err(), "twice");
    }

    #[test]
    fn absolute_paths_are_made_relative() {
        let blob = tar_of(|b| file(b, "/app/x", 0o644, b"x"));
        let out = run(&blob).unwrap();
        assert!(entries(&out).iter().any(|e| e.0 == "app/x"));
    }

    #[test]
    fn bombs_stop_at_the_cap() {
        // 64 MiB of zeros compresses to almost nothing.
        let zeros = vec![0u8; 64 * 1024 * 1024];
        let blob = tar_of(|b| file(b, "app/zeros", 0o644, &zeros));
        assert!(blob.len() < 2 * 1024 * 1024, "{}", blob.len());
        let mut out = Vec::new();
        let limits = Limits {
            total_bytes: 8 * 1024 * 1024,
            entries: 10,
        };
        assert!(convert(&blob[..], &mut out, limits).is_err());
        assert!(out.len() < 16 * 1024 * 1024);
        // Too many entries.
        let blob = tar_of(|b| {
            for i in 0..20 {
                file(b, &format!("app/{i}"), 0o644, b"");
            }
        });
        assert!(convert(&blob[..], &mut Vec::new(), limits).is_err());
    }

    #[test]
    fn not_zstd_or_not_tar() {
        assert!(run(b"plain").is_err());
        assert!(run(&crate::pack::zstd(&[1u8; 2000])).is_err());
    }
}
