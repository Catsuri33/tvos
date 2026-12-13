//! Writing a release's root filesystem onto the other slot's partition.
//!
//! The layer streams from the registry straight onto the partition, hashed
//! as it goes ([`matte_oci::Source::blob_to`] checks size and digest). Its
//! first 4 KiB (the squashfs superblock) are zeroed before anything else
//! and written last, once the rest is on the disk and the digest matched:
//! until then the slot holds no filesystem at all, so a half-written slot,
//! after a power cut or a bad download, can never be mounted or booted.
//! Then the whole partition is read back and hashed again.
//!
//! Large buffered writes, synced every 32 MiB and dropped from the page
//! cache, so the box's memory isn't filled with a copy of the system.

use crate::fetch::Layer;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const HEAD: usize = 4096;
const SYNC_EVERY: u64 = 32 << 20;

/// Called with each chunk's size before it is written or read back: it
/// may sleep (low priority, slower while something plays), and returns
/// false to stop.
pub type Pace<'a> = &'a mut dyn FnMut(usize) -> bool;

struct SlotWriter<'a> {
    f: &'a File,
    pos: u64,
    head: Vec<u8>,
    synced: u64,
    pace: Pace<'a>,
    progress: &'a dyn Fn(u64),
}

impl Write for SlotWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !(self.pace)(buf.len()) {
            // Not Interrupted: write_all would try again forever.
            return Err(io::Error::other("stopped"));
        }
        let mut rest = buf;
        if (self.pos as usize) < HEAD {
            let n = (HEAD - self.pos as usize).min(rest.len());
            self.head.extend_from_slice(&rest[..n]);
            self.pos += n as u64;
            rest = &rest[n..];
        }
        if !rest.is_empty() {
            self.f.write_all_at(rest, self.pos)?;
            self.pos += rest.len() as u64;
        }
        if self.pos - self.synced >= SYNC_EVERY {
            self.f.sync_data()?;
            drop_cache(self.f, self.synced, self.pos - self.synced);
            self.synced = self.pos;
        }
        (self.progress)(self.pos);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn drop_cache(f: &File, at: u64, len: u64) {
    unsafe {
        libc::posix_fadvise(
            f.as_raw_fd(),
            at as libc::off_t,
            len as libc::off_t,
            libc::POSIX_FADV_DONTNEED,
        )
    };
}

/// Mark the slot as holding nothing: its first block zeroed.
pub fn invalidate(dev: &Path) -> Result<(), String> {
    let e = |x: io::Error| format!("{}: {x}", dev.display());
    let f = std::fs::OpenOptions::new().write(true).open(dev).map_err(e)?;
    f.write_all_at(&[0u8; HEAD], 0).map_err(e)?;
    f.sync_all().map_err(e)
}

/// Write `layer` from `src` onto `dev`, then check it there. Any failure
/// leaves the slot invalid (first block zero).
pub fn write_rootfs(
    src: &mut dyn matte_oci::Source,
    layer: &Layer,
    dev: &Path,
    pace: Pace,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    write_with(layer, dev, pace, progress, &mut |w| {
        src.blob_to(&layer.digest, layer.size, w)
            .map_err(|x| format!("download: {x}"))
    })
}

/// [`write_rootfs`] from a local squashfs (`matte-updated install`, for
/// tests on a box): its digest first, then the same write and check.
pub fn write_rootfs_file(file: &Path, dev: &Path, pace: Pace) -> Result<(), String> {
    let e = |x: io::Error| format!("{}: {x}", file.display());
    let mut h = Sha256::new();
    let mut f = File::open(file).map_err(e)?;
    let size = io::copy(&mut f, &mut HashWriter(&mut h)).map_err(e)?;
    let layer = Layer {
        digest: format!(
            "sha256:{}",
            h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
        ),
        size,
    };
    write_with(&layer, dev, pace, &|_| {}, &mut |w| {
        let mut f = File::open(file).map_err(e)?;
        io::copy(&mut f, w).map(|_| ()).map_err(e)
    })
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_with(
    layer: &Layer,
    dev: &Path,
    pace: Pace,
    progress: &dyn Fn(u64),
    fetch: &mut dyn FnMut(&mut dyn Write) -> Result<(), String>,
) -> Result<(), String> {
    let e = |x: io::Error| format!("{}: {x}", dev.display());
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dev)
        .map_err(e)?;
    let room = matte_disk::blockdev::size(&f).map_err(e)?;
    if layer.size > room {
        return Err(format!(
            "the system ({} MiB) is larger than its partition ({} MiB)",
            layer.size >> 20,
            room >> 20
        ));
    }
    if (layer.size as usize) < HEAD {
        return Err("the system layer is too small".into());
    }
    f.write_all_at(&[0u8; HEAD], 0).map_err(e)?;
    f.sync_all().map_err(e)?;
    let mut w = SlotWriter {
        f: &f,
        pos: 0,
        head: Vec::with_capacity(HEAD),
        synced: 0,
        pace,
        progress,
    };
    fetch(&mut w)?;
    if w.pos != layer.size {
        return Err(format!("{} bytes, not {}", w.pos, layer.size));
    }
    f.sync_all().map_err(e)?;
    let head = std::mem::take(&mut w.head);
    let pace = w.pace;
    f.write_all_at(&head, 0).map_err(e)?;
    f.sync_all().map_err(e)?;
    if let Err(x) = read_back(&f, layer, pace) {
        let _ = f.write_all_at(&[0u8; HEAD], 0);
        let _ = f.sync_all();
        return Err(x);
    }
    Ok(())
}

/// Hash what is on the partition now (from the disk, not the page cache).
fn read_back(f: &File, layer: &Layer, pace: Pace) -> Result<(), String> {
    let _ = matte_disk::blockdev::flush_buffers(f);
    drop_cache(f, 0, layer.size);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut left = layer.size;
    let mut r = f;
    use std::io::{Seek, SeekFrom};
    r.seek(SeekFrom::Start(0)).map_err(|x| x.to_string())?;
    while left > 0 {
        let n = (left as usize).min(buf.len());
        if !pace(n) {
            return Err("stopped".into());
        }
        r.read_exact(&mut buf[..n]).map_err(|x| format!("read back: {x}"))?;
        h.update(&buf[..n]);
        left -= n as u64;
    }
    drop_cache(f, 0, layer.size);
    let got = format!(
        "sha256:{}",
        h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    if !matte_app_trust::digest_eq(&got, &layer.digest) {
        return Err(format!("read back: the partition holds {got}, not {}", layer.digest));
    }
    Ok(())
}

/// A pace that stops when `stop` is set, and otherwise lets `throttle`
/// decide how long each chunk waits.
pub fn pacer<'a>(
    stop: &'a AtomicBool,
    mut throttle: impl FnMut(usize) + 'a,
) -> impl FnMut(usize) -> bool + 'a {
    move |n| {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        throttle(n);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matte_oci::Layout;

    fn tempdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("matte-updated-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn system(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 % 251) as u8 + 1).collect()
    }

    fn setup(name: &str, data: &[u8]) -> (std::path::PathBuf, Layout, Layer, std::path::PathBuf) {
        let dir = tempdir(name);
        let l = Layout::create(&dir.join("oci"), "x").unwrap();
        let digest = l.put_blob(data).unwrap();
        let part = dir.join("system_b");
        std::fs::write(&part, vec![0xEEu8; data.len() + 8192]).unwrap();
        let layer = Layer {
            digest,
            size: data.len() as u64,
        };
        (dir, l, layer, part)
    }

    #[test]
    fn writes_the_layer_and_its_head_last() {
        let data = system(100_000);
        let (dir, mut l, layer, part) = setup("ok", &data);
        let seen = std::cell::Cell::new(0);
        let mut pace = |_: usize| true;
        write_rootfs(&mut l, &layer, &part, &mut pace, &|p| seen.set(p)).unwrap();
        let on_disk = std::fs::read(&part).unwrap();
        assert_eq!(&on_disk[..data.len()], &data[..]);
        assert_eq!(seen.get(), data.len() as u64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_digest_halfway_leaves_the_slot_invalid() {
        let data = system(100_000);
        let (dir, mut l, layer, part) = setup("bad", &data);
        // The blob changes in the registry: same digest, other bytes.
        let blob = dir.join("oci/blobs/sha256").join(&layer.digest[7..]);
        let mut evil = data.clone();
        evil[60_000] ^= 1;
        std::fs::write(&blob, &evil).unwrap();
        let mut pace = |_: usize| true;
        let r = write_rootfs(&mut l, &layer, &part, &mut pace, &|_| {});
        assert!(r.unwrap_err().contains("download"));
        let on_disk = std::fs::read(&part).unwrap();
        assert_eq!(&on_disk[..HEAD], &[0u8; HEAD], "no filesystem in the slot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopped_halfway_like_a_power_cut_then_written_again() {
        let data = system(300_000);
        let (dir, mut l, layer, part) = setup("cut", &data);
        let stop = AtomicBool::new(false);
        let mut written = 0usize;
        let mut pace = pacer(&stop, |n| {
            written += n;
            if written > 100_000 {
                stop.store(true, Ordering::Relaxed);
            }
        });
        assert!(write_rootfs(&mut l, &layer, &part, &mut pace, &|_| {}).is_err());
        assert_eq!(&std::fs::read(&part).unwrap()[..HEAD], &[0u8; HEAD]);
        // The next check writes it from scratch.
        let mut pace = |_: usize| true;
        write_rootfs(&mut l, &layer, &part, &mut pace, &|_| {}).unwrap();
        assert_eq!(&std::fs::read(&part).unwrap()[..data.len()], &data[..]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_layer_larger_than_the_partition_is_refused() {
        let data = system(10_000);
        let (dir, mut l, mut layer, part) = setup("big", &data);
        layer.size = 1 << 40;
        let mut pace = |_: usize| true;
        let r = write_rootfs(&mut l, &layer, &part, &mut pace, &|_| {});
        assert!(r.unwrap_err().contains("larger than its partition"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
