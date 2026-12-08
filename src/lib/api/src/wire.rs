//! The Varlink wire protocol on a Unix stream socket: JSON objects ended
//! by a NUL byte, file descriptors beside the message they belong to
//! (SCM_RIGHTS on the sendmsg that carries its first byte).
//!
//! Every bound is enforced here, so a peer can't make either side hold
//! more than [`MAX_MESSAGE`] bytes of one message, [`MAX_FDS`] fds per
//! message or [`MAX_QUEUED`] messages it hasn't read yet. Past any of
//! them the connection is unusable ([`Error::Limit`]) and should be
//! dropped.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub const MAX_MESSAGE: usize = 64 * 1024;
pub const MAX_FDS: usize = 8;
pub const MAX_QUEUED: usize = 16;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The peer closed the connection.
    Closed,
    /// A bound was crossed: drop the connection.
    Limit(&'static str),
    /// Not a Varlink message.
    Protocol(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Closed => write!(f, "the connection was closed"),
            Error::Limit(e) => write!(f, "limit crossed: {e}"),
            Error::Protocol(e) => write!(f, "protocol error: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

/// One message and the fds that came with it.
#[derive(Debug)]
pub struct Message {
    pub json: serde_json::Value,
    pub fds: Vec<OwnedFd>,
}

pub struct Connection {
    stream: UnixStream,
    /// Bytes read and not yet parsed; `base` is the stream offset of the
    /// first one.
    buf: Vec<u8>,
    base: u64,
    /// Fds received, with the stream offset of the message they belong to.
    fds: VecDeque<(u64, Vec<OwnedFd>)>,
    /// The last byte read was a NUL (or nothing was read yet): the next
    /// byte starts a message.
    at_start: bool,
}

impl Connection {
    pub fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
            base: 0,
            fds: VecDeque::new(),
            at_start: true,
        }
    }

    pub fn connect(path: &std::path::Path) -> Result<Self, Error> {
        Ok(Self::new(UnixStream::connect(path)?))
    }

    pub fn stream(&self) -> &UnixStream {
        &self.stream
    }

    pub fn set_timeouts(
        &self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> Result<(), Error> {
        self.stream.set_read_timeout(read)?;
        self.stream.set_write_timeout(write)?;
        Ok(())
    }

    /// The peer's uid and pid (SO_PEERCRED), as the kernel recorded them
    /// when it connected.
    pub fn peer(&self) -> Result<(u32, i32), Error> {
        peer_cred(self.stream.as_fd())
    }

    /// Send one message with its fds.
    pub fn send(&mut self, json: &serde_json::Value, fds: &[BorrowedFd]) -> Result<(), Error> {
        if fds.len() > MAX_FDS {
            return Err(Error::Limit("too many fds to send"));
        }
        let mut bytes = serde_json::to_vec(json).map_err(|e| Error::Protocol(e.to_string()))?;
        if bytes.len() >= MAX_MESSAGE {
            return Err(Error::Limit("message too large to send"));
        }
        bytes.push(0);
        let raw: Vec<RawFd> = fds.iter().map(|f| f.as_raw_fd()).collect();
        let mut sent = send_with_fds(self.stream.as_raw_fd(), &bytes, &raw)?;
        while sent < bytes.len() {
            sent += send_with_fds(self.stream.as_raw_fd(), &bytes[sent..], &[])?;
        }
        Ok(())
    }

    /// The next message, blocking (up to the read timeout).
    pub fn recv(&mut self) -> Result<Message, Error> {
        loop {
            if let Some(m) = self.take()? {
                return Ok(m);
            }
            self.fill()?;
        }
    }

    /// A message already read, if a whole one is buffered.
    fn take(&mut self) -> Result<Option<Message>, Error> {
        let Some(end) = self.buf.iter().position(|b| *b == 0) else {
            if self.buf.len() >= MAX_MESSAGE {
                return Err(Error::Limit("message too large"));
            }
            return Ok(None);
        };
        if end >= MAX_MESSAGE {
            return Err(Error::Limit("message too large"));
        }
        let start = self.base;
        let stop = self.base + end as u64 + 1;
        let json = serde_json::from_slice(&self.buf[..end])
            .map_err(|e| Error::Protocol(format!("not JSON: {e}")))?;
        self.buf.drain(..=end);
        self.base = stop;
        let mut fds = Vec::new();
        while let Some((off, _)) = self.fds.front() {
            if *off >= stop {
                break;
            }
            let (off, v) = self.fds.pop_front().unwrap_or_default();
            if off == start {
                fds.extend(v);
            }
            // Fds not sent with a message's first byte (a hostile peer):
            // dropped, which closes them.
        }
        if fds.len() > MAX_FDS {
            return Err(Error::Limit("too many fds with one message"));
        }
        Ok(Some(Message { json, fds }))
    }

    fn fill(&mut self) -> Result<(), Error> {
        let queued = self.buf.iter().filter(|b| **b == 0).count();
        if queued >= MAX_QUEUED {
            return Err(Error::Limit("too many messages queued"));
        }
        if self.buf.len() > MAX_MESSAGE * MAX_QUEUED {
            return Err(Error::Limit("too much queued"));
        }
        let mut chunk = vec![0u8; 16 * 1024];
        let at = self.base + self.buf.len() as u64;
        let (n, fds) = recv_with_fds(self.stream.as_raw_fd(), &mut chunk)?;
        if !fds.is_empty() {
            if self.fds.iter().map(|(_, v)| v.len()).sum::<usize>() + fds.len()
                > MAX_FDS * MAX_QUEUED
            {
                return Err(Error::Limit("too many fds queued"));
            }
            // Linux glues a send without fds in front of one with fds into
            // one read, and stops after the one with fds. Senders attach
            // fds to a message's first byte, so they belong to the last
            // message that starts in this chunk.
            let data = &chunk[..n];
            let mut owner = if self.at_start { Some(at) } else { None };
            for (i, b) in data.iter().enumerate() {
                if *b == 0 && i + 1 < n {
                    owner = Some(at + i as u64 + 1);
                }
            }
            match owner {
                Some(o) => self.fds.push_back((o, fds)),
                None => drop(fds),
            }
        }
        if n == 0 {
            return Err(Error::Closed);
        }
        self.at_start = chunk[n - 1] == 0;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(())
    }
}

pub fn peer_cred(fd: BorrowedFd) -> Result<(u32, i32), Error> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok((cred.uid, cred.pid))
}

const CMSG_SPACE: usize = 64; // room for MAX_FDS + 1 ints (16 + 36 bytes), aligned

fn send_with_fds(fd: RawFd, bytes: &[u8], fds: &[RawFd]) -> Result<usize, Error> {
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr() as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    let mut cmsg = [0u64; CMSG_SPACE / 8];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        let len = std::mem::size_of_val(fds) as u32;
        msg.msg_control = cmsg.as_mut_ptr().cast();
        msg.msg_controllen = unsafe { libc::CMSG_SPACE(len) } as _;
        unsafe {
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(len) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr(),
                libc::CMSG_DATA(c).cast::<RawFd>(),
                fds.len(),
            );
        }
    }
    loop {
        let n = unsafe { libc::sendmsg(fd, &msg, libc::MSG_NOSIGNAL) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e.into());
        }
    }
}

fn recv_with_fds(fd: RawFd, buf: &mut [u8]) -> Result<(usize, Vec<OwnedFd>), Error> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    let mut cmsg = [0u64; CMSG_SPACE / 8];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg.as_mut_ptr().cast();
    msg.msg_controllen = CMSG_SPACE as _;
    let n = loop {
        let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 {
            break n as usize;
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e.into());
        }
    };
    let mut fds = Vec::new();
    unsafe {
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(c).cast::<RawFd>();
                let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize)
                    / std::mem::size_of::<RawFd>();
                for i in 0..count {
                    // Owned at once, so they are closed whatever happens.
                    fds.push(OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i))));
                }
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
    }
    // More fds than room: the kernel closed the rest. Refuse the peer.
    if msg.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(Error::Limit("too many fds in one send"));
    }
    Ok((n, fds))
}
