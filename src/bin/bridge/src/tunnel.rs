//! A TLS connection past its opening lines, driven by `poll`: frames in,
//! frames out, without a thread per direction.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, RawFd};
use std::time::Duration;

use crate::wire::{Decoder, Frame};

pub struct Tunnel {
    conn: rustls::Connection,
    sock: TcpStream,
    decoder: Decoder,
    /// The other side closed its end.
    pub closed: bool,
}

impl Tunnel {
    /// From a connection whose handshake and opening lines are done; the
    /// socket becomes nonblocking.
    pub fn new(mut conn: rustls::Connection, sock: TcpStream) -> io::Result<Self> {
        sock.set_nonblocking(true)?;
        // Backpressure is the caller's: it reads its own side only while
        // nothing waits for the socket (`wants_write`).
        conn.set_buffer_limit(None);
        Ok(Self {
            conn,
            sock,
            decoder: Decoder::default(),
            closed: false,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.sock.as_raw_fd()
    }

    /// Encrypted bytes wait for the socket: poll it for writing, and read
    /// no more from the local side until they are gone.
    pub fn wants_write(&self) -> bool {
        self.conn.wants_write()
    }

    /// What the socket has now, as the frames it completes. `closed` is
    /// set once the other side is gone.
    pub fn read(&mut self) -> Result<Vec<Frame>, String> {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut more = true;
            match self.conn.read_tls(&mut self.sock) {
                Ok(0) => {
                    self.closed = true;
                    more = false;
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => more = false,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.to_string()),
            }
            self.conn
                .process_new_packets()
                .map_err(|e| e.to_string())?;
            loop {
                match self.conn.reader().read(&mut buf) {
                    Ok(0) => {
                        self.closed = true;
                        break;
                    }
                    Ok(n) => self.decoder.push(&buf[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        self.closed = true;
                        break;
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
            if !more || self.closed {
                break;
            }
        }
        let mut frames = Vec::new();
        while let Some(f) = self.decoder.frame()? {
            frames.push(f);
        }
        Ok(frames)
    }

    /// Queue a frame; `flush` sends it.
    pub fn send(&mut self, f: &Frame) -> Result<(), String> {
        self.conn
            .writer()
            .write_all(&f.encode())
            .map_err(|e| e.to_string())
    }

    /// Send what the socket takes now.
    pub fn flush(&mut self) -> Result<(), String> {
        while self.conn.wants_write() {
            match self.conn.write_tls(&mut self.sock) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    /// Send everything queued and say goodbye, waiting at most a few
    /// seconds for a peer that doesn't read.
    pub fn close(mut self) {
        self.conn.send_close_notify();
        let _ = self.sock.set_nonblocking(false);
        let _ = self.sock.set_write_timeout(Some(Duration::from_secs(3)));
        while self.conn.wants_write() {
            if self.conn.write_tls(&mut self.sock).is_err() {
                break;
            }
        }
        let _ = self.sock.shutdown(std::net::Shutdown::Write);
    }
}

/// `poll(2)`, an interruption being no error (the caller looks again).
pub fn poll(fds: &mut [libc::pollfd], timeout: Duration) -> io::Result<()> {
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
        for f in fds.iter_mut() {
            f.revents = 0;
        }
    }
    Ok(())
}

pub fn pollfd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

/// Read what a nonblocking fd has: `None` at its end (or EIO: a terminal
/// whose other side is gone).
pub fn read_fd(fd: RawFd, buf: &mut [u8]) -> io::Result<Option<usize>> {
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            return Ok(Some(n as usize));
        }
        if n == 0 {
            return Ok(None);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) => return Ok(Some(0)),
            Some(libc::EIO) => return Ok(None),
            _ => return Err(e),
        }
    }
}

/// Write what a nonblocking fd takes now; how much it took.
pub fn write_fd(fd: RawFd, data: &[u8]) -> io::Result<usize> {
    loop {
        let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) => return Ok(0),
            _ => return Err(e),
        }
    }
}

pub fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
