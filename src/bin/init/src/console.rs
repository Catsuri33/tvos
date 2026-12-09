//! The services' lines echoed to the console.
//!
//! The console is a 115200-baud serial port on the box (`console=ttyS0`):
//! about 11 KB/s. Written to blocking, a burst of log lines would stall the
//! pump that copies a service's output, the pipe would fill, and the
//! service itself would block in its logger (the shell's render thread
//! included). So:
//!
//! * the console is opened on its own with `O_NONBLOCK`: a line that
//!   doesn't fit is dropped (counted, and the count shown with the next
//!   line that fits) instead of waiting;
//! * in release builds only warnings and errors are echoed (and lines that
//!   aren't in our logger's format: third-party daemons, panics); a
//!   development build (`matte.dev`, `MATTE_DEV=1`, a debug build) or
//!   `matte.console=all` on the kernel command line echoes everything.
//!
//! The log files under /run/log (development builds: /data/log) always get
//! every line; the console is only a view.

use std::fs::File;
use std::io::{self, Write};
use std::sync::Mutex;

pub struct Console {
    all: bool,
    state: Mutex<State>,
}

struct State {
    out: Out,
    /// Lines dropped since the last one that made it.
    dropped: u64,
    /// A line was cut short: the next write starts a new line first.
    mid_line: bool,
}

enum Out {
    /// `/dev/console`, non-blocking.
    Tty(File),
    /// Not PID 1 (development on a PC): our own stderr, as it is.
    Stderr,
    /// No console: nothing is echoed.
    None,
}

/// Echo every line, not only warnings and errors?
pub fn echo_all(cmdline: &str) -> bool {
    cfg!(debug_assertions)
        || matte_ipc::logger::development()
        || cmdline.split_whitespace().any(|w| w == "matte.console=all")
}

/// Is this line echoed in a release build? Our services log
/// `<service> <level>: message`; info and below stay in the log files.
/// Anything else (third-party daemons, a panic message) is shown.
pub fn important(line: &str) -> bool {
    let Some((_, rest)) = line.split_once(' ') else {
        return true;
    };
    !(rest.starts_with("info: ") || rest.starts_with("debug: ") || rest.starts_with("trace: "))
}

impl Console {
    pub fn open(pid1: bool) -> Self {
        let out = if pid1 {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open("/dev/console")
            {
                Ok(f) => Out::Tty(f),
                Err(e) => {
                    log::warn!("/dev/console: {e}; service logs only go to their files");
                    Out::None
                }
            }
        } else {
            Out::Stderr
        };
        let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
        Self::new(out, echo_all(&cmdline))
    }

    /// Echoes nothing (tests).
    #[cfg(test)]
    pub fn silent() -> Self {
        Self::new(Out::None, false)
    }

    fn new(out: Out, all: bool) -> Self {
        Self {
            all,
            state: Mutex::new(State {
                out,
                dropped: 0,
                mid_line: false,
            }),
        }
    }

    /// Echo one line of a service's output (without its `\n`).
    pub fn line(&self, line: &str) {
        if !self.all && !important(line) {
            return;
        }
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        let st = &mut *st;
        match &mut st.out {
            Out::None => {}
            Out::Stderr => {
                let _ = writeln!(io::stderr().lock(), "{line}");
            }
            Out::Tty(f) => {
                let mut buf = String::with_capacity(line.len() + 48);
                if st.mid_line {
                    buf.push('\n');
                }
                if st.dropped > 0 {
                    buf.push_str(&format!(
                        "[console: {} lines dropped, see /run/log]\n",
                        st.dropped
                    ));
                }
                let note = buf.len();
                buf.push_str(line);
                buf.push('\n');
                let n = write_some(f, buf.as_bytes());
                if n >= note {
                    st.dropped = 0;
                }
                if n < buf.len() {
                    st.dropped += 1;
                }
                st.mid_line = n > 0 && n < buf.len();
            }
        }
    }
}

/// Write as much of `buf` as fits without blocking; how much did.
fn write_some(f: &mut impl Write, buf: &[u8]) -> usize {
    let mut done = 0;
    while done < buf.len() {
        match f.write(&buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break, // WouldBlock: the console is busy
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::fd::FromRawFd;

    #[test]
    fn release_consoles_show_warnings_errors_and_foreign_lines() {
        assert!(important("shell warn: no input devices"));
        assert!(important("netd error: dhcp failed"));
        assert!(!important("shell info: first frame on screen"));
        assert!(!important("player debug: frame 12"));
        assert!(important("thread 'main' panicked at src/main.rs:1:1:"));
        assert!(important("iwd: Wireless daemon version 3.0"));
        assert!(important("x"));
    }

    #[test]
    fn console_flag() {
        assert!(echo_all("console=ttyS0 matte.console=all quiet"));
    }

    fn drain(r: &mut File) -> String {
        let mut got = Vec::new();
        let mut buf = [0u8; 65536];
        while let Ok(n @ 1..) = r.read(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&got).into_owned()
    }

    #[test]
    fn a_full_console_drops_lines_instead_of_blocking() {
        let mut fds = [0; 2];
        assert_eq!(
            unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) },
            0
        );
        let (mut r, w) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
        let c = Console::new(Out::Tty(w), false);
        // Far more than a pipe holds: returns at once, the rest is dropped.
        let line = "svc warn: ".to_string() + &"x".repeat(1000);
        for _ in 0..1000 {
            c.line(&line);
        }
        c.line("svc info: not shown in release");
        assert!(c.state.lock().unwrap().dropped > 0);
        let got = drain(&mut r);
        // Room again: the next line says how many were lost.
        c.line("svc error: after");
        let tail = drain(&mut r);
        assert!(tail.contains("lines dropped"), "{tail}");
        assert!(tail.ends_with("svc error: after\n"), "{tail}");
        assert!(!got.contains("not shown"));
    }
}
