//! The shell a session runs: `/bin/sh` as root, on a terminal of its own
//! (an interactive shell, or a command asked with one) or on pipes.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use matte_bridge::tunnel::set_nonblocking;
use matte_bridge::wire::{Hello, Pty};

pub struct Child {
    proc: std::process::Child,
    /// Readable once it exits; `None` on a kernel without pidfd_open.
    pub pidfd: Option<OwnedFd>,
    /// Where the computer's input goes (the terminal, or its stdin pipe).
    pub input: Option<OwnedFd>,
    /// What it prints: (fd, is stderr). A terminal is one fd for both.
    pub outputs: Vec<(OwnedFd, bool)>,
    /// The terminal, for resizes.
    pty: Option<RawFd>,
}

/// `/bin/sh`: busybox's, in development builds.
pub const SHELL: &str = "/bin/sh";

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn winsize(rows: u16, cols: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// Terminals' other sides live in a devpts at /dev/pts, which the box
/// doesn't mount (nothing else needs one): mounted the first time.
fn ensure_devpts() -> io::Result<()> {
    static DONE: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if *done || Path::new("/dev/pts/ptmx").exists() {
        *done = true;
        return Ok(());
    }
    std::fs::create_dir_all("/dev/pts")?;
    let r = unsafe {
        libc::mount(
            c"devpts".as_ptr(),
            c"/dev/pts".as_ptr(),
            c"devpts".as_ptr(),
            libc::MS_NOSUID | libc::MS_NOEXEC,
            c"mode=0620,ptmxmode=0666".as_ptr().cast(),
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    log::info!("mounted /dev/pts");
    *done = true;
    Ok(())
}

/// A terminal: its master side, and the path of its other side.
fn open_pty(p: &Pty) -> io::Result<(OwnedFd, OwnedFd)> {
    ensure_devpts().map_err(|e| io::Error::new(e.kind(), format!("/dev/pts: {e}")))?;
    unsafe {
        let m = check(libc::posix_openpt(
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        ))?;
        let master = OwnedFd::from_raw_fd(m);
        check(libc::grantpt(m))?;
        check(libc::unlockpt(m))?;
        let mut name = [0 as libc::c_char; 128];
        if libc::ptsname_r(m, name.as_mut_ptr(), name.len()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let s = check(libc::open(
            CStr::from_ptr(name.as_ptr()).as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        ))?;
        let slave = OwnedFd::from_raw_fd(s);
        let ws = winsize(p.rows, p.cols);
        libc::ioctl(m, libc::TIOCSWINSZ, &ws);
        Ok((master, slave))
    }
}

impl Child {
    pub fn spawn(hello: &Hello, home: &Path) -> io::Result<Self> {
        let mut cmd = Command::new(SHELL);
        match &hello.command {
            Some(c) => cmd.arg("-c").arg(c),
            // A login shell: /etc/profile sets the prompt and the rest.
            None => cmd.arg("-l"),
        };
        let term = hello
            .pty
            .as_ref()
            .map(|p| p.term.as_str())
            .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic()))
            .unwrap_or("dumb");
        // A clean environment, not bridged's.
        cmd.env_clear()
            .env("HOME", home)
            .env("USER", "root")
            .env("LOGNAME", "root")
            .env("SHELL", SHELL)
            .env("TERM", term)
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .current_dir(home);
        let mut pty = None;
        if let Some(p) = &hello.pty {
            let (master, slave) = open_pty(p)?;
            cmd.stdin(Stdio::from(slave.try_clone()?))
                .stdout(Stdio::from(slave.try_clone()?))
                .stderr(Stdio::from(slave));
            pty = Some(master);
        } else {
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
        let controlling = pty.is_some();
        unsafe {
            cmd.pre_exec(move || {
                // Its own session: hung up as a group when the computer
                // goes, the terminal (if any) its controlling one.
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if controlling && libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut proc = cmd.spawn()?;
        let pidfd = unsafe {
            let fd = libc::syscall(libc::SYS_pidfd_open, proc.id() as libc::pid_t, 0);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd as RawFd))
        };
        let (input, outputs, pty_fd) = match pty {
            Some(master) => {
                let out = master.try_clone()?;
                let raw = master.as_raw_fd();
                (Some(master), vec![(out, false)], Some(raw))
            }
            None => {
                let stdin: OwnedFd = proc.stdin.take().expect("piped").into();
                let stdout: OwnedFd = proc.stdout.take().expect("piped").into();
                let stderr: OwnedFd = proc.stderr.take().expect("piped").into();
                (Some(stdin), vec![(stdout, false), (stderr, true)], None)
            }
        };
        for fd in input.iter().chain(outputs.iter().map(|(fd, _)| fd)) {
            set_nonblocking(fd.as_raw_fd())?;
        }
        Ok(Self {
            proc,
            pidfd,
            input,
            outputs,
            pty: pty_fd,
        })
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        // The input fd is the master while it is a terminal: kept open
        // as long as the session.
        if let (Some(_), Some(input)) = (self.pty, self.input.as_ref()) {
            let ws = winsize(rows, cols);
            unsafe { libc::ioctl(input.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
        }
    }

    pub fn is_pty(&self) -> bool {
        self.pty.is_some()
    }

    /// Its exit status as the computer gets it, once it has exited.
    pub fn exited(&mut self) -> Option<i32> {
        let st = self.proc.try_wait().ok()??;
        Some(st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)))
    }

    /// End it and everything it started: hung up, then killed if it is
    /// still there a second later.
    pub fn end(mut self) {
        let pgid = self.proc.id() as libc::pid_t;
        unsafe { libc::kill(-pgid, libc::SIGHUP) };
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.proc.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        let _ = self.proc.wait();
    }
}
