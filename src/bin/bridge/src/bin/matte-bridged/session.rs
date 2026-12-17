//! One computer's connection: the TLS handshake, its Hello, the viewer's
//! answer (unless it is allowed always), then its shell until either side
//! ends.

use std::io::Write;
use std::net::{IpAddr, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use matte_bridge::keys::short;
use matte_bridge::tunnel::{poll, pollfd, read_fd, write_fd, Tunnel};
use matte_bridge::wire::{self, Frame, Hello, Reply};
use matte_ipc::{BridgeAsk, BridgeSession};

use crate::child::Child;
use crate::state::{now, Asking, Session, Shared};

/// How long the viewer has to answer.
pub const ASK_FOR: Duration = Duration::from_secs(60);
/// The handshake and the Hello: a computer that says nothing is dropped.
const OPENING: Duration = Duration::from_secs(10);
/// Input taken from the computer before the shell has read it: the
/// computer's socket isn't read past this.
const MAX_PENDING_INPUT: usize = 1 << 20;

pub fn run(
    shared: Arc<Shared>,
    config: Arc<rustls::ServerConfig>,
    sock: TcpStream,
) -> Result<(), String> {
    let peer = sock.peer_addr().map_err(|e| e.to_string())?;
    let ip = canonical(peer.ip());
    sock.set_read_timeout(Some(OPENING))
        .and_then(|()| sock.set_write_timeout(Some(OPENING)))
        .and_then(|()| sock.set_nodelay(true))
        .map_err(|e| e.to_string())?;
    let mut sock = sock;
    let mut conn = rustls::ServerConnection::new(config).map_err(|e| e.to_string())?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock)
            .map_err(|e| format!("{ip}: handshake: {e}"))?;
    }
    let fingerprint =
        matte_bridge::tls::peer_fingerprint(&conn).ok_or(format!("{ip}: no key"))?;
    let line = wire::read_line(&mut rustls::Stream::new(&mut conn, &mut sock))
        .map_err(|e| format!("{ip}: hello: {e}"))?;
    let hello: Hello =
        serde_json::from_slice(&line).map_err(|e| format!("{ip}: hello: {e}"))?;
    let name = clean_name(&hello.name);

    let refuse = |conn: &mut rustls::ServerConnection, sock: &mut TcpStream, why: String| {
        log::info!("{name} ({ip}): refused: {why}");
        let _ = reply(conn, sock, &Reply::Refused { reason: why });
        Ok(())
    };
    if hello.version != wire::VERSION {
        return refuse(
            &mut conn,
            &mut sock,
            format!(
                "this TV speaks version {} of the bridge, this computer {}: use the matte-bridge of the TV's version",
                wire::VERSION,
                hello.version
            ),
        );
    }

    // Allowed always, asked about now, or refused at once.
    let id = {
        let mut s = shared.lock();
        if !s.enabled {
            drop(s);
            return refuse(&mut conn, &mut sock, "the debug bridge was turned off".into());
        }
        if s.remembered(&fingerprint) {
            s.seen(&fingerprint, &name);
            None
        } else if let Some(wait) = s.refused_wait(ip) {
            drop(s);
            return refuse(
                &mut conn,
                &mut sock,
                format!("not allowed on the TV a moment ago; try again in {wait} s"),
            );
        } else if s.asking.is_some() {
            drop(s);
            return refuse(
                &mut conn,
                &mut sock,
                "the TV is asking about another computer; try again in a minute".into(),
            );
        } else {
            let id = s.next_id();
            s.asking = Some(Asking {
                ask: BridgeAsk {
                    id,
                    name: name.clone(),
                    address: ip.to_string(),
                    fingerprint: short(&fingerprint),
                },
                answer: None,
            });
            shared.publish(&s);
            Some(id)
        }
    };
    if let Some(id) = id {
        log::info!("{name} ({ip}): asking the viewer");
        let _ = reply(
            &mut conn,
            &mut sock,
            &Reply::Asking {
                fingerprint: short(&fingerprint),
            },
        );
        let answer = wait_for_answer(&shared, id, &sock);
        let mut s = shared.lock();
        if s.asking.as_ref().is_some_and(|a| a.ask.id == id) {
            s.asking = None;
        }
        match answer {
            Some((true, remember)) if s.enabled => {
                if remember {
                    s.remember(&fingerprint, &name);
                }
                shared.publish(&s);
            }
            Some(_) => {
                s.refused(ip);
                shared.publish(&s);
                drop(s);
                return refuse(&mut conn, &mut sock, "not allowed on the TV".into());
            }
            None => {
                s.refused(ip);
                shared.publish(&s);
                drop(s);
                return refuse(&mut conn, &mut sock, "nobody answered on the TV".into());
            }
        }
    }

    let home = shared.lock().dir.join("home");
    let _ = std::fs::create_dir_all(&home);
    let child = match Child::spawn(&hello, &home) {
        Ok(c) => c,
        Err(e) => return refuse(&mut conn, &mut sock, format!("can't start {}: {e}", crate::child::SHELL)),
    };
    reply(&mut conn, &mut sock, &Reply::Allowed)?;
    log::info!(
        "{name} ({ip}): {}",
        hello.command.as_deref().unwrap_or("interactive shell")
    );

    let stop = Arc::new(AtomicBool::new(false));
    let sid = {
        let mut s = shared.lock();
        let sid = s.next_id();
        s.sessions.push(Session {
            id: sid,
            info: BridgeSession {
                name: name.clone(),
                address: ip.to_string(),
                fingerprint: fingerprint.clone(),
                since: now(),
            },
            stop: stop.clone(),
        });
        shared.publish(&s);
        sid
    };
    let tunnel = Tunnel::new(conn.into(), sock).map_err(|e| e.to_string());
    let r = tunnel.and_then(|t| pump(t, child, &stop));
    let mut s = shared.lock();
    s.sessions.retain(|x| x.id != sid);
    shared.publish(&s);
    log::info!("{name} ({ip}): ended");
    r
}

fn reply(conn: &mut rustls::ServerConnection, sock: &mut TcpStream, r: &Reply) -> Result<(), String> {
    rustls::Stream::new(conn, sock)
        .write_all(&wire::line(r))
        .map_err(|e| e.to_string())
}

/// An IPv4 address the dual-stack socket gave as `::ffff:a.b.c.d`, as
/// people write it.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// What the TV shows of the computer's name: printable, short.
pub fn clean_name(name: &str) -> String {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    if n.is_empty() {
        "A computer".into()
    } else {
        n
    }
}

/// The viewer's (allow, remember), or `None`: nobody answered in time, or
/// the computer gave up (it closed the connection) meanwhile.
fn wait_for_answer(shared: &Shared, id: u64, sock: &TcpStream) -> Option<(bool, bool)> {
    let until = Instant::now() + ASK_FOR;
    while Instant::now() < until {
        if let Some(a) = shared.lock().asking.as_ref().filter(|a| a.ask.id == id) {
            if let Some(answer) = a.answer {
                return Some(answer);
            }
        } else {
            // Taken away (the bridge turned off).
            return Some((false, false));
        }
        let mut fds = [pollfd(
            sock.as_raw_fd(),
            libc::POLLIN | libc::POLLRDHUP,
        )];
        let _ = poll(&mut fds, Duration::from_millis(200));
        if fds[0].revents & (libc::POLLRDHUP | libc::POLLHUP | libc::POLLERR) != 0 {
            return None;
        }
        if fds[0].revents & libc::POLLIN != 0 {
            // A computer doesn't send before it is allowed.
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    None
}

/// The shell's input and output through the tunnel, until it exits (its
/// status goes to the computer), the computer goes, or `stop`.
fn pump(mut t: Tunnel, mut child: Child, stop: &AtomicBool) -> Result<(), String> {
    let r = pump_loop(&mut t, &mut child, stop);
    if let Err(e) = &r {
        log::warn!("session: {e}");
    }
    child.end();
    t.close();
    r
}

fn pump_loop(t: &mut Tunnel, child: &mut Child, stop: &AtomicBool) -> Result<(), String> {
    let mut pending: Vec<u8> = Vec::new();
    let mut input_eof = false;
    let mut buf = vec![0u8; 32 * 1024];
    let send = |t: &mut Tunnel, err: bool, d: &[u8]| {
        t.send(&if err {
            Frame::Stderr(d.to_vec())
        } else {
            Frame::Stdout(d.to_vec())
        })
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        // The socket, the shell's input, its outputs, its pidfd.
        let mut fds = Vec::with_capacity(5);
        let mut sock_ev = 0;
        if pending.len() < MAX_PENDING_INPUT {
            sock_ev |= libc::POLLIN;
        }
        if t.wants_write() {
            sock_ev |= libc::POLLOUT;
        }
        fds.push(pollfd(t.fd(), sock_ev));
        let input_at = match child.input.as_ref() {
            Some(fd) if !pending.is_empty() => {
                fds.push(pollfd(fd.as_raw_fd(), libc::POLLOUT));
                Some(fds.len() - 1)
            }
            _ => None,
        };
        let outputs_at = fds.len();
        // Nothing more is read from the shell while the computer is
        // behind.
        if !t.wants_write() {
            for (fd, _) in &child.outputs {
                fds.push(pollfd(fd.as_raw_fd(), libc::POLLIN));
            }
        }
        let polled_outputs = fds.len() - outputs_at;
        let pid_at = child.pidfd.as_ref().map(|fd| {
            fds.push(pollfd(fd.as_raw_fd(), libc::POLLIN));
            fds.len() - 1
        });
        // Without a pidfd, its exit is looked for at every turn.
        let wait = if pid_at.is_some() { 1000 } else { 100 };
        poll(&mut fds, Duration::from_millis(wait)).map_err(|e| e.to_string())?;

        if fds[0].revents != 0 {
            for f in t.read()? {
                match f {
                    Frame::Stdin(d) => pending.extend_from_slice(&d),
                    Frame::StdinEof => input_eof = true,
                    Frame::Resize { rows, cols } => child.resize(rows, cols),
                    other => return Err(format!("unexpected {other:?}")),
                }
            }
            if t.closed {
                return Ok(());
            }
        }
        if let (Some(i), Some(fd)) = (input_at, child.input.as_ref()) {
            if fds[i].revents != 0 {
                match write_fd(fd.as_raw_fd(), &pending) {
                    Ok(n) => {
                        pending.drain(..n);
                    }
                    // The shell closed its input: it gets no more.
                    Err(_) => pending.clear(),
                }
            }
        }
        // Piped input ends once all of it is written (on a terminal, ^D
        // is typed).
        if input_eof && pending.is_empty() && !child.is_pty() {
            child.input = None;
        }
        let mut gone = vec![];
        for k in 0..polled_outputs {
            if fds[outputs_at + k].revents == 0 {
                continue;
            }
            let (fd, err) = &child.outputs[k];
            match read_fd(fd.as_raw_fd(), &mut buf) {
                Ok(Some(0)) => {}
                Ok(Some(n)) => send(t, *err, &buf[..n])?,
                Ok(None) | Err(_) => gone.push(k),
            }
        }
        for k in gone.into_iter().rev() {
            child.outputs.remove(k);
        }
        if pid_at.is_none_or(|i| fds[i].revents != 0) {
            if let Some(code) = child.exited() {
                // What it printed last, then its status.
                for (fd, err) in &child.outputs {
                    while let Ok(Some(n)) = read_fd(fd.as_raw_fd(), &mut buf) {
                        if n == 0 {
                            break;
                        }
                        send(t, *err, &buf[..n])?;
                    }
                }
                t.send(&Frame::Exit(code))?;
                return Ok(());
            }
        }
        t.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  laptop\u{7}  "), "laptop");
        assert_eq!(clean_name("\n\t"), "A computer");
        assert_eq!(clean_name(&"é".repeat(50)).chars().count(), 40);
    }

    #[test]
    fn mapped_addresses_read_as_ipv4() {
        let ip: IpAddr = "::ffff:192.168.1.20".parse().unwrap();
        assert_eq!(canonical(ip).to_string(), "192.168.1.20");
        let ip: IpAddr = "fe80::1".parse().unwrap();
        assert_eq!(canonical(ip), ip);
    }
}
