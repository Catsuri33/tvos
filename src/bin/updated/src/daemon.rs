//! The service: checks, writes, trial boots and rollbacks (decision 0054).
//!
//! One worker thread does the slow work (registry, partition) at low
//! priority; the varlink server answers from the shared status and wakes
//! it. Every change of status reaches `Monitor` callers at once.

use crate::boot::{BootControl, Reboot};
use crate::config::{Config, Paths};
use crate::slot::Slot;
use crate::state::{self, Persisted, Release as Ready, Trial};
use crate::{fetch, install};
use matte_api::update as api;
use matte_release::Version;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A trial is kept once Home has been on screen this long with the shell
/// not crashing.
pub const TRIAL_SETTLE: Duration = Duration::from_secs(60);
/// A trial that shows no Home in this time goes back.
pub const TRIAL_TIMEOUT: Duration = Duration::from_secs(300);
/// The box has been idle this long: restart into a ready update.
const IDLE_FOR: Duration = Duration::from_secs(300);
/// The first check, after start (the network comes up meanwhile).
const FIRST_CHECK: Duration = Duration::from_secs(90);
/// After a failed check.
const RETRY: Duration = Duration::from_secs(30 * 60);
/// While updates aren't automatic: how often to look whether they are
/// again (the settings file, nothing more).
const AUTOMATIC_AGAIN: Duration = Duration::from_secs(60);
/// The largest kernel layer (a Pi's boot files with their device trees).
const MAX_KERNEL: u64 = 256 << 20;

pub enum Cmd {
    Check,
    Reboot,
}

#[derive(Default)]
pub struct Inner {
    pub p: Persisted,
    pub state: api::State,
    pub progress: Option<i64>,
    pub reason: Option<String>,
    pub available: Option<Version>,
    /// Bumped at every change, for `Monitor`.
    pub generation: u64,
}

pub struct Shared {
    pub inner: Mutex<Inner>,
    pub changed: Condvar,
    pub full_speed: AtomicBool,
    pub stop: AtomicBool,
    /// From cecd: 0 unknown, 1 the TV is on, 2 it is in standby.
    pub tv: AtomicU8,
}

pub type SlotDevice = Box<dyn Fn(Slot) -> Result<std::path::PathBuf, String> + Send>;
pub type Opener = Box<dyn Fn(&str) -> Result<Box<dyn matte_oci::Source>, String> + Send>;

pub struct Daemon {
    pub paths: Paths,
    pub cfg: Config,
    pub boot: Option<Box<dyn BootControl>>,
    /// Why this box can't update itself, when it can't.
    pub unsupported: Option<String>,
    pub shared: Arc<Shared>,
    /// The squashfs partition of a slot (tests: a file).
    pub slot_device: SlotDevice,
    /// Opens the release repository at a tag.
    pub open: Opener,
    /// Asks init to restart the box.
    pub restart: Box<dyn Fn(Reboot) + Send>,
    pub keys: Result<Vec<matte_app_trust::PublicKey>, String>,
    /// This boot's id (`/proc/sys/kernel/random/boot_id`).
    pub boot_id: String,
}

impl Shared {
    pub fn new(p: Persisted) -> Arc<Shared> {
        Arc::new(Shared {
            inner: Mutex::new(Inner {
                p,
                ..Default::default()
            }),
            changed: Condvar::new(),
            full_speed: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            tv: AtomicU8::new(0),
        })
    }

    /// Change the status, and tell whoever follows it.
    pub fn update(&self, f: impl FnOnce(&mut Inner)) {
        let mut i = self.inner.lock().unwrap();
        f(&mut i);
        i.generation += 1;
        self.changed.notify_all();
    }
}

impl Daemon {
    fn current(&self) -> Option<Slot> {
        self.boot.as_ref().map(|b| b.current())
    }

    #[cfg(test)]
    pub fn status(&self) -> api::Status {
        status_of(&self.shared, &self.cfg, self.current())
    }

    fn save(&self) {
        let p = self.shared.inner.lock().unwrap().p.clone();
        if let Err(e) = p.save(&self.paths.state) {
            log::error!("{}: {e}", self.paths.state.display());
        }
    }

    fn fail(&self, reason: String) {
        log::warn!("update: {reason}");
        self.shared.update(|i| {
            i.state = api::State::Failed;
            i.reason = Some(reason);
            i.progress = None;
        });
    }

    /// At start, before anything else: the outcome of the last trial.
    /// Returns whether this boot is a trial to watch.
    pub fn startup(&mut self) -> bool {
        let Some(boot) = self.boot.as_mut() else {
            return false;
        };
        boot.startup();
        let current = boot.current();
        let this_boot = self.boot_id.clone();
        let mut trial = false;
        let mut rolled_back = None;
        {
            let mut i = self.shared.inner.lock().unwrap();
            if let Some(t) = i.p.trial.clone() {
                if t.boot_id == this_boot {
                    // The reboot asked for didn't happen (yet).
                    i.p.trial = None;
                } else if t.slot == current {
                    log::warn!(
                        "trying {} on slot {current}: kept once Home has been shown",
                        t.version
                    );
                    trial = true;
                    i.state = api::State::Trial;
                    i.available = Some(t.version.clone());
                } else {
                    // Asked to start the other system, came back here: it
                    // didn't start (or never reached Home).
                    log::warn!("update {} didn't start; back on {}", t.version, t.from);
                    if !i.p.failed.contains(&t.version) {
                        i.p.failed.push(t.version.clone());
                    }
                    i.p.rolled_back = Some(t.version.clone());
                    i.p.trial = None;
                    i.p.ready = None;
                    rolled_back = Some(t);
                }
            }
            if i.p.ready.as_ref().is_some_and(|r| r.slot != current.other()) {
                i.p.ready = None;
            }
            if let Some(v) = i.p.ready.as_ref().map(|r| r.version.clone()) {
                i.state = api::State::Ready;
                i.available = Some(v);
            }
        }
        self.save();
        if let Some(t) = rolled_back {
            notify(&format!(
                "Update {} didn't start: Matte went back to {}.",
                t.version, t.from
            ));
        }
        trial
    }

    /// In a trial: keep it once Home has been shown and the shell has
    /// stayed up for a minute; otherwise restart, which goes back.
    pub fn watch_trial(&mut self, home_shown: impl Fn(Duration) -> bool, shell_restarts: impl Fn() -> Option<u32>, settle: Duration) {
        let Some(current) = self.current() else {
            return;
        };
        let rolls_back = self.boot.as_ref().is_some_and(|b| b.rolls_back());
        let back = |d: &Daemon, why: &str| {
            log::error!("trial of slot {current}: {why}");
            if rolls_back {
                log::error!("restarting: the previous system starts again");
                (d.restart)(Reboot::Plain);
            }
        };
        if !home_shown(TRIAL_TIMEOUT) {
            return back(self, "Home was never shown");
        }
        let before = shell_restarts();
        std::thread::sleep(settle);
        let after = shell_restarts();
        if let (Some(b), Some(a)) = (before, after) {
            if a > b + 1 {
                return back(self, &format!("the shell restarted {} times", a - b));
            }
        }
        let r = self.boot.as_mut().map(|b| b.mark_good(current));
        if let Some(Err(e)) = r {
            return self.fail(format!("can't keep the new system: {e}"));
        }
        log::info!("slot {current} ({}) is the system now", self.cfg.version);
        self.shared.update(|i| {
            i.p.trial = None;
            i.p.ready = None;
            i.state = api::State::Idle;
            i.available = None;
        });
        self.save();
    }

    /// Look for an update and, if there is one, write it.
    pub fn check(&mut self) -> Result<(), String> {
        if let Some(why) = &self.unsupported {
            self.fail(why.clone());
            return Ok(());
        }
        let current = self.current().ok_or("no boot control")?;
        let keys = self.keys.clone().inspect_err(|e| self.fail(e.clone()))?;
        let (channel, failed) = {
            let i = self.shared.inner.lock().unwrap();
            if i.state == api::State::Trial {
                return Ok(());
            }
            (i.p.channel, i.p.failed.clone())
        };
        let before = self.shared.inner.lock().unwrap().state;
        self.shared.update(|i| {
            i.state = api::State::Checking;
            i.reason = None;
        });
        let reference = self.cfg.file.reference.clone();
        let picked = (self.open)(&reference)
            .and_then(|mut s| fetch::pick(s.as_mut(), channel, &self.cfg.version, &failed));
        let picked = match picked {
            Ok(v) => v,
            Err(e) => {
                self.shared.update(|i| {
                    i.state = if before == api::State::Ready {
                        api::State::Ready
                    } else {
                        api::State::Failed
                    };
                    i.reason = Some(format!("can't reach the update server: {e}"));
                });
                return Err(e);
            }
        };
        self.shared.update(|i| i.p.checked_at = Some(state::now()));
        self.save();
        let Some(version) = picked else {
            self.shared.update(|i| {
                i.state = if i.p.ready.is_some() {
                    api::State::Ready
                } else {
                    api::State::Idle
                };
            });
            return Ok(());
        };
        let target = current.other();
        let ready = self.shared.inner.lock().unwrap().p.ready.clone();
        if ready.as_ref().is_some_and(|r| r.version == version && r.slot == target) {
            self.shared.update(|i| i.state = api::State::Ready);
            return Ok(());
        }
        log::info!("update {} → {version} ({channel:?})", self.cfg.version);
        let boot = self.boot.as_ref().unwrap();
        let mut src = (self.open)(&format!("{reference}:{version}"))?;
        let release = match fetch::release(
            src.as_mut(),
            &version,
            &self.cfg.board,
            boot.kernel_media_type(),
            &keys,
        ) {
            Ok(r) => r,
            Err(e) => {
                self.fail(format!("{version}: {e}"));
                return Ok(());
            }
        };
        log::info!(
            "{version}: signed by {}, root {} MiB",
            release.key_id,
            release.rootfs.size >> 20
        );
        self.shared.update(|i| {
            i.state = api::State::Downloading;
            i.progress = Some(0);
            i.available = Some(version.clone());
            i.p.ready = None;
            i.p.rolled_back = None;
        });
        self.save();
        let dev = match (self.slot_device)(target) {
            Ok(d) => d,
            Err(e) => {
                self.fail(e);
                return Ok(());
            }
        };
        let shared = self.shared.clone();
        let total = release.rootfs.size.max(1);
        let progress = |at: u64| {
            let p = (at * 900 / total) as i64;
            let changed = shared.inner.lock().unwrap().progress != Some(p);
            if changed {
                shared.update(|i| i.progress = Some(p));
            }
        };
        let written = {
            let mut throttle = Throttle::new(&self.paths, &self.cfg.board, &self.shared);
            let mut pace = install::pacer(&self.shared.stop, |n| throttle.pace(n));
            install::write_rootfs(src.as_mut(), &release.rootfs, &dev, &mut pace, &progress)
        };
        if let Err(e) = written {
            self.fail(format!("{version}: {e}"));
            return Ok(());
        }
        self.shared.update(|i| i.progress = Some(950));
        let kernel = match src.blob(&release.kernel.digest, release.kernel.size, MAX_KERNEL) {
            Ok(k) => k,
            Err(e) => {
                let _ = install::invalidate(&dev);
                self.fail(format!("{version}: kernel: {e}"));
                return Ok(());
            }
        };
        if let Err(e) = self.boot.as_mut().unwrap().install_kernel(target, &kernel) {
            let _ = install::invalidate(&dev);
            self.fail(format!("{version}: kernel: {e}"));
            return Ok(());
        }
        log::info!("{version} is ready in slot {target}");
        self.shared.update(|i| {
            i.p.ready = Some(Ready {
                version: version.clone(),
                slot: target,
            });
            i.state = api::State::Ready;
            i.progress = None;
        });
        self.save();
        Ok(())
    }

    /// Restart into the ready update: its trial boot is armed, recorded,
    /// and the box restarted.
    pub fn reboot_into_update(&mut self) -> Result<(), String> {
        let current = self.current().ok_or("no boot control")?;
        let ready = self
            .shared
            .inner
            .lock()
            .unwrap()
            .p
            .ready
            .clone()
            .ok_or("no update is ready")?;
        if ready.slot != current.other() {
            return Err("the update is in the running system's slot".into());
        }
        let boot = self.boot.as_mut().unwrap();
        boot.try_next_boot(ready.slot)?;
        let how = boot.reboot();
        self.shared.update(|i| {
            i.p.trial = Some(Trial {
                version: ready.version.clone(),
                slot: ready.slot,
                from: self.cfg.version.clone(),
                boot_id: self.boot_id.clone(),
            });
        });
        self.save();
        log::warn!("restarting into {} (slot {})", ready.version, ready.slot);
        (self.restart)(how);
        Ok(())
    }

    /// Whether nobody is watching: the box asleep, or the TV in standby,
    /// and nothing playing.
    fn idle(&self) -> bool {
        let playing = self.paths.run.join("playing").exists();
        let asleep = self.paths.run.join("asleep").exists();
        let tv_off = self.shared.tv.load(Ordering::Relaxed) == 2;
        !playing && (asleep || tv_off)
    }

    /// The worker: checks on a timer and when asked, restarts into a ready
    /// update once the box has been idle a while. The timer and the
    /// restart only while updates are automatic; asked, always.
    pub fn run(mut self, rx: mpsc::Receiver<Cmd>) {
        low_priority();
        let mut settings = matte_settings::Reader::at(self.paths.settings.clone());
        let every = Duration::from_secs(self.cfg.file.check_hours.max(1) * 3600);
        let mut next_check = Instant::now() + FIRST_CHECK;
        let mut idle_since: Option<Instant> = None;
        // Tests (tools/efi-boot-test.py --trial): a ready update and this
        // file restart into it at once, as "Restart to update" would.
        let now = self.paths.state.join("restart-now");
        if now.exists() {
            let _ = std::fs::remove_file(&now);
            if self.shared.inner.lock().unwrap().state == api::State::Ready {
                if let Err(e) = self.reboot_into_update() {
                    self.fail(e);
                }
            }
        }
        loop {
            let ready = self.shared.inner.lock().unwrap().state == api::State::Ready;
            let wait = next_check
                .saturating_duration_since(Instant::now())
                .min(if ready { Duration::from_secs(30) } else { Duration::MAX });
            let cmd = match rx.recv_timeout(wait) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            match cmd {
                Some(Cmd::Check) => {
                    let ok = self.check().is_ok();
                    next_check = Instant::now() + if ok { jitter(every) } else { RETRY };
                    self.shared.full_speed.store(false, Ordering::Relaxed);
                }
                Some(Cmd::Reboot) => {
                    if let Err(e) = self.reboot_into_update() {
                        self.fail(e);
                    }
                }
                None if Instant::now() >= next_check => {
                    next_check = if automatic(&mut settings) {
                        let ok = self.check().is_ok();
                        Instant::now() + if ok { jitter(every) } else { RETRY }
                    } else {
                        Instant::now() + AUTOMATIC_AGAIN
                    };
                }
                None => {}
            }
            if self.shared.inner.lock().unwrap().state == api::State::Ready
                && self.idle()
                && automatic(&mut settings)
            {
                let since = *idle_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= IDLE_FOR {
                    log::info!("the box is idle: restarting into the update");
                    if let Err(e) = self.reboot_into_update() {
                        self.fail(e);
                    }
                    idle_since = None;
                }
            } else {
                idle_since = None;
            }
        }
    }
}

/// Whether the box updates on its own: the viewer's setting, once the
/// first setup is done (it asks; nothing is downloaded before).
pub fn automatic(settings: &mut matte_settings::Reader) -> bool {
    let s = settings.get();
    s.automatic_updates && s.setup_done()
}

pub fn status_of(shared: &Shared, cfg: &Config, slot: Option<Slot>) -> api::Status {
    let i = shared.inner.lock().unwrap();
    api::Status {
        slot: slot.map(|s| s.letter().to_string()).unwrap_or_default(),
        version: cfg.version.to_string(),
        board: cfg.board.clone(),
        channel: match i.p.channel {
            matte_release::Channel::Stable => api::Channel::Stable,
            matte_release::Channel::Beta => api::Channel::Beta,
            matte_release::Channel::Nightly => api::Channel::Nightly,
        },
        state: i.state,
        progress: i.progress,
        reason: i.reason.clone(),
        available: i.available.as_ref().map(|v| v.to_string()),
        checked_at: i.p.checked_at,
        rolled_back: i.p.rolled_back.as_ref().map(|v| v.to_string()),
    }
}

/// The API's channel as the release crate's.
pub fn channel_of(c: api::Channel) -> matte_release::Channel {
    match c {
        api::Channel::Stable => matte_release::Channel::Stable,
        api::Channel::Beta => matte_release::Channel::Beta,
        api::Channel::Nightly => matte_release::Channel::Nightly,
    }
}

/// `d` give or take a tenth, so boxes don't all ask at once.
fn jitter(d: Duration) -> Duration {
    let mut r = [0u8; 2];
    let _ = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut r));
    let x = u16::from_le_bytes(r) as f64 / u16::MAX as f64; // 0..1
    d.mul_f64(0.9 + 0.2 * x)
}

/// The worker's thread at the lowest priority: nice 19, idle I/O class,
/// and the whole service in a cgroup with the smallest CPU and I/O
/// weights (best effort: each step is skipped if the kernel says no).
fn low_priority() {
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // IOPRIO_WHO_PROCESS = 1, IOPRIO_CLASS_IDLE = 3 << 13.
        libc::syscall(libc::SYS_ioprio_set, 1, tid, 3 << 13);
    }
    let cg = std::path::Path::new("/sys/fs/cgroup/matte/update");
    if std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").exists()
        && std::fs::create_dir_all(cg).is_ok()
    {
        let _ = std::fs::write("/sys/fs/cgroup/cgroup.subtree_control", "+cpu +io");
        let _ = std::fs::write("/sys/fs/cgroup/matte/cgroup.subtree_control", "+cpu +io");
        let _ = std::fs::write(cg.join("cpu.weight"), "1");
        let _ = std::fs::write(cg.join("io.weight"), "default 1");
        if let Err(e) = std::fs::write(cg.join("cgroup.procs"), std::process::id().to_string()) {
            log::debug!("cgroup: {e}");
        }
    }
}

/// Slower while something plays (the Pi 3 most), unless the viewer asked
/// for it now.
struct Throttle<'a> {
    playing: std::path::PathBuf,
    shared: &'a Shared,
    rate: u64,
    looked: Option<Instant>,
    is_playing: bool,
}

impl<'a> Throttle<'a> {
    fn new(paths: &Paths, board: &str, shared: &'a Shared) -> Self {
        Throttle {
            playing: paths.run.join("playing"),
            shared,
            rate: if board == "rpi3" { 1 << 20 } else { 4 << 20 },
            looked: None,
            is_playing: false,
        }
    }

    fn pace(&mut self, n: usize) {
        if self.shared.full_speed.load(Ordering::Relaxed) {
            return;
        }
        if self.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.is_playing = self.playing.exists();
            self.looked = Some(Instant::now());
        }
        if self.is_playing {
            std::thread::sleep(Duration::from_secs_f64(n as f64 / self.rate as f64));
        }
    }
}

/// A toast in the shell (kept in Quick settings' notifications).
pub fn notify(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        match matte_ipc::Connection::connect_wait("shell", Some(Duration::from_secs(120))) {
            Ok(mut c) => {
                let _ = c.send(&matte_ipc::ShellMessage::Toast { text });
            }
            Err(e) => log::warn!("shell: {e}; not told: {text}"),
        }
    });
}

/// The shell's restarts, from init.
pub fn shell_restarts() -> Option<u32> {
    let mut c = matte_ipc::Connection::connect("init").ok()?;
    c.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    match c.call::<_, matte_ipc::InitResponse>(&matte_ipc::InitRequest::Status).ok()? {
        matte_ipc::InitResponse::Services { services } => services
            .into_iter()
            .find(|s| s.name == "shell")
            .map(|s| s.restarts),
        _ => None,
    }
}

/// Ask init to restart the box.
pub fn restart(how: Reboot) {
    let req = match how {
        Reboot::Plain => matte_ipc::InitRequest::Reboot,
        Reboot::Tryboot => matte_ipc::InitRequest::RebootTryboot,
    };
    match matte_ipc::Connection::connect("init") {
        Ok(mut c) => {
            let _ = c.set_read_timeout(Some(Duration::from_secs(3)));
            if let Err(e) = c.call::<_, matte_ipc::InitResponse>(&req) {
                log::error!("init: {e}");
            }
        }
        Err(e) => log::error!("init: {e}"),
    }
}

/// Follow cecd for whether the TV is on.
pub fn follow_tv(shared: Arc<Shared>) {
    std::thread::Builder::new()
        .name("cecd".into())
        .spawn(move || loop {
            if let Ok(mut c) = matte_ipc::Connection::connect_wait("cecd", None) {
                if c.send(&matte_ipc::CecRequest::Subscribe).is_ok() {
                    while let Ok(Some(r)) = c.recv::<matte_ipc::CecResponse>() {
                        if let matte_ipc::CecResponse::Status(s) = r {
                            let v = match s.tv_power_on {
                                None => 0,
                                Some(true) => 1,
                                Some(false) => 2,
                            };
                            shared.tv.store(v, Ordering::Relaxed);
                        }
                    }
                }
                shared.tv.store(0, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_secs(5));
        })
        .ok();
}
