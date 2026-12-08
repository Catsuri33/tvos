//! tvos-init: PID 1.
//!
//! Does exactly this, in this order:
//! 1. mounts the API filesystems and the data partition listed in the config,
//! 2. sets the hostname,
//! 3. starts the services listed in /etc/tvos/services.toml in file order,
//!    the shell first, so the UI is on screen before anything else,
//! 4. supervises them: restarts with backoff, captures their logs,
//! 5. answers requests on init.sock (status, restart, poweroff, reboot),
//! 6. shuts down cleanly: TERM in reverse order, KILL stragglers, sync,
//!    remount read-only, then power off or reboot.
//!
//! Not running as PID 1 (development), it only supervises; poweroff/reboot
//! make it exit.

mod console;
mod devlog;

use console::Console;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tvos_ipc::*;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    hostname: Option<String>,
    #[serde(default)]
    mount: Vec<MountSpec>,
    /// Directories to create after mounting (runtime dirs on /run, state
    /// dirs on /data).
    #[serde(default)]
    dir: Vec<DirSpec>,
    #[serde(default)]
    service: Vec<ServiceSpec>,
}

/// Extra services from `services.d/*.toml` next to the main file (a board
/// adds its own without copying the whole list). Appended in file order.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtraConfig {
    #[serde(default)]
    dir: Vec<DirSpec>,
    #[serde(default)]
    service: Vec<ServiceSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirSpec {
    path: String,
    /// Octal, e.g. "0700". Default 0755.
    #[serde(default)]
    mode: Option<String>,
}

fn load_config(path: &str) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut cfg: Config = toml::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let dir = Path::new(path)
        .parent()
        .unwrap_or(Path::new("/"))
        .join("services.d");
    let mut extra: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect()
        })
        .unwrap_or_default();
    extra.sort();
    for p in extra {
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let x: ExtraConfig = toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        cfg.dir.extend(x.dir);
        cfg.service.extend(x.service);
    }
    Ok(cfg)
}

fn make_dirs(dirs: &[DirSpec]) {
    use std::os::unix::fs::PermissionsExt;
    for d in dirs {
        let mode = d
            .mode
            .as_deref()
            .and_then(|m| u32::from_str_radix(m, 8).ok())
            .unwrap_or(0o755);
        match std::fs::create_dir_all(&d.path) {
            Ok(()) => {
                let _ = std::fs::set_permissions(&d.path, std::fs::Permissions::from_mode(mode));
            }
            Err(e) => log::error!("mkdir {}: {e}", d.path),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MountSpec {
    source: String,
    target: String,
    fstype: String,
    #[serde(default)]
    options: String,
    /// Mount a tmpfs instead if this fails (keeps the UI usable).
    #[serde(default)]
    fallback_tmpfs: bool,
    /// ext4 features the filesystem must have (`verity`, `quota`,
    /// `project`): added with tune2fs before it is mounted, when it lacks
    /// them (a data partition made before sandboxed apps, decision 0038).
    #[serde(default)]
    ext4_features: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceSpec {
    name: String,
    exec: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    /// Wait for this socket (under the run dir) before starting the next service.
    #[serde(default)]
    ready_socket: Option<String>,
    /// Or for this absolute path to exist (e.g. a D-Bus socket).
    #[serde(default)]
    ready_path: Option<String>,
    /// Start only once the services before it are ready (their
    /// `ready_socket`/`ready_path`), the default. `false`: start right
    /// after the previous one, for a service that needs none of them.
    #[serde(default = "yes")]
    after_ready: bool,
}

fn yes() -> bool {
    true
}

struct Service {
    spec: ServiceSpec,
    pid: Option<u32>,
    restarts: u32,
    recent_failures: Vec<Instant>,
    restart_at: Option<Instant>,
    stopping: bool,
    /// A restart asked it to stop: killed if it hasn't by then.
    kill_at: Option<Instant>,
}

enum Control {
    Restart(String),
    Poweroff,
    Reboot,
}

fn is_pid1() -> bool {
    std::process::id() == 1
}

fn mount(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: &str,
) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(target);
    let c = |s: &str| {
        std::ffi::CString::new(s)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
    };
    let (s, t, f, d) = (c(source)?, c(target)?, c(fstype)?, c(data)?);
    let r = unsafe {
        libc::mount(
            s.as_ptr(),
            t.as_ptr(),
            f.as_ptr(),
            flags,
            d.as_ptr() as *const _,
        )
    };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EBUSY) {
            return Ok(()); // already mounted (e.g. devtmpfs by the kernel)
        }
        return Err(e);
    }
    Ok(())
}

/// Disk of a block device: its parent for a partition, itself otherwise.
fn disk_of(name: &str) -> Option<String> {
    let dir = std::fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()?;
    if dir.join("partition").exists() {
        Some(dir.parent()?.file_name()?.to_string_lossy().into_owned())
    } else {
        Some(name.to_string())
    }
}

/// The disk the root filesystem is a partition of, or `None` when root is a
/// whole disk (QEMU's virtio root) and its data disk is a separate one.
fn root_disk() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata("/").ok()?.dev();
    let (ma, mi) = (libc::major(dev), libc::minor(dev));
    let dir = std::fs::canonicalize(format!("/sys/dev/block/{ma}:{mi}")).ok()?;
    if !dir.join("partition").exists() {
        return None;
    }
    Some(dir.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// May a filesystem on `disk` be mounted by label? Only from the disk the
/// system booted from: booting from a USB stick on a PC must never mount
/// (and write to) a partition of the PC's own disk that happens to share
/// the label.
fn label_allowed(disk: Option<&str>, root_disk: Option<&str>) -> bool {
    match root_disk {
        Some(root) => disk == Some(root),
        None => true,
    }
}

/// An ext4 feature's bit in the superblock's `s_feature_ro_compat`
/// (fs/ext4/ext4.h), and the inode size it needs.
fn ro_compat_bit(feature: &str) -> Option<(u32, u16)> {
    match feature {
        "quota" => Some((0x0100, 0)),
        // Project ids live in the inode's extra space.
        "project" => Some((0x2000, 256)),
        "verity" => Some((0x8000, 0)),
        _ => None,
    }
}

/// The features of `wanted` that the ext4 superblock `sb` (its first 1024
/// bytes) lacks and can take; the ones it can't, with why.
fn missing_features(sb: &[u8], wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let ro_compat = u32::from_le_bytes([sb[0x64], sb[0x65], sb[0x66], sb[0x67]]);
    let inode_size = u16::from_le_bytes([sb[0x58], sb[0x59]]);
    let (mut add, mut cannot) = (Vec::new(), Vec::new());
    for f in wanted {
        match ro_compat_bit(f) {
            None => cannot.push(format!("{f}: not a feature init knows")),
            Some((bit, _)) if ro_compat & bit != 0 => {}
            Some((_, need)) if inode_size < need => cannot.push(format!(
                "{f}: needs {need}-byte inodes, this filesystem has {inode_size}"
            )),
            Some(_) => add.push(f.clone()),
        }
    }
    (add, cannot)
}

/// Give the unmounted ext4 filesystem on `dev` the features it lacks.
/// Failing leaves it as it was: it is mounted anyway, and what needs the
/// features says so (appd refuses installs without fs-verity).
fn add_ext4_features(dev: &str, wanted: &[String]) {
    use std::io::{Read, Seek, SeekFrom};
    let mut sb = [0u8; 1024];
    let read = std::fs::File::open(dev).and_then(|mut f| {
        f.seek(SeekFrom::Start(1024))?;
        f.read_exact(&mut sb)
    });
    if let Err(e) = read {
        return log::error!("{dev}: can't read its superblock: {e}");
    }
    if u16::from_le_bytes([sb[0x38], sb[0x39]]) != 0xEF53 {
        return;
    }
    let (add, cannot) = missing_features(&sb, wanted);
    for c in cannot {
        log::warn!("{dev}: {c}");
    }
    if add.is_empty() {
        return;
    }
    log::info!("{dev}: adding ext4 features {}", add.join(","));
    match Command::new("/sbin/tune2fs")
        .args(["-O", &add.join(","), dev])
        .output()
    {
        Ok(o) if o.status.success() => log::info!("{dev}: now has {}", add.join(",")),
        Ok(o) => log::error!(
            "{dev}: tune2fs -O {} failed: {}",
            add.join(","),
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => log::error!("{dev}: no tune2fs ({e})"),
    }
}

/// Find the block device whose ext4 filesystem has this label. No udev, so
/// no /dev/disk/by-label: read each superblock ourselves.
fn find_by_label(label: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let root = root_disk();
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/block")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| label_allowed(disk_of(n).as_deref(), root.as_deref()))
        .collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let dev = format!("/dev/{name}");
        let mut f = std::fs::File::open(&dev).ok()?;
        let mut sb = [0u8; 136];
        f.seek(SeekFrom::Start(1024)).ok()?;
        f.read_exact(&mut sb).ok()?;
        let magic = u16::from_le_bytes([sb[0x38], sb[0x39]]);
        let name_bytes = &sb[0x78..0x88];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(16);
        (magic == 0xEF53 && &name_bytes[..end] == label.as_bytes()).then_some(dev)
    })
}

fn early_mounts(cfg: &Config) {
    let nosuid = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    for (src, tgt, fs, flags, data) in [
        ("proc", "/proc", "proc", nosuid, ""),
        ("sysfs", "/sys", "sysfs", nosuid, ""),
        ("devtmpfs", "/dev", "devtmpfs", libc::MS_NOSUID, "mode=0755"),
        (
            "tmpfs",
            "/run",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            "mode=0755,size=32m",
        ),
        (
            "tmpfs",
            "/tmp",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            "mode=1777,size=64m",
        ),
    ] {
        if let Err(e) = mount(src, tgt, fs, flags, data) {
            log::error!("mount {tgt}: {e}");
        }
    }
    for m in &cfg.mount {
        let mut flags = libc::MS_NOATIME | libc::MS_NOSUID | libc::MS_NODEV;
        let mut data = Vec::new();
        let mut bind = false;
        for o in m.options.split(',').filter(|o| !o.is_empty()) {
            match o {
                "ro" => flags |= libc::MS_RDONLY,
                "noexec" => flags |= libc::MS_NOEXEC,
                "bind" => bind = true,
                other => data.push(other),
            }
        }
        if bind {
            // A folder of a mount made above, mounted again with flags of
            // its own (a bind mount takes the source's, then is remounted
            // with these): /data/apps runs the installed apps' programs,
            // the rest of /data stays noexec.
            let r = std::fs::create_dir_all(&m.source)
                .and_then(|()| mount(&m.source, &m.target, "", libc::MS_BIND, ""))
                .and_then(|()| {
                    mount(
                        "",
                        &m.target,
                        "",
                        libc::MS_REMOUNT | libc::MS_BIND | flags,
                        "",
                    )
                });
            match r {
                Ok(()) => log::info!("bound {} on {}", m.source, m.target),
                Err(e) => log::error!("bind {} on {}: {e}", m.source, m.target),
            }
            continue;
        }
        let source = match m.source.strip_prefix("LABEL=") {
            Some(label) => find_by_label(label).unwrap_or_else(|| {
                log::error!("no filesystem labelled {label}");
                m.source.clone()
            }),
            None => m.source.clone(),
        };
        if !m.ext4_features.is_empty() && source.starts_with("/dev/") {
            add_ext4_features(&source, &m.ext4_features);
        }
        match mount(&source, &m.target, &m.fstype, flags, &data.join(",")) {
            Ok(()) => log::info!("mounted {source} on {}", m.target),
            Err(e) if m.fallback_tmpfs => {
                log::error!(
                    "mount {} on {}: {e}; using tmpfs, changes will not persist",
                    m.source,
                    m.target
                );
                let _ = mount(
                    "tmpfs",
                    &m.target,
                    "tmpfs",
                    libc::MS_NOSUID | libc::MS_NODEV,
                    "size=16m",
                );
            }
            Err(e) => log::error!("mount {} on {}: {e}", m.source, m.target),
        }
    }
    let _ = std::fs::create_dir_all("/run/tvos");
    let _ = std::fs::create_dir_all("/run/log");
}

fn set_hostname(name: &str) {
    let r = unsafe { libc::sethostname(name.as_ptr() as *const _, name.len()) };
    if r != 0 {
        log::warn!("sethostname: {}", std::io::Error::last_os_error());
    }
}

/// A service's log file grows to this, then moves to `<name>.log.1` (one
/// older generation kept): /run is a small tmpfs that also holds the
/// sockets, and a chatty service must not fill it.
const LOG_MAX_BYTES: u64 = 1 << 20;

/// Longest line kept whole; a longer one is cut into pieces.
const MAX_LINE: u64 = 8192;

/// Copy a child's output (stdout and stderr: one pipe) to its log file and
/// the console. One thread per service owns the file, so rotation can't
/// leave another writer behind in the renamed file. Fails only if no
/// thread can be made.
fn pump(name: String, pipe: File, log_dir: PathBuf, console: Arc<Console>) -> std::io::Result<()> {
    let thread = format!("log-{name}");
    std::thread::Builder::new().name(thread).spawn(move || {
        // On a development build this directory is on the data partition;
        // devlog's syncer thread makes it durable.
        let path = log_dir.join(format!("{name}.log"));
        let mut file = devlog::SyncedFile::create(&path);
        let mut size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut reader = std::io::BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            // Bytes, not `lines()`: output that isn't UTF-8 must not stop
            // the pump (the pipe would fill and block the service).
            match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            let line = String::from_utf8_lossy(&buf);
            console.line(&line);
            if size >= LOG_MAX_BYTES {
                let _ = std::fs::rename(&path, path.with_extension("log.1"));
                file = devlog::SyncedFile::create(&path);
                size = 0;
            }
            if let Some(f) = &mut file {
                f.line(&line);
                size += line.len() as u64 + 1;
            }
        }
    })?;
    Ok(())
}

/// A pipe for a child's stdout and stderr, both ends close-on-exec (the
/// child gets its end as fd 1 and 2, where close-on-exec is cleared).
fn log_pipe() -> std::io::Result<(File, OwnedFd)> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { (File::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// The child's stdout and stderr: one pipe, read by a pump thread. Without
/// a pipe or a thread, /dev/null (the service still runs, unlogged).
fn log_output(name: &str, log_dir: &Path, console: &Arc<Console>) -> (Stdio, Stdio) {
    let made = log_pipe().and_then(|(r, w)| {
        let w2 = w.try_clone()?;
        pump(name.to_string(), r, log_dir.into(), console.clone())?;
        Ok((Stdio::from(w), Stdio::from(w2)))
    });
    made.unwrap_or_else(|e| {
        log::error!("{name}: no log pipe ({e}); its output is lost");
        (Stdio::null(), Stdio::null())
    })
}

/// Sent to ourselves by the control thread so the main loop picks up a
/// request at once instead of at its next timeout.
fn wake_signal() -> libc::c_int {
    libc::SIGRTMIN()
}

fn signal_mask() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [
            libc::SIGCHLD,
            libc::SIGTERM,
            libc::SIGINT,
            libc::SIGUSR1,
            libc::SIGUSR2,
            libc::SIGPWR,
            wake_signal(),
        ] {
            libc::sigaddset(&mut set, s);
        }
        set
    }
}

fn spawn(svc: &mut Service, log_dir: &Path, console: &Arc<Console>) {
    let s = &svc.spec;
    let (stdout, stderr) = log_output(&s.name, log_dir, console);
    let mut cmd = Command::new(&s.exec[0]);
    cmd.args(&s.exec[1..])
        // Where logs go (on a development build, this boot's directory on
        // the data partition): appd puts the apps' logs there too.
        .env("TVOS_LOG_DIR", log_dir)
        .envs(&s.env)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    unsafe {
        cmd.pre_exec(|| {
            // Children start with a clean signal mask and their own session.
            let empty: libc::sigset_t = std::mem::zeroed();
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(child) => {
            let pid = child.id();
            log::info!("started {} (pid {pid})", s.name);
            svc.pid = Some(pid);
            std::mem::forget(child); // reaped by waitpid(-1) below
        }
        Err(e) => {
            log::error!("cannot start {}: {e}", s.name);
            schedule_restart(svc);
        }
    }
}

fn schedule_restart(svc: &mut Service) {
    let now = Instant::now();
    svc.recent_failures
        .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    svc.recent_failures.push(now);
    // 100 ms, doubling, capped at 10 s.
    let n = svc.recent_failures.len() as u32;
    let delay = Duration::from_millis(100 * 2u64.pow(n.min(8).saturating_sub(1)))
        .min(Duration::from_secs(10));
    svc.restart_at = Some(now + delay);
    log::warn!(
        "{} will restart in {:?} ({} failures in the last minute)",
        svc.spec.name,
        delay,
        n
    );
}

/// What a service's readiness is, if it has one.
fn ready_target(spec: &ServiceSpec) -> Option<(PathBuf, bool)> {
    match (&spec.ready_socket, &spec.ready_path) {
        (Some(sock), _) => Some((socket_path(sock), true)),
        (None, Some(p)) => Some((PathBuf::from(p), false)),
        (None, None) => None,
    }
}

/// Has this child exited? Leaves it to be reaped by the main loop
/// (`WNOWAIT`), which then restarts it as usual.
fn has_exited(pid: u32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    // ECHILD (not ours, already reaped) counts as gone too.
    r != 0 || unsafe { info.si_pid() } != 0
}

/// inotify on one directory: wakes the ready wait when something appears
/// in it, instead of polling.
struct DirWatch(OwnedFd);

impl DirWatch {
    fn new(dir: &Path) -> Option<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
        let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_ATTRIB;
        (unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), mask) } >= 0)
            .then_some(Self(fd))
    }

    /// Wait up to `timeout` for an event, then forget the events read.
    fn wait(&self, timeout: Duration) {
        let mut pfd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe { libc::poll(&mut pfd, 1, timeout.as_millis().max(1) as libc::c_int) };
        let mut buf = [0u8; 4096];
        while unsafe { libc::read(self.0.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) } > 0 {
        }
    }
}

/// How a ready wait ended.
#[derive(Debug, PartialEq)]
enum Readiness {
    Ready,
    Exited,
    TimedOut,
}

/// Wait until `target` is there (a socket: accepts a connection), for at
/// most `timeout`, and no longer than `alive` says the service runs: a
/// service that died won't become ready (it is restarted with backoff by
/// the main loop, which reaps it).
fn wait_ready(
    target: &Path,
    socket: bool,
    timeout: Duration,
    alive: impl Fn() -> bool,
) -> Readiness {
    let ready = || {
        if socket {
            std::os::unix::net::UnixStream::connect(target).is_ok()
        } else {
            target.exists()
        }
    };
    let watch = target.parent().and_then(DirWatch::new);
    let start = Instant::now();
    loop {
        if ready() {
            return Readiness::Ready;
        }
        if !alive() {
            return Readiness::Exited;
        }
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Readiness::TimedOut;
        }
        // inotify wakes us when the file appears; still look every 50 ms
        // whether the service died (and for a socket bound but not yet
        // listening). Without inotify: poll every 20 ms.
        match &watch {
            Some(w) => w.wait(left.min(Duration::from_millis(50))),
            None => std::thread::sleep(left.min(Duration::from_millis(20))),
        }
    }
}

/// Boot: wait for a started service to be ready, as its `ready_*` says.
fn wait_service(svc: &Service, timeout: Duration) {
    let (Some((target, socket)), Some(pid)) = (ready_target(&svc.spec), svc.pid) else {
        return;
    };
    let name = &svc.spec.name;
    let start = Instant::now();
    match wait_ready(&target, socket, timeout, || !has_exited(pid)) {
        Readiness::Ready => log::info!("{name} ready after {:?}", start.elapsed()),
        Readiness::Exited => log::warn!("{name} exited before it was ready; continuing"),
        Readiness::TimedOut => log::warn!(
            "{} not ready after {timeout:?}; continuing",
            target.display()
        ),
    }
}

/// Boot order: which services to start next, and which earlier ones to
/// wait for first. Services start in file order; one with `after_ready`
/// (the default) first waits for every earlier service with a `ready_*`
/// not waited for yet. Returns, per service, the indices to wait for
/// before starting it.
fn boot_plan(specs: &[ServiceSpec]) -> Vec<Vec<usize>> {
    let mut pending = Vec::new();
    specs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let wait = if s.after_ready {
                std::mem::take(&mut pending)
            } else {
                Vec::new()
            };
            if ready_target(s).is_some() {
                pending.push(i);
            }
            wait
        })
        .collect()
}

/// Mount points to remount read-only at shutdown: every configured mount,
/// the last mounted first (a mount inside another goes before it).
fn remount_order(mounts: &[MountSpec]) -> Vec<&str> {
    mounts.iter().rev().map(|m| m.target.as_str()).collect()
}

fn shutdown(services: &mut [Service], mounts: &[MountSpec], reboot: bool) -> ! {
    log::info!("{}", if reboot { "rebooting" } else { "powering off" });
    // Each service leads its own session (setsid): its whole process group
    // is asked to stop, children included.
    for s in services.iter_mut().rev() {
        s.stopping = true;
        if let Some(pid) = s.pid {
            // A hangup too, as when a terminal closes: interactive shells
            // (the development serial shell) ignore SIGTERM.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
                libc::kill(-(pid as i32), libc::SIGHUP);
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && services.iter().any(|s| s.pid.is_some()) {
        let mut status = 0;
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid > 0 {
            for s in services.iter_mut() {
                if s.pid == Some(pid as u32) {
                    s.pid = None;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    for s in services.iter() {
        if let Some(pid) = s.pid {
            log::warn!("{} did not stop; killing", s.spec.name);
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        }
    }
    if !is_pid1() {
        std::process::exit(0);
    }
    // Then everything else (orphans, anything a service left behind): as
    // PID 1, kill(-1) reaches every process but us. Reap them all so no
    // file on /data is still open when it goes read-only.
    let reap_all = |within: Duration| {
        let end = Instant::now() + within;
        while Instant::now() < end {
            let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
            if pid < 0 {
                return; // ECHILD: nothing left
            }
            if pid == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    unsafe { libc::kill(-1, libc::SIGTERM) };
    reap_all(Duration::from_millis(500));
    unsafe { libc::kill(-1, libc::SIGKILL) };
    reap_all(Duration::from_secs(1));
    unsafe {
        libc::sync();
        // Remount every configured filesystem read-only so each is clean.
        for target in remount_order(mounts) {
            let Ok(t) = std::ffi::CString::new(target) else {
                continue;
            };
            let none = c"";
            if libc::mount(
                none.as_ptr(),
                t.as_ptr(),
                none.as_ptr(),
                libc::MS_REMOUNT | libc::MS_RDONLY,
                std::ptr::null(),
            ) != 0
            {
                log::warn!(
                    "{target} stays writable: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
        libc::sync();
        libc::reboot(if reboot {
            libc::RB_AUTOBOOT
        } else {
            libc::RB_POWER_OFF
        });
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The services as clients see them, and who follows them. Subscribers
/// are written to by the publisher's own threads, with a bounded queue: a
/// client that stops reading is dropped, it never blocks PID 1.
#[derive(Default)]
struct Status {
    services: Vec<ServiceStatus>,
    publisher: Publisher,
}

fn control_server(tx: mpsc::Sender<Control>, status: Arc<Mutex<Status>>) {
    let spawned = std::thread::Builder::new()
        .name("init.sock".into())
        .spawn(move || {
            let server = match Server::bind("init") {
                Ok(s) => s,
                Err(e) => return log::error!("cannot bind init.sock: {e}"),
            };
            let tx = Arc::new(Mutex::new(tx));
            server.serve(move |mut c| {
                let send = |ctl: Control| {
                    let _ = tx.lock().unwrap().send(ctl);
                    unsafe { libc::kill(libc::getpid(), wake_signal()) };
                };
                while let Ok(Some(req)) = c.recv::<InitRequest>() {
                    let resp = match req {
                        InitRequest::Status => InitResponse::Services {
                            services: status.lock().unwrap().services.clone(),
                        },
                        InitRequest::Subscribe => {
                            let s = status.lock().unwrap();
                            s.publisher.subscribe(
                                &c,
                                &InitResponse::Services {
                                    services: s.services.clone(),
                                },
                            );
                            continue;
                        }
                        InitRequest::Restart { service } => {
                            let known = status
                                .lock()
                                .unwrap()
                                .services
                                .iter()
                                .any(|s| s.name == service);
                            if known {
                                send(Control::Restart(service));
                                InitResponse::Ok
                            } else {
                                InitResponse::Error {
                                    message: format!("no service named {service}"),
                                }
                            }
                        }
                        InitRequest::Poweroff => {
                            send(Control::Poweroff);
                            InitResponse::Ok
                        }
                        InitRequest::Reboot => {
                            send(Control::Reboot);
                            InitResponse::Ok
                        }
                    };
                    if c.send(&resp).is_err() {
                        return;
                    }
                }
            });
        });
    if let Err(e) = spawned {
        log::error!("no thread for init.sock: {e}; status and restart requests are not answered");
    }
}

fn main() {
    tvos_ipc::logger::init("init");
    let config_path = std::env::args()
        .skip_while(|a| a != "--config")
        .nth(1)
        .unwrap_or_else(|| "/etc/tvos/services.toml".into());

    // Block the signals we handle synchronously, before any thread exists.
    let mask = signal_mask();
    unsafe { libc::sigprocmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()) };

    let cfg: Config = match load_config(&config_path) {
        Ok(c) => c,
        Err(e) => {
            log::error!("{config_path}: {e}");
            if is_pid1() {
                // Nothing sensible to do without a config: keep PID 1 alive so the kernel does not panic.
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            std::process::exit(1);
        }
    };

    if is_pid1() {
        early_mounts(&cfg);
        make_dirs(&cfg.dir);
        if let Some(h) = &cfg.hostname {
            set_hostname(h);
        }
        log::info!("TV OS init {}", env!("CARGO_PKG_VERSION"));
    }
    // Development builds keep every boot's logs on the data partition.
    let dev_log = (is_pid1() && devlog::enabled())
        .then(|| devlog::start(Path::new("/data/log")))
        .flatten();
    if let Some(d) = &dev_log {
        log::info!("development build: logs saved in {}", d.display());
    }
    let log_dir = match dev_log {
        Some(d) => d,
        None if is_pid1() => PathBuf::from("/run/log"),
        None => run_dir().join("log"),
    };
    let _ = std::fs::create_dir_all(&log_dir);
    let _ = std::fs::create_dir_all(run_dir());

    let console = Arc::new(Console::open(is_pid1()));
    let mut services: Vec<Service> = cfg
        .service
        .iter()
        .map(|spec| Service {
            spec: spec.clone(),
            pid: None,
            restarts: 0,
            recent_failures: vec![],
            restart_at: None,
            stopping: false,
            kill_at: None,
        })
        .collect();

    let status = Arc::new(Mutex::new(Status::default()));
    let (tx, rx) = mpsc::channel();
    control_server(tx, status.clone());

    for (i, wait_for) in boot_plan(&cfg.service).into_iter().enumerate() {
        for j in wait_for {
            wait_service(&services[j], Duration::from_secs(5));
        }
        spawn(&mut services[i], &log_dir, &console);
    }

    loop {
        // Wait for a signal (a child exited, a request came in) or the next
        // scheduled restart or kill.
        let next = services
            .iter()
            .filter_map(|s| {
                if s.pid.is_none() {
                    s.restart_at
                } else {
                    s.kill_at
                }
            })
            .min();
        let wait = next
            .map_or(Duration::from_secs(60), |t| {
                t.saturating_duration_since(Instant::now())
            })
            .max(Duration::from_millis(1));
        let timeout = libc::timespec {
            tv_sec: wait.as_secs() as libc::time_t,
            tv_nsec: wait.subsec_nanos() as libc::c_long,
        };
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let sig = unsafe { libc::sigtimedwait(&mask, &mut info, &timeout) };
        match sig {
            libc::SIGTERM | libc::SIGUSR2 | libc::SIGPWR => {
                shutdown(&mut services, &cfg.mount, false)
            }
            libc::SIGINT | libc::SIGUSR1 => shutdown(&mut services, &cfg.mount, true),
            _ => {}
        }

        // Reap every exited child (services and orphans re-parented to us).
        loop {
            let mut wstatus = 0;
            let pid = unsafe { libc::waitpid(-1, &mut wstatus, libc::WNOHANG) };
            if pid <= 0 {
                break;
            }
            if let Some(svc) = services.iter_mut().find(|s| s.pid == Some(pid as u32)) {
                svc.pid = None;
                svc.kill_at = None;
                let how = if libc::WIFSIGNALED(wstatus) {
                    format!("killed by signal {}", libc::WTERMSIG(wstatus))
                } else {
                    format!("exited with status {}", libc::WEXITSTATUS(wstatus))
                };
                if svc.stopping {
                    log::info!("{} stopped ({how})", svc.spec.name);
                    svc.stopping = false;
                    svc.restart_at = Some(Instant::now());
                } else {
                    log::warn!("{} {how}", svc.spec.name);
                    svc.restarts += 1;
                    schedule_restart(svc);
                }
            }
        }

        for c in rx.try_iter() {
            match c {
                Control::Poweroff => shutdown(&mut services, &cfg.mount, false),
                Control::Reboot => shutdown(&mut services, &cfg.mount, true),
                Control::Restart(name) => {
                    if let Some(svc) = services.iter_mut().find(|s| s.spec.name == name) {
                        match svc.pid {
                            Some(pid) => {
                                svc.stopping = true;
                                svc.restarts += 1;
                                svc.kill_at = Some(Instant::now() + Duration::from_secs(5));
                                unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
                            }
                            None => svc.restart_at = Some(Instant::now()),
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        for svc in services.iter_mut() {
            if svc.pid.is_none() && svc.restart_at.is_some_and(|t| now >= t) {
                svc.restart_at = None;
                spawn(svc, &log_dir, &console);
            }
            // Asked to restart, ignored SIGTERM: killed.
            if let (Some(pid), Some(t)) = (svc.pid, svc.kill_at) {
                if now >= t {
                    log::warn!("{} did not stop; killing", svc.spec.name);
                    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
                    svc.kill_at = None;
                }
            }
        }

        let st: Vec<ServiceStatus> = services
            .iter()
            .map(|s| ServiceStatus {
                name: s.spec.name.clone(),
                pid: s.pid,
                restarts: s.restarts,
                running: s.pid.is_some(),
            })
            .collect();
        let mut current = status.lock().unwrap();
        if current.services != st {
            current.services = st;
            current.publisher.publish(&InitResponse::Services {
                services: current.services.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext4_features_missing_and_impossible() {
        let sb = |ro_compat: u32, inode_size: u16| {
            let mut b = [0u8; 1024];
            b[0x64..0x68].copy_from_slice(&ro_compat.to_le_bytes());
            b[0x58..0x5A].copy_from_slice(&inode_size.to_le_bytes());
            b
        };
        let want: Vec<String> = ["verity", "quota", "project"].map(String::from).into();
        // A data partition from before: all three to add.
        assert_eq!(missing_features(&sb(0, 256), &want), (want.clone(), vec![]));
        // Already there: nothing.
        assert_eq!(
            missing_features(&sb(0x8000 | 0x0100 | 0x2000, 256), &want).0,
            Vec::<String>::new()
        );
        // Small inodes: no project quota, the rest still.
        let (add, cannot) = missing_features(&sb(0x8000, 128), &want);
        assert_eq!(add, vec!["quota".to_string()]);
        assert!(
            cannot[0].starts_with("project: needs 256-byte inodes"),
            "{cannot:?}"
        );
        assert!(!missing_features(&sb(0, 256), &["casefold".into()])
            .1
            .is_empty());
    }

    #[test]
    fn data_partition_only_from_the_boot_disk() {
        // Booted from a USB stick (sda2): the PC's nvme0n1p3 "data" is off limits.
        assert!(label_allowed(Some("sda"), Some("sda")));
        assert!(!label_allowed(Some("nvme0n1"), Some("sda")));
        // QEMU: root is the whole vda, data is vdb.
        assert!(label_allowed(Some("vdb"), None));
    }

    #[test]
    fn shipped_config_parses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../external/board/common/rootfs-overlay/etc/tvos/services.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let cfg: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg.service[0].name, "shell", "the shell must start first");
        assert!(cfg.service.iter().all(|s| !s.exec.is_empty()));
        let pos = |n: &str| cfg.service.iter().position(|s| s.name == n).unwrap();
        assert!(
            pos("dbus") < pos("iwd") && pos("iwd") < pos("netd"),
            "dbus, then iwd, then netd"
        );
        assert!(cfg.dir.iter().any(|d| d.path == "/run/dbus"));
    }

    fn temp_dir(what: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tvos-init-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn spec(name: &str, ready: bool, after_ready: bool) -> ServiceSpec {
        ServiceSpec {
            name: name.into(),
            exec: vec!["/bin/true".into()],
            env: HashMap::new(),
            ready_socket: ready.then(|| name.into()),
            ready_path: None,
            after_ready,
        }
    }

    #[test]
    fn boot_waits_only_where_asked() {
        // shell (ready), dbus (ready, starts at once), iwd, netd.
        let specs = [
            spec("shell", true, true),
            spec("dbus", true, false),
            spec("iwd", false, true),
            spec("netd", false, true),
        ];
        assert_eq!(boot_plan(&specs), vec![vec![], vec![], vec![0, 1], vec![]]);
        // Default: each waits for the one before it, if that one has a ready_*.
        let specs = [
            spec("shell", true, true),
            spec("a", false, true),
            spec("b", true, true),
            spec("c", false, true),
        ];
        assert_eq!(boot_plan(&specs), vec![vec![], vec![0], vec![], vec![2]]);
    }

    #[test]
    fn shipped_config_starts_the_shell_alone() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../external/board/common/rootfs-overlay/etc/tvos/services.toml");
        let cfg: Config = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let plan = boot_plan(&cfg.service);
        let pos = |n: &str| cfg.service.iter().position(|s| s.name == n).unwrap();
        // Everything but dbus waits for the shell's socket, so the splash
        // has the machine to itself; iwd also waits for D-Bus.
        assert!(
            plan[pos("iwd")].contains(&pos("shell")) && plan[pos("iwd")].contains(&pos("dbus"))
        );
        for (i, s) in cfg.service.iter().enumerate().skip(1) {
            assert!(
                s.name == "dbus" || plan[..=i].iter().flatten().any(|&j| j == pos("shell")),
                "{}",
                s.name
            );
        }
    }

    #[test]
    fn shutdown_remounts_every_mount_last_first() {
        let m = |t: &str| MountSpec {
            source: "x".into(),
            target: t.into(),
            fstype: "ext4".into(),
            options: String::new(),
            fallback_tmpfs: false,
            ext4_features: vec![],
        };
        assert_eq!(
            remount_order(&[m("/data"), m("/data/media"), m("/var")]),
            vec!["/var", "/data/media", "/data"]
        );
    }

    #[test]
    fn ready_wait_ends_on_the_socket_or_the_death() {
        let dir = temp_dir("ready");
        let sock = dir.join("svc.sock");
        // Appears after 100 ms: found through inotify, long before the timeout.
        let s = sock.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            std::os::unix::net::UnixListener::bind(&s).unwrap()
        });
        let start = Instant::now();
        assert_eq!(
            wait_ready(&sock, true, Duration::from_secs(5), || true),
            Readiness::Ready
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(t.join());
        // A path that never comes, from a service that died: no 5 s wait.
        let start = Instant::now();
        assert_eq!(
            wait_ready(&dir.join("never"), false, Duration::from_secs(5), || false),
            Readiness::Exited
        );
        assert!(start.elapsed() < Duration::from_millis(500));
        assert_eq!(
            wait_ready(
                &dir.join("never"),
                false,
                Duration::from_millis(100),
                || true
            ),
            Readiness::TimedOut
        );
        // Without inotify (no such directory): polled.
        assert_eq!(
            wait_ready(
                &dir.join("no/dir"),
                false,
                Duration::from_millis(60),
                || true
            ),
            Readiness::TimedOut
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(clippy::zombie_processes)] // reaped with waitpid, like init does
    fn exit_is_seen_without_reaping() {
        let child = Command::new("/bin/sh")
            .args(["-c", "exit 3"])
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = Instant::now();
        while !has_exited(pid) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        // Still there to be reaped, with its status.
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(pid as i32, &mut status, 0) },
            pid as i32
        );
        assert_eq!(libc::WEXITSTATUS(status), 3);
    }

    #[test]
    fn stdout_and_stderr_share_one_log_and_one_rotation() {
        let dir = temp_dir("pump");
        let console = Arc::new(Console::silent());
        let mut svc = Service {
            spec: ServiceSpec {
                exec: vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    // Over LOG_MAX_BYTES on both streams, then one last line each.
                    "i=0; while [ $i -lt 1200 ]; do echo \"out $i $(printf %0900d 0)\"; echo \"err $i\" >&2; i=$((i+1)); done; \
                     echo last-out; echo last-err >&2"
                        .into(),
                ],
                ..spec("svc", false, true)
            },
            pid: None,
            restarts: 0,
            recent_failures: vec![],
            restart_at: None,
            stopping: false,
            kill_at: None,
        };
        spawn(&mut svc, &dir, &console);
        let pid = svc.pid.unwrap() as i32;
        assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) }, pid);
        // The pump ends at the end of the pipe; give it a moment.
        let log = dir.join("svc.log");
        let start = Instant::now();
        while !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("last-err")
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "pump never finished"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        let current = std::fs::read_to_string(&log).unwrap();
        let old = std::fs::read_to_string(dir.join("svc.log.1")).unwrap();
        // Rotated once; nothing went to the renamed file after that.
        assert!(old.len() as u64 >= LOG_MAX_BYTES && old.len() as u64 <= LOG_MAX_BYTES + 1000);
        assert!(
            current.ends_with("last-err\n") || current.ends_with("last-out\n"),
            "{}",
            &current[current.len() - 40..]
        );
        let lines = old.lines().count() + current.lines().count();
        assert_eq!(lines, 2 * 1200 + 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn board_services_are_appended() {
        // The QEMU board's services.d adds the Wi-Fi test access point.
        let dir = std::env::temp_dir().join(format!("tvos-init-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("services.d")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../external/board");
        std::fs::copy(
            root.join("common/rootfs-overlay/etc/tvos/services.toml"),
            dir.join("services.toml"),
        )
        .unwrap();
        std::fs::copy(
            root.join("qemu/rootfs-overlay/etc/tvos/services.d/wifi-testbed.toml"),
            dir.join("services.d/wifi-testbed.toml"),
        )
        .unwrap();
        let cfg = load_config(dir.join("services.toml").to_str().unwrap()).unwrap();
        assert_eq!(cfg.service.last().unwrap().name, "wifi-testbed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
