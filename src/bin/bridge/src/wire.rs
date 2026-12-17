//! What goes through the TLS connection.
//!
//! The computer opens with a [`Hello`] (one JSON line); the box answers
//! with [`Reply`] lines: `asking` while the viewer is asked, then
//! `allowed` or `refused`. After `allowed`, both sides send frames: a kind
//! byte, a big-endian u32 length, the payload.

use serde::{Deserialize, Serialize};

/// Bumped when the frames change: a box refuses a version it doesn't
/// speak, with a reason the computer prints.
pub const VERSION: u32 = 1;

/// Longest Hello or Reply line.
pub const MAX_LINE: usize = 8 * 1024;
/// Largest frame payload either side sends or accepts.
pub const MAX_FRAME: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub version: u32,
    /// The computer's name, shown on the TV (its hostname).
    pub name: String,
    /// Run this with `sh -c`; `None`: an interactive shell.
    #[serde(default)]
    pub command: Option<String>,
    /// A terminal for it, the computer's size and type; `None`: pipes.
    #[serde(default)]
    pub pty: Option<Pty>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pty {
    pub rows: u16,
    pub cols: u16,
    pub term: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Reply {
    /// The TV asks the viewer; `fingerprint` is the computer's key as the
    /// TV shows it.
    Asking { fingerprint: String },
    Allowed,
    Refused { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// Computer to box: what was typed or piped in.
    Stdin(Vec<u8>),
    /// Computer to box: its input ended (a pipe, not a terminal).
    StdinEof,
    /// Computer to box: its terminal's new size.
    Resize { rows: u16, cols: u16 },
    /// Box to computer.
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// Box to computer, last: the exit status (128 + n for signal n).
    Exit(i32),
}

const STDIN: u8 = 0;
const STDIN_EOF: u8 = 1;
const RESIZE: u8 = 2;
const STDOUT: u8 = 0x10;
const STDERR: u8 = 0x11;
const EXIT: u8 = 0x12;

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let (kind, payload): (u8, std::borrow::Cow<[u8]>) = match self {
            Frame::Stdin(d) => (STDIN, d.into()),
            Frame::StdinEof => (STDIN_EOF, (&[][..]).into()),
            Frame::Resize { rows, cols } => {
                let mut p = rows.to_be_bytes().to_vec();
                p.extend_from_slice(&cols.to_be_bytes());
                (RESIZE, p.into())
            }
            Frame::Stdout(d) => (STDOUT, d.into()),
            Frame::Stderr(d) => (STDERR, d.into()),
            Frame::Exit(c) => (EXIT, c.to_be_bytes().to_vec().into()),
        };
        let mut out = Vec::with_capacity(5 + payload.len());
        out.push(kind);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&payload);
        out
    }

    fn decode(kind: u8, p: &[u8]) -> Result<Frame, String> {
        Ok(match (kind, p.len()) {
            (STDIN, _) => Frame::Stdin(p.to_vec()),
            (STDIN_EOF, 0) => Frame::StdinEof,
            (RESIZE, 4) => Frame::Resize {
                rows: u16::from_be_bytes([p[0], p[1]]),
                cols: u16::from_be_bytes([p[2], p[3]]),
            },
            (STDOUT, _) => Frame::Stdout(p.to_vec()),
            (STDERR, _) => Frame::Stderr(p.to_vec()),
            (EXIT, 4) => Frame::Exit(i32::from_be_bytes([p[0], p[1], p[2], p[3]])),
            _ => return Err(format!("bad frame (kind {kind}, {} bytes)", p.len())),
        })
    }
}

/// Frames out of a byte stream that comes in pieces.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// The next whole frame, if one is there.
    pub fn frame(&mut self) -> Result<Option<Frame>, String> {
        if self.buf.len() < 5 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[1], self.buf[2], self.buf[3], self.buf[4]]) as usize;
        if len > MAX_FRAME {
            return Err(format!("frame too large ({len} bytes)"));
        }
        if self.buf.len() < 5 + len {
            return Ok(None);
        }
        let f = Frame::decode(self.buf[0], &self.buf[5..5 + len]);
        self.buf.drain(..5 + len);
        f.map(Some)
    }
}

/// A Hello or Reply as a line.
pub fn line<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut v = serde_json::to_vec(msg).expect("serializable");
    v.push(b'\n');
    v
}

/// Read one line (without its `\n`), byte by byte: nothing after it is
/// taken from `r`.
pub fn read_line(r: &mut impl std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut b = [0u8];
    loop {
        if r.read(&mut b)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if b[0] == b'\n' {
            return Ok(out);
        }
        if out.len() >= MAX_LINE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "line too long",
            ));
        }
        out.push(b[0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_in_pieces() {
        let frames = [
            Frame::Stdin(b"ls\n".to_vec()),
            Frame::StdinEof,
            Frame::Resize { rows: 50, cols: 200 },
            Frame::Stdout(vec![0; 1000]),
            Frame::Stderr(vec![]),
            Frame::Exit(-1),
            Frame::Exit(130),
        ];
        let bytes: Vec<u8> = frames.iter().flat_map(|f| f.encode()).collect();
        let mut d = Decoder::default();
        let mut got = vec![];
        // One byte at a time: every split point.
        for b in bytes {
            d.push(&[b]);
            while let Some(f) = d.frame().unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got, frames);
    }

    #[test]
    fn bad_frames_are_errors() {
        let mut d = Decoder::default();
        d.push(&[9, 0, 0, 0, 0]);
        assert!(d.frame().is_err());
        let mut d = Decoder::default();
        d.push(&[STDOUT, 0xff, 0xff, 0xff, 0xff]);
        assert!(d.frame().is_err());
        let mut d = Decoder::default();
        d.push(&[RESIZE, 0, 0, 0, 1, 7]);
        assert!(d.frame().is_err());
    }

    #[test]
    fn hello_and_replies() {
        let h: Hello = serde_json::from_str(r#"{"version":1,"name":"laptop"}"#).unwrap();
        assert_eq!((h.command, h.pty), (None, None));
        assert_eq!(
            String::from_utf8(line(&Reply::Allowed)).unwrap(),
            "{\"type\":\"allowed\"}\n"
        );
        let mut r: &[u8] = b"{\"a\":1}\nrest";
        assert_eq!(read_line(&mut r).unwrap(), b"{\"a\":1}");
        assert_eq!(r, b"rest");
        let long = vec![b'x'; MAX_LINE + 1];
        assert!(read_line(&mut &long[..]).is_err());
    }
}
