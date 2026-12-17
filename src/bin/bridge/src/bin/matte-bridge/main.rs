//! matte-bridge: a root shell on a Matte box from this computer, through
//! its debug bridge (decision 0065, development builds).
//!
//!   matte-bridge connect 192.168.1.20            an interactive shell
//!   matte-bridge connect 192.168.1.20:6574 -- dmesg | tail
//!   matte-bridge forget 192.168.1.20             the box's key changed
//!   matte-bridge key                             this computer's key
//!
//! Turn it on in the box's Settings > Diagnostics > Debug bridge, which
//! shows its address. The first time, the TV asks whether to allow this
//! computer; "Always allow" spares the question afterwards.
//!
//! This computer's key and the boxes' keys are kept in
//! $XDG_CONFIG_HOME/matte-bridge (~/.config/matte-bridge).

use std::io::{IsTerminal, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use matte_bridge::keys::{short, Identity};
use matte_bridge::tunnel::{poll, pollfd, Tunnel};
use matte_bridge::wire::{self, Frame, Hello, Pty, Reply};

const USAGE: &str = "\
usage: matte-bridge connect HOST[:PORT] [-t|-T] [--name NAME] [-- COMMAND...]
       matte-bridge forget HOST[:PORT]
       matte-bridge key

A root shell on a Matte box (development builds), once allowed on its TV.
Turn the bridge on in Settings > Diagnostics > Debug bridge, which shows
the box's address. The port is 6574 unless given.

connect   an interactive shell, or COMMAND run with sh -c; the exit status
          is the command's
  -t      a terminal for COMMAND too (top, vi)
  -T      no terminal, even for the interactive shell
  --name  what the TV calls this computer (its hostname otherwise)
forget    forget the box's key at that address (its data was erased, or
          another box has the address now)
key       this computer's key, as the TV shows it";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("connect") | Some("shell") => connect(&args[1..]),
        Some("forget") if args.len() == 2 => forget(&args[1]),
        Some("key") => key(),
        Some("-h") | Some("--help") | Some("help") => {
            println!("{USAGE}");
            Ok(0)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(2)
        }
    };
    match code {
        Ok(c) => std::process::exit(c),
        Err(e) => {
            eprintln!("matte-bridge: {e}");
            std::process::exit(255);
        }
    }
}

fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("matte-bridge")
}

fn identity() -> Result<Identity, String> {
    Identity::load_or_create(&config_dir().join("key"))
}

fn key() -> Result<i32, String> {
    println!("{}", short(&identity()?.fingerprint()));
    Ok(0)
}

/// "host" and port from HOST[:PORT], `[v6]:port` and bare IPv6 too.
fn parse_target(s: &str) -> Result<(String, u16), String> {
    let bad = || format!("{s}: not a HOST or HOST:PORT");
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (h, after) = rest.split_once(']').ok_or_else(bad)?;
        match after.strip_prefix(':') {
            Some(p) => (h, Some(p)),
            None if after.is_empty() => (h, None),
            None => return Err(bad()),
        }
    } else if s.matches(':').count() == 1 {
        let (h, p) = s.split_once(':').ok_or_else(bad)?;
        (h, Some(p))
    } else {
        (s, None)
    };
    if host.is_empty() {
        return Err(bad());
    }
    let port = match port {
        Some(p) => p.parse().map_err(|_| bad())?,
        None => matte_bridge::DEFAULT_PORT,
    };
    Ok((host.to_lowercase(), port))
}

/// Boxes seen before: "host:port fingerprint" a line.
struct KnownBoxes {
    path: PathBuf,
    lines: Vec<(String, String)>,
}

impl KnownBoxes {
    fn load() -> Self {
        let path = config_dir().join("known_boxes");
        let lines = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (a, f) = l.trim().split_once(' ')?;
                Some((a.to_string(), f.trim().to_string()))
            })
            .collect();
        Self { path, lines }
    }

    fn get(&self, target: &str) -> Option<&str> {
        self.lines
            .iter()
            .find(|(a, _)| a == target)
            .map(|(_, f)| f.as_str())
    }

    fn set(&mut self, target: &str, fingerprint: Option<&str>) -> Result<(), String> {
        self.lines.retain(|(a, _)| a != target);
        if let Some(f) = fingerprint {
            self.lines.push((target.into(), f.into()));
        }
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text: String = self
            .lines
            .iter()
            .map(|(a, f)| format!("{a} {f}\n"))
            .collect();
        std::fs::write(&self.path, text).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

fn target_key(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn forget(target: &str) -> Result<i32, String> {
    let (host, port) = parse_target(target)?;
    let t = target_key(&host, port);
    let mut known = KnownBoxes::load();
    if known.get(&t).is_none() {
        eprintln!("matte-bridge: {t} wasn't known");
        return Ok(1);
    }
    known.set(&t, None)?;
    eprintln!("Forgot {t}: its key is taken again at the next connection.");
    Ok(0)
}

struct Options {
    target: String,
    command: Option<String>,
    /// `Some(true)`: -t, `Some(false)`: -T.
    terminal: Option<bool>,
    name: Option<String>,
}

fn parse_connect(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        target: String::new(),
        command: None,
        terminal: None,
        name: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-t" => o.terminal = Some(true),
            "-T" => o.terminal = Some(false),
            "--name" => o.name = Some(it.next().ok_or("--name needs a name")?.clone()),
            "--" => {
                let rest: Vec<&str> = it.by_ref().map(String::as_str).collect();
                if !rest.is_empty() {
                    o.command = Some(rest.join(" "));
                }
            }
            s if s.starts_with('-') => return Err(format!("{s}: unknown option\n{USAGE}")),
            s if o.target.is_empty() => o.target = s.into(),
            // `connect host ls -l` without `--`, as ssh takes it.
            s => {
                let rest: Vec<&str> = std::iter::once(s)
                    .chain(it.by_ref().map(String::as_str))
                    .collect();
                o.command = Some(rest.join(" "));
            }
        }
    }
    if o.target.is_empty() {
        return Err(USAGE.into());
    }
    Ok(o)
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    ok.then(|| String::from_utf8_lossy(&buf[..end]).into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "A computer".into())
}

fn window_size() -> (u16, u16) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_row > 0 {
        (ws.ws_row, ws.ws_col)
    } else {
        (24, 80)
    }
}

static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_winch(_: libc::c_int) {
    RESIZED.store(true, Ordering::Relaxed);
}

/// The terminal in raw mode while it lives: every key goes to the box.
struct RawMode(libc::termios);

impl RawMode {
    fn enter() -> Option<Self> {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut t) } != 0 {
            return None;
        }
        let saved = t;
        unsafe {
            libc::cfmakeraw(&mut t);
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
        Some(Self(saved))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.0) };
    }
}

fn open(addrs: &[SocketAddr]) -> Result<TcpStream, String> {
    let mut last = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(a, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("{a}: {e}"),
        }
    }
    Err(format!(
        "{last}. Is Settings > Diagnostics > Debug bridge on, and the box on this network?"
    ))
}

fn connect(args: &[String]) -> Result<i32, String> {
    let o = parse_connect(args)?;
    let (host, port) = parse_target(&o.target)?;
    let target = target_key(&host, port);
    let id = identity()?;
    let config = matte_bridge::tls::client_config(&id)?;

    let addrs: Vec<SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .collect();
    let mut sock = open(&addrs)?;
    sock.set_read_timeout(Some(Duration::from_secs(10)))
        .and_then(|()| sock.set_nodelay(true))
        .map_err(|e| e.to_string())?;
    let mut conn = rustls::ClientConnection::new(config, matte_bridge::tls::server_name())
        .map_err(|e| e.to_string())?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock)
            .map_err(|e| format!("{target}: {e}"))?;
    }
    let box_key = matte_bridge::tls::peer_fingerprint(&conn).ok_or("the box showed no key")?;

    let mut known = KnownBoxes::load();
    let first = match known.get(&target) {
        Some(k) if k == box_key => false,
        Some(k) => {
            return Err(format!(
                "the box at {target} isn't the one seen before: its key was {}, it is {} now.\n\
                 If its data was erased or another box has this address, compare with its \
                 Settings > Diagnostics > Debug bridge, then: matte-bridge forget {target}",
                short(k),
                short(&box_key)
            ))
        }
        None => true,
    };
    if first {
        eprintln!(
            "{target}: first connection. The box's key is {}; Settings > Diagnostics > Debug bridge shows it.",
            short(&box_key)
        );
    }

    let terminal = o
        .terminal
        .unwrap_or(o.command.is_none() && std::io::stdin().is_terminal());
    let pty = terminal.then(|| {
        let (rows, cols) = window_size();
        Pty {
            rows,
            cols,
            term: std::env::var("TERM").unwrap_or_else(|_| "xterm".into()),
        }
    });
    let hello = Hello {
        version: wire::VERSION,
        name: o.name.clone().unwrap_or_else(hostname),
        command: o.command.clone(),
        pty: pty.clone(),
    };
    {
        let mut s = rustls::Stream::new(&mut conn, &mut sock);
        s.write_all(&wire::line(&hello)).map_err(|e| e.to_string())?;
    }
    // Long enough for the viewer to answer.
    sock.set_read_timeout(Some(Duration::from_secs(75)))
        .map_err(|e| e.to_string())?;
    loop {
        let line = wire::read_line(&mut rustls::Stream::new(&mut conn, &mut sock))
            .map_err(|e| format!("{target}: {e}"))?;
        let r: Reply = serde_json::from_slice(&line).map_err(|e| format!("{target}: {e}"))?;
        match r {
            Reply::Asking { fingerprint } => eprintln!(
                "Allow this computer on the TV: it shows its key, {fingerprint}. Waiting…"
            ),
            Reply::Allowed => break,
            Reply::Refused { reason } => {
                eprintln!("matte-bridge: {target}: {reason}");
                return Ok(1);
            }
        }
    }
    if first {
        known.set(&target, Some(&box_key))?;
    }

    if pty.is_some() {
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_winch as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            // No SA_RESTART: poll returns, and the new size is sent.
            libc::sigaction(libc::SIGWINCH, &sa, std::ptr::null_mut());
        }
    }
    let raw = pty.as_ref().and_then(|_| RawMode::enter());
    let tunnel = Tunnel::new(conn.into(), sock).map_err(|e| e.to_string())?;
    let code = pump(tunnel, pty.is_some());
    drop(raw);
    match code {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(format!("{target}: the connection ended")),
        Err(e) => Err(format!("{target}: {e}")),
    }
}

/// This side's input to the box, its output here, until the exit status
/// comes (`None`: the connection ended first).
fn pump(mut t: Tunnel, terminal: bool) -> Result<Option<i32>, String> {
    let mut stdin_open = true;
    let mut buf = vec![0u8; 32 * 1024];
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    loop {
        if RESIZED.swap(false, Ordering::Relaxed) {
            let (rows, cols) = window_size();
            t.send(&Frame::Resize { rows, cols })?;
        }
        let mut fds = vec![pollfd(
            t.fd(),
            libc::POLLIN | if t.wants_write() { libc::POLLOUT } else { 0 },
        )];
        if stdin_open && !t.wants_write() {
            fds.push(pollfd(0, libc::POLLIN));
        }
        poll(&mut fds, Duration::from_secs(1)).map_err(|e| e.to_string())?;
        if fds[0].revents != 0 {
            for f in t.read()? {
                match f {
                    Frame::Stdout(d) => {
                        out.write_all(&d).and_then(|()| out.flush()).map_err(|e| e.to_string())?
                    }
                    Frame::Stderr(d) => {
                        err.write_all(&d).and_then(|()| err.flush()).map_err(|e| e.to_string())?
                    }
                    Frame::Exit(c) => {
                        t.close();
                        return Ok(Some(c));
                    }
                    other => return Err(format!("unexpected {other:?}")),
                }
            }
            if t.closed {
                return Ok(None);
            }
        }
        if fds.len() > 1 && fds[1].revents != 0 {
            // Ready: read() returns what is there without waiting.
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                t.send(&Frame::Stdin(buf[..n as usize].to_vec()))?;
            } else if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
            {
                stdin_open = false;
                if !terminal {
                    t.send(&Frame::StdinEof)?;
                }
            }
        }
        t.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(
            parse_target("192.168.1.20").unwrap(),
            ("192.168.1.20".into(), 6574)
        );
        assert_eq!(parse_target("TV.local:22").unwrap(), ("tv.local".into(), 22));
        assert_eq!(
            parse_target("[fe80::1]:7000").unwrap(),
            ("fe80::1".into(), 7000)
        );
        assert_eq!(parse_target("fe80::1").unwrap(), ("fe80::1".into(), 6574));
        assert!(parse_target("host:x").is_err());
        assert!(parse_target(":1").is_err());
        assert_eq!(target_key("fe80::1", 6574), "[fe80::1]:6574");
    }

    #[test]
    fn connect_arguments() {
        let a = |v: &[&str]| parse_connect(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let o = a(&["tv", "--", "ls", "-l"]).unwrap();
        assert_eq!((o.target.as_str(), o.command.as_deref()), ("tv", Some("ls -l")));
        let o = a(&["-t", "tv", "top"]).unwrap();
        assert_eq!((o.terminal, o.command.as_deref()), (Some(true), Some("top")));
        let o = a(&["tv", "--name", "lab"]).unwrap();
        assert_eq!((o.name.as_deref(), o.command), (Some("lab"), None));
        assert!(a(&[]).is_err());
        assert!(a(&["-x", "tv"]).is_err());
    }
}
