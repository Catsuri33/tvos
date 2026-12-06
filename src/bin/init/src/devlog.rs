//! Development builds (`tvos.dev` on the kernel command line): every boot's
//! logs are kept on the data partition, so a box that fails without a
//! screen or serial port can be diagnosed afterwards by reading the stick
//! on another computer.
//!
//!   /data/log/boot-<n>/kernel.log   the kernel log (/dev/kmsg, from boot)
//!   /data/log/boot-<n>/init.log     init's own messages
//!   /data/log/boot-<n>/<service>.log
//!
//! The last `KEEP` boots are kept. The data filesystem is synced every
//! second, so pulling the power loses at most about a second of log. Each
//! line of init.log and the services' logs starts with the time since boot,
//! as the kernel's do, so all of them line up.
//!
//! `just hw-logs` copies them from the stick plugged into a PC.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

const KEEP: usize = 5;

pub fn enabled() -> bool {
    std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| is_dev_cmdline(&c))
}

pub fn is_dev_cmdline(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == "tvos.dev")
}

/// Lines written to log files carry the time since boot (development
/// builds: set by `start`).
static STAMP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A log file written line by line (made durable by the syncer thread that
/// `start` runs on development builds).
pub struct SyncedFile {
    file: File,
    stamp: bool,
}

impl SyncedFile {
    pub fn create(path: &Path) -> Option<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        Some(Self {
            file,
            stamp: STAMP.load(std::sync::atomic::Ordering::Relaxed),
        })
    }

    pub fn line(&mut self, line: &str) {
        let _ = if self.stamp {
            writeln!(self.file, "{} {line}", uptime_stamp())
        } else {
            writeln!(self.file, "{line}")
        };
    }
}

/// "[   12.345678]": the time since boot, as the kernel log shows it.
fn uptime_stamp() -> String {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    format!("[{:5}.{:06}]", ts.tv_sec, ts.tv_nsec / 1000)
}

/// Boot directory numbers already under `root`.
fn boots(root: &Path) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(root)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str()?.strip_prefix("boot-")?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Create this boot's directory under `root` (e.g. /data/log), drop the
/// oldest ones beyond `KEEP`, start saving the kernel log and init's own
/// output. Returns the directory for the services' logs.
pub fn start(root: &Path) -> Option<PathBuf> {
    std::fs::create_dir_all(root).ok()?;
    let existing = boots(root);
    let n = existing.last().map_or(1, |l| l + 1);
    for old in existing
        .iter()
        .take((existing.len() + 1).saturating_sub(KEEP))
    {
        let _ = std::fs::remove_dir_all(root.join(format!("boot-{old}")));
    }
    let dir = root.join(format!("boot-{n}"));
    std::fs::create_dir_all(&dir).ok()?;
    let _ = std::fs::write(root.join("latest"), format!("boot-{n}\n"));

    // Every second, write everything to the disk: a quiet log must reach
    // it too, not only one that keeps getting new lines.
    // (Threads made with a Builder: `thread::spawn` panics when it can't,
    // and a panic aborts PID 1.)
    if let Ok(d) = File::open(&dir) {
        let syncer = std::thread::Builder::new()
            .name("devlog-sync".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                unsafe { libc::syncfs(d.as_raw_fd()) };
            });
        if let Err(e) = syncer {
            log::warn!("devlog: no syncer thread ({e}); logs reach the disk later");
        }
    }

    // Kernel log: /dev/kmsg replays the whole buffer from boot, then follows
    // (its records carry their own time). Everything else is stamped.
    let kernel_log = SyncedFile::create(&dir.join("kernel.log"));
    STAMP.store(true, std::sync::atomic::Ordering::Relaxed);
    if let (Ok(kmsg), Some(mut out)) = (File::open("/dev/kmsg"), kernel_log) {
        let _ = std::thread::Builder::new()
            .name("devlog-kmsg".into())
            .spawn(move || {
                for rec in BufReader::new(kmsg).lines() {
                    match rec {
                        Ok(r) => out.line(&format_kmsg(&r)),
                        // EPIPE: records were overwritten before we read them.
                        Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {
                            out.line("[ ... some kernel messages were lost ... ]")
                        }
                        Err(_) => break,
                    }
                }
            });
    }

    // init's own messages: send our stderr through a pipe that copies to
    // the console and to init.log.
    if let Some(mut out) = SyncedFile::create(&dir.join("init.log")) {
        let mut fds = [0; 2];
        let console = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3) };
        if console >= 0 && unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == 0 {
            let reader = unsafe { File::from_raw_fd(fds[0]) };
            let mut console = unsafe { File::from_raw_fd(console) };
            let copier = std::thread::Builder::new()
                .name("devlog-init".into())
                .spawn(move || {
                    let mut reader = BufReader::new(reader);
                    let mut buf = Vec::new();
                    // Bytes, not `lines()`: one line that isn't UTF-8 must not
                    // stop the copy (init would then block on a full pipe).
                    while reader.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                        let line = String::from_utf8_lossy(&buf);
                        let line = line.trim_end_matches('\n');
                        let _ = writeln!(console, "{line}");
                        out.line(line);
                        buf.clear();
                    }
                });
            // Only with a thread to read the pipe: unread, it would fill
            // and block every log line of PID 1.
            match copier {
                Ok(_) => unsafe {
                    libc::dup2(fds[1], 2);
                },
                Err(e) => log::warn!("devlog: no thread for init.log: {e}"),
            }
            unsafe { libc::close(fds[1]) };
        } else if console >= 0 {
            unsafe { libc::close(console) };
        }
    }
    Some(dir)
}

/// "6,339,5140900,-;message" -> "[    5.140900] message"
pub fn format_kmsg(rec: &str) -> String {
    let Some((head, msg)) = rec.split_once(';') else {
        return rec.to_string();
    };
    let usec: u64 = head
        .split(',')
        .nth(2)
        .and_then(|t| t.parse().ok())
        .unwrap_or(0);
    format!("[{:5}.{:06}] {msg}", usec / 1_000_000, usec % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_stamps_look_like_the_kernel_logs() {
        let s = uptime_stamp();
        assert!(s.starts_with('[') && s.ends_with(']'), "{s}");
        let (secs, frac) = s[1..s.len() - 1].trim().split_once('.').unwrap();
        assert!(secs.parse::<u64>().is_ok() && frac.len() == 6, "{s}");
    }

    #[test]
    fn dev_flag_is_a_whole_word() {
        assert!(is_dev_cmdline("root=PARTLABEL=rootfs ro tvos.dev quiet"));
        assert!(!is_dev_cmdline("root=PARTLABEL=rootfs ro tvos.devices=1"));
    }

    #[test]
    fn formats_kernel_records() {
        assert_eq!(
            format_kmsg("6,339,5140900,-;usb 1-1: new device"),
            "[    5.140900] usb 1-1: new device"
        );
    }

    #[test]
    fn keeps_the_last_boots() {
        let root = std::env::temp_dir().join(format!("tvos-devlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for i in 1..=7 {
            std::fs::create_dir_all(root.join(format!("boot-{i}"))).unwrap();
        }
        // start() would also redirect stderr; test the numbering and pruning only.
        let existing = boots(&root);
        let n = existing.last().map_or(1, |l| l + 1);
        let drop: Vec<u32> = existing
            .iter()
            .take((existing.len() + 1).saturating_sub(KEEP))
            .copied()
            .collect();
        assert_eq!(n, 8);
        assert_eq!(drop, vec![1, 2, 3], "7 old + 1 new, keep 5");
        let _ = std::fs::remove_dir_all(&root);
    }
}
