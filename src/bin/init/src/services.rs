//! Starting services, restarting them, waiting until they are ready.

use super::*;

pub(super) fn spawn(svc: &mut Service, log_dir: &Path, console: &Arc<Console>) {
    let s = &svc.spec;
    let (stdout, stderr) = log_output(&s.name, log_dir, console);
    let mut cmd = Command::new(&s.exec[0]);
    cmd.args(&s.exec[1..])
        // Where logs go (on a development build, this boot's directory on
        // the data partition): appd puts the apps' logs there too.
        .env("MATTE_LOG_DIR", log_dir)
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

pub(super) fn schedule_restart(svc: &mut Service) {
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
pub(super) fn ready_target(spec: &ServiceSpec) -> Option<(PathBuf, bool)> {
    match (&spec.ready_socket, &spec.ready_path) {
        (Some(sock), _) => Some((socket_path(sock), true)),
        (None, Some(p)) => Some((PathBuf::from(p), false)),
        (None, None) => None,
    }
}

/// Has this child exited? Leaves it to be reaped by the main loop
/// (`WNOWAIT`), which then restarts it as usual.
pub(super) fn has_exited(pid: u32) -> bool {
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
pub(super) struct DirWatch(OwnedFd);

impl DirWatch {
    pub(super) fn new(dir: &Path) -> Option<Self> {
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
    pub(super) fn wait(&self, timeout: Duration) {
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
pub(super) enum Readiness {
    Ready,
    Exited,
    TimedOut,
}

/// Wait until `target` is there (a socket: accepts a connection), for at
/// most `timeout`, and no longer than `alive` says the service runs: a
/// service that died won't become ready (it is restarted with backoff by
/// the main loop, which reaps it).
pub(super) fn wait_ready(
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
pub(super) fn wait_service(svc: &Service, timeout: Duration) {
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
pub(super) fn boot_plan(specs: &[ServiceSpec]) -> Vec<Vec<usize>> {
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
pub(super) fn remount_order(mounts: &[MountSpec]) -> Vec<&str> {
    mounts.iter().rev().map(|m| m.target.as_str()).collect()
}
