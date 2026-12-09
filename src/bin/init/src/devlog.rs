//! Development builds (`matte.dev` on the kernel command line): every boot's
//! logs are kept on the data partition, so a box that fails without a
//! screen or serial port can be diagnosed afterwards by reading the stick
//! on another computer.
//!
//!   /data/log/boot-<n>/kernel.log   the kernel log (/dev/kmsg, from boot)
//!   /data/log/boot-<n>/init.log     init's own messages
//!   /data/log/boot-<n>/<service>.log
//!   /data/log/boot-<n>/app-<id>.log   a sandboxed app's output (appd,
//!                                   from `MATTE_LOG_DIR`)
//!
//!   /data/log/boot-<n>/drm-trace-<k>.log   what the GPU driver logged around
//!                                   a failed or busy commit (below)
//!
//! The last `KEEP` boots are kept. The data filesystem is synced every
//! second, so pulling the power loses at most about a second of log. Each
//! line of init.log and the services' logs starts with the time since boot,
//! as the kernel's do, so all of them line up.
//!
//! `just hw-logs` copies them from the stick plugged into a PC.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

const KEEP: usize = 5;

/// What the DRM core is asked to log in development builds: 0x10 is the
/// atomic commits (`drm.debug`), the ones that say which object a commit was
/// busy with. Override with `matte.drmdebug=<mask>` on the command line, 0
/// for none.
const DRM_DEBUG: u32 = 0x10;
/// Debug lines kept in memory to show what came before a trigger, and how
/// many are saved after it.
const TRACE_BEFORE: usize = 1500;
const TRACE_AFTER: usize = 500;
/// Traces saved per boot at most.
const TRACE_MAX: u32 = 30;

pub fn enabled() -> bool {
    std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| is_dev_cmdline(&c))
}

pub fn is_dev_cmdline(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == "matte.dev")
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

/// The `drm.debug` mask to set: `matte.drmdebug=<n>` (decimal or 0x…), else
/// `DRM_DEBUG`.
pub fn drm_debug_mask(cmdline: &str) -> u32 {
    cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("matte.drmdebug="))
        .and_then(|v| match v.strip_prefix("0x") {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => v.parse().ok(),
        })
        .unwrap_or(DRM_DEBUG)
}

/// What `DrmTrace` did with a kernel record.
#[derive(Debug, PartialEq)]
pub enum Trace {
    /// Not a DRM debug line: it belongs in kernel.log.
    NotDebug,
    /// Kept in memory, nothing to save yet.
    Held,
    /// A trigger: a new trace starts with these lines (what came before,
    /// then the trigger).
    Start(Vec<String>),
    /// A line of the trace being saved.
    Line(String),
}

/// DRM debug output is far too much to keep (every commit says several
/// dozen lines, 24 to 60 commits a second): it stays out of kernel.log. The
/// last lines are held in memory, and when the driver reports something
/// wrong (a commit busy with the previous one, a timeout, an underrun) they
/// are saved with the lines that follow, one file per event.
pub struct DrmTrace {
    before: VecDeque<String>,
    after_left: usize,
}

impl DrmTrace {
    pub fn new() -> Self {
        Self {
            before: VecDeque::new(),
            after_left: 0,
        }
    }

    /// A DRM debug record: kernel level 7 and "[drm:function]" in it.
    fn is_debug(rec: &str) -> bool {
        let Some((head, msg)) = rec.split_once(';') else {
            return false;
        };
        let level = head
            .split(',')
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .map(|p| p & 7);
        level == Some(7) && msg.contains("[drm:")
    }

    fn is_trigger(msg: &str) -> bool {
        let m = msg.to_ascii_lowercase();
        ["busy", "timed out", "underrun", "*error*"]
            .iter()
            .any(|t| m.contains(t))
    }

    /// `allow_new`: a new trace may be started (not too many saved).
    pub fn feed(&mut self, rec: &str, allow_new: bool) -> Trace {
        if !Self::is_debug(rec) {
            return Trace::NotDebug;
        }
        let line = format_kmsg(rec);
        let trigger = Self::is_trigger(&line);
        if self.after_left > 0 {
            // Another event while saving: more is saved after it.
            self.after_left = if trigger {
                TRACE_AFTER
            } else {
                self.after_left - 1
            };
            return Trace::Line(line);
        }
        if trigger && allow_new {
            let mut lines: Vec<String> = self.before.drain(..).collect();
            lines.push(line);
            self.after_left = TRACE_AFTER;
            return Trace::Start(lines);
        }
        if self.before.len() == TRACE_BEFORE {
            self.before.pop_front();
        }
        self.before.push_back(line);
        Trace::Held
    }
}

impl Default for DrmTrace {
    fn default() -> Self {
        Self::new()
    }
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
    let drm_mask =
        std::fs::read_to_string("/proc/cmdline").map_or(DRM_DEBUG, |c| drm_debug_mask(&c));
    let drm_on = drm_mask != 0
        && std::fs::write("/sys/module/drm/parameters/debug", format!("{drm_mask}\n")).is_ok();
    let trace_dir = dir.clone();
    if let (Ok(kmsg), Some(mut out)) = (File::open("/dev/kmsg"), kernel_log) {
        let _ = std::thread::Builder::new()
            .name("devlog-kmsg".into())
            .spawn(move || {
                let mut trace = DrmTrace::new();
                let mut saved = 0u32;
                let mut file: Option<SyncedFile> = None;
                for rec in BufReader::new(kmsg).lines() {
                    match rec {
                        Ok(r) => match trace.feed(&r, saved < TRACE_MAX) {
                            Trace::NotDebug => out.line(&format_kmsg(&r)),
                            Trace::Held => {}
                            Trace::Line(l) => {
                                if let Some(f) = file.as_mut() {
                                    f.line(&l)
                                }
                            }
                            Trace::Start(lines) => {
                                saved += 1;
                                let name = format!("drm-trace-{saved}.log");
                                // Where to look, in the log everyone reads.
                                out.line(&format!(
                                    "devlog: DRM trace saved in {name}: {}",
                                    lines.last().map(String::as_str).unwrap_or("")
                                ));
                                file = SyncedFile::create(&trace_dir.join(name));
                                if let Some(f) = file.as_mut() {
                                    for l in &lines {
                                        f.line(l);
                                    }
                                }
                            }
                        },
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
    if drm_on {
        log::info!(
            "devlog: drm.debug={drm_mask:#x}: DRM debug lines are kept out of kernel.log; around a busy or failed commit they are saved in drm-trace-<n>.log"
        );
    } else if drm_mask != 0 {
        log::warn!("devlog: can't set drm.debug (no /sys/module/drm/parameters/debug)");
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
        assert!(is_dev_cmdline("root=PARTLABEL=rootfs ro matte.dev quiet"));
        assert!(!is_dev_cmdline("root=PARTLABEL=rootfs ro matte.devices=1"));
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
        let root = std::env::temp_dir().join(format!("matte-devlog-{}", std::process::id()));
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

    #[test]
    fn drm_debug_mask_defaults_and_overrides() {
        assert_eq!(drm_debug_mask("root=x ro matte.dev"), 0x10);
        assert_eq!(drm_debug_mask("matte.dev matte.drmdebug=0x1e"), 0x1e);
        assert_eq!(drm_debug_mask("matte.drmdebug=0"), 0);
        assert_eq!(drm_debug_mask("matte.drmdebug=junk"), 0x10);
    }

    fn rec(level: u32, seq: u32, msg: &str) -> String {
        format!("{level},{seq},{}000,-;{msg}", seq + 1)
    }

    #[test]
    fn drm_debug_is_held_and_saved_around_a_trigger() {
        let mut t = DrmTrace::new();
        // Ordinary kernel lines, even from the GPU driver, aren't touched.
        assert_eq!(
            t.feed(
                &rec(6, 1, "i915 0000:00:02.0: [drm] fb0: frame buffer device"),
                true
            ),
            Trace::NotDebug
        );
        assert_eq!(
            t.feed(&rec(7, 2, "some debug line without the marker"), true),
            Trace::NotDebug
        );
        for i in 0..3 {
            assert_eq!(
                t.feed(
                    &rec(
                        7,
                        10 + i,
                        &format!("i915 0000:00:02.0: [drm:drm_mode_atomic_ioctl] commit {i}")
                    ),
                    true
                ),
                Trace::Held
            );
        }
        let busy = rec(7, 20, "i915 0000:00:02.0: [drm:drm_atomic_helper_setup_commit] [PLANE:173:plane 1A] busy with a previous commit");
        let Trace::Start(lines) = t.feed(&busy, true) else {
            panic!("no trace started")
        };
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("commit 0") && lines[3].contains("busy with a previous commit"));
        assert!(lines[3].starts_with("[    0.021000]"), "{}", lines[3]);
        // The next lines belong to it, up to TRACE_AFTER, and then it is over.
        for i in 0..TRACE_AFTER {
            assert!(
                matches!(
                    t.feed(&rec(7, 30 + i as u32, "[drm:x] after"), true),
                    Trace::Line(_)
                ),
                "line {i}"
            );
        }
        assert_eq!(t.feed(&rec(7, 999, "[drm:x] later"), true), Trace::Held);
        // Not too many traces: past the limit a trigger is only held.
        assert_eq!(
            t.feed(&rec(7, 1000, "[drm:x] flip_done timed out"), false),
            Trace::Held
        );
    }

    #[test]
    fn a_second_event_while_saving_extends_the_trace() {
        let mut t = DrmTrace::new();
        assert!(matches!(
            t.feed(&rec(7, 1, "[drm:x] CRTC busy"), true),
            Trace::Start(_)
        ));
        for i in 0..TRACE_AFTER - 10 {
            t.feed(&rec(7, 2 + i as u32, "[drm:x] more"), true);
        }
        // Another one near the end: the count starts again, in the same file.
        assert!(matches!(
            t.feed(
                &rec(7, 9000, "[drm:x] [PLANE:1:p] busy with a previous commit"),
                true
            ),
            Trace::Line(_)
        ));
        for i in 0..TRACE_AFTER {
            assert!(
                matches!(
                    t.feed(&rec(7, 9001 + i as u32, "[drm:x] more"), true),
                    Trace::Line(_)
                ),
                "line {i}"
            );
        }
        assert_eq!(t.feed(&rec(7, 20000, "[drm:x] later"), true), Trace::Held);
    }

    #[test]
    fn the_memory_of_what_came_before_is_bounded() {
        let mut t = DrmTrace::new();
        for i in 0..TRACE_BEFORE as u32 + 100 {
            t.feed(&rec(7, i, &format!("[drm:x] line {i}")), true);
        }
        let Trace::Start(lines) = t.feed(&rec(7, 5000, "[drm:x] underrun"), true) else {
            panic!()
        };
        assert_eq!(lines.len(), TRACE_BEFORE + 1);
        assert!(
            lines[0].contains("line 100"),
            "oldest dropped first: {}",
            lines[0]
        );
    }
}
