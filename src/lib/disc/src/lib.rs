//! DVD-Video and Blu-ray discs, read from the folder their filesystem is
//! mounted on (devd mounts them like any drive): what titles a disc has,
//! and a title's bytes as one stream the player's FFmpeg demuxes (MPEG-PS
//! for a DVD, M2TS for a Blu-ray). No menus: a title is played as it is.
//!
//! Behind a small C layer over libdvdread and libbluray. Copy protection is
//! theirs to undo: libdvdread loads libdvdcss, libbluray loads libaacs and
//! libbdplus, at run time, when the system has them (Matte doesn't ship
//! them). Without them, a protected disc is listed with `encrypted` set,
//! and isn't played.
//!
//! A title is named by a URI, `dvd:///run/media/sr0?title=1` or
//! `bluray:///run/media/sr0?title=800` ([`Location`]): what an app hands
//! the player.

use std::ffi::{c_char, c_int, CString};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dvd,
    Bluray,
}

impl Kind {
    /// As the viewer reads it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Dvd => "DVD",
            Kind::Bluray => "Blu-ray",
        }
    }

    /// Its URIs' scheme.
    pub fn scheme(self) -> &'static str {
        match self {
            Kind::Dvd => "dvd",
            Kind::Bluray => "bluray",
        }
    }

    /// The container a title's bytes are, for FFmpeg.
    pub fn format(self) -> &'static str {
        match self {
            Kind::Dvd => "mpeg",
            Kind::Bluray => "mpegts",
        }
    }

    fn raw(self) -> c_int {
        match self {
            Kind::Dvd => 1,
            Kind::Bluray => 2,
        }
    }
}

/// An entry of `dir` named `name`, whatever its case (an ISO 9660 mount
/// may show names in lower case).
fn child(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .map(|e| e.path())
}

/// What kind of video disc the filesystem at `root` is, if one: a Blu-ray
/// has `BDMV/index.bdmv`, a DVD `VIDEO_TS/VIDEO_TS.IFO`. A copy of a disc
/// on a USB drive counts too.
pub fn detect(root: &Path) -> Option<Kind> {
    if child(root, "BDMV")
        .and_then(|d| child(&d, "index.bdmv"))
        .is_some()
    {
        return Some(Kind::Bluray);
    }
    if child(root, "VIDEO_TS")
        .and_then(|d| child(&d, "VIDEO_TS.IFO"))
        .is_some()
    {
        return Some(Kind::Dvd);
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    /// What FFmpeg calls it (AVStream.id): a Blu-ray's PID, a DVD's
    /// sub-stream.
    pub id: i32,
    pub audio: bool,
    /// ISO 639: two letters on a DVD, three on a Blu-ray.
    pub language: Option<String>,
    pub codec: String,
    pub channels: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    /// DVD: the title number. Blu-ray: the playlist number.
    pub id: u32,
    pub duration_ms: u64,
    /// Where each chapter starts, in ms from the title's start.
    pub chapters_ms: Vec<u64>,
    pub angles: u32,
    pub streams: Vec<Stream>,
    /// A DVD's subpicture colours (0xRRGGBB).
    pub palette: Option<[u32; 16]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disc {
    pub kind: Kind,
    /// The disc's own name for itself (a Blu-ray's metadata), if any.
    pub name: Option<String>,
    /// Copy protected, and nothing on the system undoes it.
    pub encrypted: bool,
    /// In the disc's order.
    pub titles: Vec<Title>,
    /// The one most likely the film: the longest on a DVD, libbluray's
    /// pick on a Blu-ray.
    pub main: Option<usize>,
}

// ------------------------------------------------------------------- FFI --

#[repr(C)]
struct RawInfo {
    encrypted: c_int,
    title_count: c_int,
    main_title: c_int,
    name: [c_char; 256],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawTitle {
    id: c_int,
    duration_ms: i64,
    chapters: c_int,
    angles: c_int,
    streams: c_int,
    has_palette: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawStream {
    id: c_int,
    kind: c_int,
    lang: [c_char; 4],
    codec: [c_char; 16],
    channels: c_int,
}

#[allow(non_camel_case_types)]
type tdisc = std::ffi::c_void;
#[allow(non_camel_case_types)]
type tdisc_reader = std::ffi::c_void;

extern "C" {
    fn tdisc_open(root: *const c_char, kind: c_int, err: *mut c_char, len: c_int) -> *mut tdisc;
    fn tdisc_close(d: *mut tdisc);
    fn tdisc_info(d: *mut tdisc, out: *mut RawInfo);
    fn tdisc_title(d: *mut tdisc, index: c_int, out: *mut RawTitle) -> c_int;
    fn tdisc_title_chapters(d: *mut tdisc, index: c_int, out: *mut i64, max: c_int) -> c_int;
    fn tdisc_title_streams(d: *mut tdisc, index: c_int, out: *mut RawStream, max: c_int) -> c_int;
    fn tdisc_title_palette(d: *mut tdisc, index: c_int, out: *mut u32) -> c_int;
    fn tdisc_reader_open(
        root: *const c_char,
        kind: c_int,
        id: c_int,
        err: *mut c_char,
        len: c_int,
    ) -> *mut tdisc_reader;
    fn tdisc_reader_close(r: *mut tdisc_reader);
    fn tdisc_reader_read(r: *mut tdisc_reader, buf: *mut u8, len: c_int) -> c_int;
    fn tdisc_reader_seek(r: *mut tdisc_reader, pos: i64) -> c_int;
    fn tdisc_reader_size(r: *mut tdisc_reader) -> i64;
}

fn cstr(b: &[c_char]) -> String {
    let bytes: Vec<u8> = b
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn path_c(p: &Path) -> Result<CString, String> {
    CString::new(p.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())
}

impl Disc {
    /// Read what is on the disc mounted at `root`. Takes a moment on a real
    /// drive (it spins up): not on a UI thread.
    pub fn open(root: &Path, kind: Kind) -> Result<Disc, String> {
        let root = path_c(root)?;
        let mut err = [0 as c_char; 256];
        let d = unsafe {
            tdisc_open(
                root.as_ptr(),
                kind.raw(),
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if d.is_null() {
            return Err(cstr(&err));
        }
        let mut info: RawInfo = unsafe { std::mem::zeroed() };
        unsafe { tdisc_info(d, &mut info) };
        let mut titles = Vec::new();
        for i in 0..info.title_count {
            let mut t: RawTitle = unsafe { std::mem::zeroed() };
            if unsafe { tdisc_title(d, i, &mut t) } < 0 {
                continue;
            }
            let mut chapters = vec![0i64; t.chapters.max(0) as usize];
            let n = unsafe {
                tdisc_title_chapters(d, i, chapters.as_mut_ptr(), chapters.len() as c_int)
            };
            chapters.truncate(n.max(0) as usize);
            let mut raw: Vec<RawStream> =
                vec![unsafe { std::mem::zeroed() }; t.streams.max(0) as usize];
            let n = unsafe { tdisc_title_streams(d, i, raw.as_mut_ptr(), raw.len() as c_int) };
            raw.truncate(n.max(0) as usize);
            let mut palette = [0u32; 16];
            let has_palette = t.has_palette != 0
                && unsafe { tdisc_title_palette(d, i, palette.as_mut_ptr()) } == 0;
            titles.push(Title {
                id: t.id.max(0) as u32,
                duration_ms: t.duration_ms.max(0) as u64,
                chapters_ms: chapters.into_iter().map(|c| c.max(0) as u64).collect(),
                angles: t.angles.max(1) as u32,
                streams: raw
                    .iter()
                    .map(|s| Stream {
                        id: s.id,
                        audio: s.kind == 1,
                        language: Some(cstr(&s.lang)).filter(|l| !l.is_empty()),
                        codec: cstr(&s.codec),
                        channels: s.channels.max(0) as u32,
                    })
                    .collect(),
                palette: has_palette.then_some(palette),
            });
        }
        unsafe { tdisc_close(d) };
        let name = cstr(&info.name);
        Ok(Disc {
            kind,
            name: (!name.trim().is_empty()).then(|| name.trim().to_string()),
            encrypted: info.encrypted != 0,
            main: usize::try_from(info.main_title)
                .ok()
                .filter(|&m| m < titles.len()),
            titles,
        })
    }

    pub fn main_title(&self) -> Option<&Title> {
        self.main.and_then(|m| self.titles.get(m))
    }
}

// --------------------------------------------------------------- location --

/// A title of a disc: what the player is asked to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub kind: Kind,
    /// Where the disc is mounted.
    pub root: PathBuf,
    pub title: u32,
}

fn escape(path: &Path) -> String {
    let mut s = String::new();
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

fn unescape(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

impl Location {
    /// `dvd:///run/media/sr0?title=1`, `bluray:///run/media/sr0?title=800`.
    pub fn uri(&self) -> String {
        format!(
            "{}://{}?title={}",
            self.kind.scheme(),
            escape(&self.root),
            self.title
        )
    }

    /// A disc URI, or None for any other.
    pub fn parse(uri: &str) -> Option<Location> {
        let (scheme, rest) = uri.split_once("://")?;
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "dvd" => Kind::Dvd,
            "bluray" => Kind::Bluray,
            _ => return None,
        };
        let (path, query) = rest.split_once('?')?;
        let title = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("title="))?
            .parse()
            .ok()?;
        if !path.starts_with('/') {
            return None;
        }
        let root = PathBuf::from(String::from_utf8(unescape(path)?).ok()?);
        Some(Location { kind, root, title })
    }
}

// ---------------------------------------------------------------- reader --

/// A title's bytes, as one stream: a DVD's cells, a Blu-ray's clips, one
/// after the other.
pub struct Reader {
    r: *mut tdisc_reader,
    pos: u64,
    size: u64,
}

// The C side has no thread affinity; one owner at a time.
unsafe impl Send for Reader {}

impl Reader {
    pub fn open(at: &Location) -> Result<Reader, String> {
        let root = path_c(&at.root)?;
        let mut err = [0 as c_char; 256];
        let id = c_int::try_from(at.title).map_err(|e| e.to_string())?;
        let r = unsafe {
            tdisc_reader_open(
                root.as_ptr(),
                at.kind.raw(),
                id,
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if r.is_null() {
            return Err(cstr(&err));
        }
        let size = unsafe { tdisc_reader_size(r) }.max(0) as u64;
        Ok(Reader { r, pos: 0, size })
    }

    /// 0 at the end.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let len = buf.len().min(c_int::MAX as usize) as c_int;
        let n = unsafe { tdisc_reader_read(self.r, buf.as_mut_ptr(), len) };
        if n < 0 {
            return Err("the disc can't be read here".into());
        }
        self.pos += n as u64;
        Ok(n as usize)
    }

    pub fn seek(&mut self, pos: u64) -> bool {
        let pos = pos.min(self.size);
        let ok = unsafe { tdisc_reader_seek(self.r, pos as i64) } == 0;
        if ok {
            self.pos = pos;
        }
        ok
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    pub fn size(&self) -> u64 {
        self.size
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { tdisc_reader_close(self.r) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_go_both_ways() {
        let l = Location {
            kind: Kind::Bluray,
            root: "/run/media/sr0".into(),
            title: 800,
        };
        assert_eq!(l.uri(), "bluray:///run/media/sr0?title=800");
        assert_eq!(Location::parse(&l.uri()), Some(l));
        let l = Location {
            kind: Kind::Dvd,
            root: "/run/media/My Disc".into(),
            title: 1,
        };
        assert_eq!(l.uri(), "dvd:///run/media/My%20Disc?title=1");
        assert_eq!(Location::parse(&l.uri()), Some(l));
    }

    #[test]
    fn other_uris_are_not_discs() {
        assert_eq!(Location::parse("file:///run/media/sda1/a.mkv"), None);
        assert_eq!(Location::parse("dvd:///run/media/sr0"), None);
        assert_eq!(Location::parse("bluray://sr0?title=1"), None);
    }

    #[test]
    fn detects_disc_layouts_whatever_the_case() {
        let dir = std::env::temp_dir().join(format!("matte-disc-{}", std::process::id()));
        let bd = dir.join("bd/BDMV");
        let dvd = dir.join("dvd/video_ts");
        std::fs::create_dir_all(&bd).unwrap();
        std::fs::create_dir_all(&dvd).unwrap();
        std::fs::write(bd.join("index.bdmv"), b"INDX0200").unwrap();
        std::fs::write(dvd.join("video_ts.ifo"), b"DVDVIDEO-VMG").unwrap();
        assert_eq!(detect(&dir.join("bd")), Some(Kind::Bluray));
        assert_eq!(detect(&dir.join("dvd")), Some(Kind::Dvd));
        assert_eq!(detect(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
