use serde::{de::DeserializeOwned, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

/// Directory holding every service socket.
pub fn run_dir() -> PathBuf {
    std::env::var_os("MATTE_RUN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/matte"))
}

/// Socket path of a named service, e.g. `socket_path("netd")`.
pub fn socket_path(service: &str) -> PathBuf {
    run_dir().join(format!("{service}.sock"))
}

/// One connection to a peer. Messages are JSON documents separated by `\n`.
pub struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    line: String,
}

impl Connection {
    pub fn new(stream: UnixStream) -> io::Result<Self> {
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            line: String::new(),
        })
    }

    /// The process at the other end (SO_PEERCRED).
    pub fn peer_pid(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = unsafe {
            libc::getsockopt(
                self.writer.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        (r == 0 && cred.pid > 0).then_some(cred.pid)
    }

    /// Connect to a service socket.
    pub fn connect(service: &str) -> io::Result<Self> {
        Self::new(UnixStream::connect(socket_path(service))?)
    }

    /// Connect, waiting up to `timeout` while the service starts.
    pub fn connect_retry(service: &str, timeout: Duration) -> io::Result<Self> {
        Self::connect_wait(service, Some(timeout))
    }

    /// Connect, waiting for the service as long as `timeout` allows
    /// (`None`: as long as it takes). Not running, it is waited for asleep:
    /// inotify says when its socket is made again (`Server::bind` replaces
    /// it). Just made, the socket may not accept yet (between bind and
    /// listen): a few quick tries cover that.
    pub fn connect_wait(service: &str, timeout: Option<Duration>) -> io::Result<Self> {
        let deadline = timeout.map(|t| std::time::Instant::now() + t);
        let left = || deadline.map(|d| d.saturating_duration_since(std::time::Instant::now()));
        let path = socket_path(service);
        let dir = run_dir();
        let _ = std::fs::create_dir_all(&dir);
        let watch =
            matte_watch::DirWatch::new(&dir, matte_watch::IN_CREATE | matte_watch::IN_MOVED_TO);
        let name = path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        loop {
            // Right after a new socket appeared, try a few times.
            let mut last = None;
            for wait_ms in [0u64, 10, 30, 100] {
                std::thread::sleep(Duration::from_millis(wait_ms));
                match Self::connect(service) {
                    Ok(c) => return Ok(c),
                    Err(e) => last = Some(e),
                }
            }
            let err = last.unwrap_or_else(|| io::Error::other("no attempt"));
            if left().is_some_and(|l| l.is_zero()) {
                return Err(err);
            }
            match &watch {
                Ok(w) => {
                    // Until the socket is made again (or the time is up).
                    loop {
                        let names = w.wait(left());
                        if names.is_empty() || names.iter().any(|n| *n == name || n.is_empty()) {
                            break;
                        }
                    }
                }
                Err(_) => std::thread::sleep(
                    left().map_or(Duration::from_secs(1), |l| l.min(Duration::from_secs(1))),
                ),
            }
        }
    }

    pub fn send<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        let mut buf = serde_json::to_vec(msg).map_err(io::Error::other)?;
        buf.push(b'\n');
        self.writer.write_all(&buf)
    }

    /// Send an already encoded message (one JSON document and its `\n`).
    pub fn send_raw(&mut self, line: &[u8]) -> io::Result<()> {
        self.writer.write_all(line)
    }

    /// Receive one message. Returns `Ok(None)` when the peer closed the socket.
    pub fn recv<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        self.line.clear();
        if self.reader.read_line(&mut self.line)? == 0 {
            return Ok(None);
        }
        serde_json::from_str(self.line.trim_end())
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Send a request and wait for exactly one reply.
    pub fn call<Req: Serialize, Resp: DeserializeOwned>(&mut self, req: &Req) -> io::Result<Resp> {
        self.send(req)?;
        self.recv()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed"))
    }

    pub fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.reader.get_ref().set_read_timeout(t)
    }

    pub fn set_write_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.writer.set_write_timeout(t)
    }

    /// Close both directions: the peer sees the end of the stream and a
    /// write blocked on this socket returns.
    pub(crate) fn shutdown(&self) {
        let _ = self.writer.shutdown(std::net::Shutdown::Both);
    }

    /// A second handle on the same socket, for a writer thread.
    pub fn try_clone(&self) -> io::Result<Self> {
        Self::new(self.writer.try_clone()?)
    }
}

/// A listening service socket.
pub struct Server {
    listener: UnixListener,
    path: PathBuf,
}

impl Server {
    /// Bind `<run_dir>/<service>.sock`, replacing a stale socket from a
    /// previous run of the same service.
    pub fn bind(service: &str) -> io::Result<Self> {
        let path = socket_path(service);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        Ok(Self { listener, path })
    }

    /// Accept connections forever, handling each on its own thread.
    pub fn serve<F>(self, handler: F) -> !
    where
        F: Fn(Connection) + Send + Sync + Clone + 'static,
    {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let handler = handler.clone();
                    // `thread::spawn` panics when no thread can be made (and
                    // panics abort in release builds, PID 1 included): the
                    // connection is closed instead and the peer can retry.
                    let spawned =
                        std::thread::Builder::new().spawn(move || match Connection::new(stream) {
                            Ok(conn) => handler(conn),
                            Err(e) => log::warn!("connection setup failed: {e}"),
                        });
                    if let Err(e) = spawned {
                        log::warn!("no thread for a new connection: {e}");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                Err(e) => {
                    log::warn!("accept failed: {e}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{NetRequest, NetResponse, NetStatus};

    #[test]
    fn round_trip_over_socket() {
        let dir = std::env::temp_dir().join(format!("matte-ipc-test-{}", std::process::id()));
        std::env::set_var("MATTE_RUN_DIR", &dir);
        let server = Server::bind("echo").unwrap();
        std::thread::spawn(move || {
            server.serve(|mut c| {
                while let Ok(Some(req)) = c.recv::<NetRequest>() {
                    if let NetRequest::Status = req {
                        c.send(&NetResponse::Status(NetStatus::default())).unwrap()
                    }
                }
            })
        });
        let mut c = Connection::connect_retry("echo", Duration::from_secs(2)).unwrap();
        let resp: NetResponse = c.call(&NetRequest::Status).unwrap();
        assert!(matches!(resp, NetResponse::Status(s) if s.interfaces.is_empty()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
