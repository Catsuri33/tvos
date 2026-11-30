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

mod devlog;

use serde::Deserialize;
use std::collections::HashMap;
use std::io::BufRead;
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
    let dir = Path::new(path).parent().unwrap_or(Path::new("/")).join("services.d");
    let mut extra: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect())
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
        let mode = d.mode.as_deref().and_then(|m| u32::from_str_radix(m, 8).ok()).unwrap_or(0o755);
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

fn mount(source: &str, target: &str, fstype: &str, flags: libc::c_ulong, data: &str) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(target);
    let c = |s: &str| std::ffi::CString::new(s).unwrap();
    let (s, t, f, d) = (c(source), c(target), c(fstype), c(data));
    let r = unsafe { libc::mount(s.as_ptr(), t.as_ptr(), f.as_ptr(), flags, d.as_ptr() as *const _) };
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
        ("tmpfs", "/run", "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=0755,size=32m"),
        ("tmpfs", "/tmp", "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=1777,size=64m"),
    ] {
        if let Err(e) = mount(src, tgt, fs, flags, data) {
            log::error!("mount {tgt}: {e}");
        }
    }
    for m in &cfg.mount {
        let mut flags = libc::MS_NOATIME | libc::MS_NOSUID | libc::MS_NODEV;
        let mut data = Vec::new();
        for o in m.options.split(',').filter(|o| !o.is_empty()) {
            match o {
                "ro" => flags |= libc::MS_RDONLY,
                "noexec" => flags |= libc::MS_NOEXEC,
                other => data.push(other),
            }
        }
        let source = match m.source.strip_prefix("LABEL=") {
            Some(label) => find_by_label(label).unwrap_or_else(|| {
                log::error!("no filesystem labelled {label}");
                m.source.clone()
            }),
            None => m.source.clone(),
        };
        match mount(&source, &m.target, &m.fstype, flags, &data.join(",")) {
            Ok(()) => log::info!("mounted {source} on {}", m.target),
            Err(e) if m.fallback_tmpfs => {
                log::error!("mount {} on {}: {e}; using tmpfs, changes will not persist", m.source, m.target);
                let _ = mount("tmpfs", &m.target, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "size=16m");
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

/// Copy a child's output to the console (our stderr) and its log file.
fn pump(name: String, pipe: impl std::io::Read + Send + 'static, log_dir: PathBuf) {
    std::thread::spawn(move || {
        // On a development build this directory is on the data partition;
        // devlog's syncer thread makes it durable.
        let path = log_dir.join(format!("{name}.log"));
        let mut file = devlog::SyncedFile::create(&path);
        let mut size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
            eprintln!("{line}");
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
    });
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
        for s in [libc::SIGCHLD, libc::SIGTERM, libc::SIGINT, libc::SIGUSR1, libc::SIGUSR2, libc::SIGPWR, wake_signal()] {
            libc::sigaddset(&mut set, s);
        }
        set
    }
}

fn spawn(svc: &mut Service, log_dir: &Path) {
    let s = &svc.spec;
    let mut cmd = Command::new(&s.exec[0]);
    cmd.args(&s.exec[1..])
        .envs(&s.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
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
        Ok(mut child) => {
            let pid = child.id();
            if let Some(out) = child.stdout.take() {
                pump(s.name.clone(), out, log_dir.into());
            }
            if let Some(err) = child.stderr.take() {
                pump(s.name.clone(), err, log_dir.into());
            }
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
    svc.recent_failures.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    svc.recent_failures.push(now);
    // 100 ms, doubling, capped at 10 s.
    let n = svc.recent_failures.len() as u32;
    let delay = Duration::from_millis(100 * 2u64.pow(n.min(8).saturating_sub(1))).min(Duration::from_secs(10));
    svc.restart_at = Some(now + delay);
    log::warn!("{} will restart in {:?} ({} failures in the last minute)", svc.spec.name, delay, n);
}

fn wait_socket(name: &str, timeout: Duration) {
    let path = socket_path(name);
    let start = Instant::now();
    while start.elapsed() < timeout {
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    log::warn!("{name}.sock not ready after {timeout:?}; continuing");
}

fn wait_path(path: &str, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if Path::new(path).exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    log::warn!("{path} not there after {timeout:?}; continuing");
}

fn shutdown(services: &mut [Service], reboot: bool) -> ! {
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
        // Remount read-only so the data partition is clean.
        let data = std::ffi::CString::new("/data").unwrap();
        let none = std::ffi::CString::new("").unwrap();
        if libc::mount(none.as_ptr(), data.as_ptr(), none.as_ptr(), libc::MS_REMOUNT | libc::MS_RDONLY, std::ptr::null()) != 0 {
            log::warn!("/data stays writable: {}", std::io::Error::last_os_error());
        }
        libc::sync();
        libc::reboot(if reboot { libc::RB_AUTOBOOT } else { libc::RB_POWER_OFF });
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn control_server(tx: mpsc::Sender<Control>, status: Arc<Mutex<Vec<ServiceStatus>>>) {
    std::thread::spawn(move || {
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
                    InitRequest::Status => InitResponse::Services { services: status.lock().unwrap().clone() },
                    InitRequest::Restart { service } => {
                        let known = status.lock().unwrap().iter().any(|s| s.name == service);
                        if known {
                            send(Control::Restart(service));
                            InitResponse::Ok
                        } else {
                            InitResponse::Error { message: format!("no service named {service}") }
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
    let dev_log = (is_pid1() && devlog::enabled()).then(|| devlog::start(Path::new("/data/log"))).flatten();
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

    let mut services: Vec<Service> = cfg
        .service
        .iter()
        .map(|spec| Service { spec: spec.clone(), pid: None, restarts: 0, recent_failures: vec![], restart_at: None, stopping: false, kill_at: None })
        .collect();

    let status = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::channel();
    control_server(tx, status.clone());

    for svc in services.iter_mut() {
        spawn(svc, &log_dir);
        if let Some(sock) = svc.spec.ready_socket.clone() {
            wait_socket(&sock, Duration::from_secs(5));
        }
        if let Some(p) = svc.spec.ready_path.clone() {
            wait_path(&p, Duration::from_secs(5));
        }
    }

    loop {
        // Wait for a signal (a child exited, a request came in) or the next
        // scheduled restart or kill.
        let next = services.iter().filter_map(|s| if s.pid.is_none() { s.restart_at } else { s.kill_at }).min();
        let wait = next.map_or(Duration::from_secs(60), |t| t.saturating_duration_since(Instant::now())).max(Duration::from_millis(1));
        let timeout = libc::timespec { tv_sec: wait.as_secs() as libc::time_t, tv_nsec: wait.subsec_nanos() as libc::c_long };
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let sig = unsafe { libc::sigtimedwait(&mask, &mut info, &timeout) };
        match sig {
            libc::SIGTERM | libc::SIGUSR2 | libc::SIGPWR => shutdown(&mut services, false),
            libc::SIGINT | libc::SIGUSR1 => shutdown(&mut services, true),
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
                Control::Poweroff => shutdown(&mut services, false),
                Control::Reboot => shutdown(&mut services, true),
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
                spawn(svc, &log_dir);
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
            .map(|s| ServiceStatus { name: s.spec.name.clone(), pid: s.pid, restarts: s.restarts, running: s.pid.is_some() })
            .collect();
        let mut current = status.lock().unwrap();
        if *current != st {
            *current = st;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(pos("dbus") < pos("iwd") && pos("iwd") < pos("netd"), "dbus, then iwd, then netd");
        assert!(cfg.dir.iter().any(|d| d.path == "/run/dbus"));
    }

    #[test]
    fn board_services_are_appended() {
        // The QEMU board's services.d adds the Wi-Fi test access point.
        let dir = std::env::temp_dir().join(format!("tvos-init-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("services.d")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../external/board");
        std::fs::copy(root.join("common/rootfs-overlay/etc/tvos/services.toml"), dir.join("services.toml")).unwrap();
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
