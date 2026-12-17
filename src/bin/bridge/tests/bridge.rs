//! matte-bridged and matte-bridge together, on this machine: the test is
//! the shell (it answers on bridged's socket) and the viewer.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use matte_ipc::{BridgeRequest, BridgeResponse, BridgeStatus, Connection};

struct Box_ {
    dir: PathBuf,
    port: u16,
    daemon: std::process::Child,
}

impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn write_settings(dir: &Path, on: bool, port: u16) {
    let tmp = dir.join("data/settings.toml.new");
    std::fs::write(
        &tmp,
        format!("debug_bridge = {on}\ndebug_bridge_port = {port}\nsetup_version = 1\n"),
    )
    .unwrap();
    std::fs::rename(tmp, dir.join("data/settings.toml")).unwrap();
}

fn start(name: &str) -> Box_ {
    let dir = std::env::temp_dir().join(format!("matte-bridge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["data", "run", "computer"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let port = free_port();
    write_settings(&dir, true, port);
    let daemon = Command::new(env!("CARGO_BIN_EXE_matte-bridged"))
        .env("MATTE_DATA_DIR", dir.join("data"))
        .env("MATTE_RUN_DIR", dir.join("run"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let b = Box_ { dir, port, daemon };
    b.wait_for(|s| s.listening);
    b
}

impl Box_ {
    /// bridged's socket (by its path: the tests run side by side, each
    /// with its own run directory).
    fn try_ipc(&self) -> std::io::Result<Connection> {
        let path = self.dir.join("run/bridged.sock");
        Connection::new(std::os::unix::net::UnixStream::connect(path)?)
    }

    fn ipc(&self) -> Connection {
        self.try_ipc().unwrap()
    }

    fn status(&self) -> BridgeStatus {
        match self.ipc().call(&BridgeRequest::Status).unwrap() {
            BridgeResponse::Status(s) => s,
            r => panic!("{r:?}"),
        }
    }

    fn wait_for(&self, f: impl Fn(&BridgeStatus) -> bool) -> BridgeStatus {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(mut c) = self.try_ipc() {
                if let Ok(BridgeResponse::Status(s)) = c.call(&BridgeRequest::Status) {
                    if f(&s) {
                        return s;
                    }
                }
            }
            assert!(Instant::now() < until, "bridged never got there");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn answer(&self, allow: bool, remember: bool) {
        let s = self.wait_for(|s| s.asking.is_some());
        let ask = s.asking.unwrap();
        assert_eq!(ask.name, "test computer");
        assert_eq!(ask.address, "127.0.0.1");
        let r: BridgeResponse = self
            .ipc()
            .call(&BridgeRequest::Answer {
                id: ask.id,
                allow,
                remember,
            })
            .unwrap();
        assert!(matches!(r, BridgeResponse::Ok), "{r:?}");
    }

    /// matte-bridge connect, `input` on its stdin.
    fn connect(&self, command: &str, input: &[u8]) -> std::process::Child {
        self.connect_with(&[], command, input)
    }

    fn connect_with(&self, opts: &[&str], command: &str, input: &[u8]) -> std::process::Child {
        let target = format!("127.0.0.1:{}", self.port);
        let mut args = vec!["connect", &target, "--name", "test computer"];
        args.extend_from_slice(opts);
        args.extend(["--", command]);
        let mut c = Command::new(env!("CARGO_BIN_EXE_matte-bridge"))
            .args(args)
            .env("XDG_CONFIG_HOME", self.dir.join("computer"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = c.stdin.take().unwrap();
        stdin.write_all(input).unwrap();
        drop(stdin);
        c
    }
}

fn finish(c: std::process::Child) -> Output {
    c.wait_with_output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn a_computer_allowed_once_then_always() {
    let b = start("allow");
    // Asked: allowed, and remembered.
    let c = b.connect("echo out; echo err >&2; cat; exit 3", b"piped in\n");
    b.answer(true, true);
    let out = finish(c);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "out\npiped in\n");
    assert!(text(&out.stderr).contains("err\n"));
    assert!(text(&out.stderr).contains("Allow this computer on the TV"));
    let s = b.status();
    assert_eq!(s.computers.len(), 1);
    assert_eq!(s.computers[0].name, "test computer");
    assert!(s.asking.is_none() && s.sessions.is_empty());

    // Not asked again; the shell is root's environment, not bridged's.
    let out = finish(b.connect("echo $HOME; id -u", b""));
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let lines: Vec<String> = text(&out.stdout).lines().map(String::from).collect();
    assert!(lines[0].ends_with("bridge/home"), "{lines:?}");
    assert!(!text(&out.stderr).contains("Allow this computer"));

    // Forgotten: asked again.
    let fp = s.computers[0].fingerprint.clone();
    let r: BridgeResponse = b.ipc().call(&BridgeRequest::Forget { fingerprint: fp }).unwrap();
    assert!(matches!(r, BridgeResponse::Ok));
    let c = b.connect("true", b"");
    b.answer(false, false);
    let out = finish(c);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("not allowed on the TV"));
    // And refused at once for a while after that.
    let out = finish(b.connect("true", b""));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("try again in"), "{}", text(&out.stderr));
}

#[test]
fn turning_it_off_ends_shells_and_closes_the_port() {
    let b = start("off");
    let c = b.connect("sleep 30", b"");
    b.answer(true, false);
    b.wait_for(|s| s.sessions.len() == 1);
    // Allowed once: not remembered.
    assert!(b.status().computers.is_empty());
    write_settings(&b.dir, false, b.port);
    let started = Instant::now();
    let out = finish(c);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_ne!(out.status.code(), Some(0));
    let s = b.wait_for(|s| !s.listening);
    assert!(s.sessions.is_empty());
    assert!(std::net::TcpStream::connect(("127.0.0.1", b.port)).is_err());
}

#[test]
fn a_box_whose_key_changed_is_refused() {
    let b = start("key");
    let c = b.connect("true", b"");
    b.answer(true, true);
    assert_eq!(finish(c).status.code(), Some(0));
    // Another box at the same address: a new key.
    let known = b.dir.join("computer/matte-bridge/known_boxes");
    let text_before = std::fs::read_to_string(&known).unwrap();
    let (addr, _) = text_before.trim().split_once(' ').unwrap();
    std::fs::write(&known, format!("{addr} {}\n", "0".repeat(64))).unwrap();
    let out = finish(b.connect("true", b""));
    assert_eq!(out.status.code(), Some(255));
    assert!(text(&out.stderr).contains("isn't the one seen before"));
}

#[test]
fn a_command_on_a_terminal() {
    let b = start("pty");
    let c = b.connect_with(&["-t"], "tty; echo \"$TERM\"; stty size", b"");
    b.answer(true, false);
    let out = finish(c);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let o = text(&out.stdout);
    assert!(o.starts_with("/dev/pts/"), "{o:?}");
    // A terminal's output: lines end in CR LF.
    assert!(o.contains("\r\n"), "{o:?}");
}
