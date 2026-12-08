//! Audio CDs (decision 0042). They have no filesystem: a table of tracks,
//! and sound read in sectors of 1/75 s. All through the kernel's CD-ROM
//! driver (ioctls), no library.
//!
//! A track is named by a URI, `cdda:///dev/sr0?track=3` ([`Location`]):
//! what an app hands the player. Its bytes are given as a WAV file
//! ([`Reader`]), which any demuxer reads and seeks in exactly.

mod text;

pub use text::CdText;

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Bytes of sound in a sector: 588 stereo samples of 16 bits.
pub const SECTOR: usize = 2352;
/// Sectors a second.
pub const RATE: u32 = 75;
/// Sectors read at once (a third of a second, under 64 KiB: what USB
/// bridges take).
const CHUNK: u32 = 25;
/// Sectors in a row that can't be read before the track is given up on.
const MAX_BAD: u32 = 2 * RATE;
/// On a CD with a data session after the music, what lies between them
/// (lead-out, lead-in and pre-gap): not the last track's sound.
const SESSION_GAP: u32 = 11_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    /// As printed on the sleeve: from 1.
    pub number: u8,
    /// First sector, and how many.
    pub start: u32,
    pub sectors: u32,
}

impl Track {
    pub fn duration_ms(&self) -> u64 {
        self.sectors as u64 * 1000 / RATE as u64
    }
}

/// An audio CD's tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toc {
    /// The audio ones, in order.
    pub tracks: Vec<Track>,
    /// Where the music ends.
    pub end: u32,
}

impl Toc {
    /// From the drive's table: (number, first sector, audio) in order, and
    /// the lead-out.
    pub fn from_entries(entries: &[(u8, u32, bool)], leadout: u32) -> Toc {
        let mut tracks = Vec::new();
        let mut end = 0;
        for (i, &(number, start, audio)) in entries.iter().enumerate() {
            if !audio {
                continue;
            }
            let next = match entries.get(i + 1) {
                Some(&(_, at, true)) => at,
                // A data session of its own (an "enhanced" CD).
                Some(&(_, at, false)) if at >= start + SESSION_GAP => at - SESSION_GAP,
                Some(&(_, at, false)) => at,
                None => leadout,
            };
            tracks.push(Track {
                number,
                start,
                sectors: next.saturating_sub(start),
            });
            end = next;
        }
        Toc { tracks, end }
    }

    pub fn duration_ms(&self) -> u64 {
        self.tracks.iter().map(Track::duration_ms).sum()
    }

    pub fn track(&self, number: u8) -> Option<&Track> {
        self.tracks.iter().find(|t| t.number == number)
    }
}

// ----------------------------------------------------------------- drive --

const CDROMREADTOCHDR: u32 = 0x5305;
const CDROMREADTOCENTRY: u32 = 0x5306;
const CDROMREADAUDIO: u32 = 0x530e;
const CDROM_SELECT_SPEED: u32 = 0x5322;
const CDROM_DISC_STATUS: u32 = 0x5327;
const SG_IO: u32 = 0x2285;
const CDS_AUDIO: i32 = 100;
const CDS_MIXED: i32 = 105;
const CDROM_LBA: u8 = 1;
const LEADOUT: u8 = 0xAA;

/// `struct cdrom_tocentry`.
#[repr(C)]
#[derive(Default)]
struct TocEntry {
    track: u8,
    /// ADR in the low four bits, control in the high ones.
    adr_ctrl: u8,
    format: u8,
    lba: i32,
    datamode: u8,
}

/// `struct cdrom_read_audio`.
#[repr(C)]
struct ReadAudio {
    lba: i32,
    format: u8,
    nframes: i32,
    buf: *mut u8,
}

/// `struct sg_io_hdr`.
#[repr(C)]
struct SgIo {
    interface_id: i32,
    direction: i32,
    cmd_len: u8,
    mx_sb_len: u8,
    iovec_count: u16,
    dxfer_len: u32,
    dxferp: *mut u8,
    cmdp: *const u8,
    sbp: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    usr_ptr: *mut u8,
    status: u8,
    masked_status: u8,
    msg_status: u8,
    sb_len_wr: u8,
    host_status: u16,
    driver_status: u16,
    resid: i32,
    duration: u32,
    info: u32,
}

/// An optical drive.
pub struct Drive(File);

impl Drive {
    /// Without waiting for a disc, and without locking the tray: the
    /// drive's own button keeps working.
    pub fn open(dev: &Path) -> io::Result<Drive> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(dev)
            .map(Drive)
    }

    /// # Safety
    /// `arg` is what `request` takes.
    unsafe fn ioctl<T>(&self, request: u32, arg: *mut T) -> io::Result<i32> {
        let r = libc::ioctl(self.0.as_raw_fd(), request as _, arg);
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(r)
        }
    }

    /// The disc in it has music (some have data too).
    pub fn has_audio(&self) -> bool {
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), CDROM_DISC_STATUS as _, 0) };
        r == CDS_AUDIO || r == CDS_MIXED
    }

    pub fn toc(&self) -> io::Result<Toc> {
        let mut range = [0u8; 2];
        unsafe { self.ioctl(CDROMREADTOCHDR, range.as_mut_ptr())? };
        let entry = |track: u8| -> io::Result<(u32, bool)> {
            let mut e = TocEntry {
                track,
                format: CDROM_LBA,
                ..Default::default()
            };
            unsafe { self.ioctl(CDROMREADTOCENTRY, &mut e)? };
            Ok((e.lba.max(0) as u32, (e.adr_ctrl >> 4) & 4 == 0))
        };
        let mut entries = Vec::new();
        for n in range[0].max(1)..=range[1].min(99) {
            let (start, audio) = entry(n)?;
            entries.push((n, start, audio));
        }
        Ok(Toc::from_entries(&entries, entry(LEADOUT)?.0))
    }

    /// What the disc says it is; most say nothing.
    pub fn text(&self) -> Option<CdText> {
        // READ TOC/PMA/ATIP, format 5: CD-Text. Its first two bytes say how
        // long it is.
        let read = |len: usize| -> io::Result<Vec<u8>> {
            let mut buf = vec![0u8; len];
            let cmd = [0x43, 0, 5, 0, 0, 0, 0, (len >> 8) as u8, len as u8, 0];
            let mut sense = [0u8; 32];
            let mut h: SgIo = unsafe { std::mem::zeroed() };
            h.interface_id = 'S' as i32;
            h.direction = -3; // SG_DXFER_FROM_DEV
            h.cmd_len = cmd.len() as u8;
            h.cmdp = cmd.as_ptr();
            h.dxfer_len = len as u32;
            h.dxferp = buf.as_mut_ptr();
            h.mx_sb_len = sense.len() as u8;
            h.sbp = sense.as_mut_ptr();
            h.timeout = 10_000;
            unsafe { self.ioctl(SG_IO, &mut h)? };
            if h.status != 0 || h.host_status != 0 || h.driver_status != 0 {
                return Err(io::Error::other("the drive has no CD-Text"));
            }
            buf.truncate(len - (h.resid.max(0) as usize).min(len));
            Ok(buf)
        };
        let head = read(4).ok()?;
        let len = u16::from_be_bytes([*head.first()?, *head.get(1)?]) as usize + 2;
        if len <= 4 {
            return None;
        }
        CdText::parse(read(len.min(0xFFFF)).ok()?.get(4..)?)
    }

    /// Read gently: eight times the speed it plays at is plenty, and quiet.
    fn slow_down(&self) {
        unsafe { libc::ioctl(self.0.as_raw_fd(), CDROM_SELECT_SPEED as _, 8) };
    }
}

/// Where sectors come from: a drive, or a test.
pub trait Sectors: Send {
    /// Fill `buf` (whole sectors) from sector `lba` on.
    fn read_sectors(&mut self, lba: u32, buf: &mut [u8]) -> io::Result<()>;
}

impl Sectors for Drive {
    fn read_sectors(&mut self, lba: u32, buf: &mut [u8]) -> io::Result<()> {
        let mut r = ReadAudio {
            lba: lba as i32,
            format: CDROM_LBA,
            nframes: (buf.len() / SECTOR) as i32,
            buf: buf.as_mut_ptr(),
        };
        unsafe { self.ioctl(CDROMREADAUDIO, &mut r) }.map(|_| ())
    }
}

// -------------------------------------------------------------- location --

/// A CD's track: what the player is asked to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub device: PathBuf,
    pub track: u8,
}

impl Location {
    /// `cdda:///dev/sr0?track=3`.
    pub fn uri(&self) -> String {
        format!("cdda://{}?track={}", self.device.display(), self.track)
    }

    /// A CD track's URI, or None for any other. Only an optical drive's
    /// device is one.
    pub fn parse(uri: &str) -> Option<Location> {
        let (device, query) = uri.strip_prefix("cdda://")?.split_once('?')?;
        let n = device.strip_prefix("/dev/sr")?;
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Location {
            device: device.into(),
            track: query.strip_prefix("track=")?.parse().ok()?,
        })
    }
}

// ---------------------------------------------------------------- reader --

const HEADER: usize = 44;

/// The header of a WAV file with `data` bytes of a CD's sound.
fn wav_header(data: u32) -> [u8; HEADER] {
    let mut h = [0; HEADER];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data + 36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&2u16.to_le_bytes());
    h[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    h[28..32].copy_from_slice(&176_400u32.to_le_bytes());
    h[32..34].copy_from_slice(&4u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// A track's sound, as a WAV file. A sector the drive can't read after a
/// few tries (a scratch) is silent; a disc that is gone is an error.
pub struct Reader {
    from: Box<dyn Sectors>,
    track: Track,
    header: [u8; HEADER],
    pos: u64,
    /// Sectors read last, from this one of the track on.
    chunk: Vec<u8>,
    chunk_at: u32,
    /// Sectors in a row that couldn't be read.
    bad: u32,
}

impl Reader {
    pub fn open(at: &Location) -> Result<Reader, String> {
        let drive = Drive::open(&at.device).map_err(|e| format!("the CD can't be read: {e}"))?;
        let toc = drive
            .toc()
            .map_err(|e| format!("the CD can't be read: {e}"))?;
        let track = *toc
            .track(at.track)
            .ok_or_else(|| format!("this CD has no track {}", at.track))?;
        drive.slow_down();
        Ok(Self::new(Box::new(drive), track))
    }

    pub fn new(from: Box<dyn Sectors>, track: Track) -> Reader {
        Reader {
            from,
            header: wav_header(track.sectors * SECTOR as u32),
            track,
            pos: 0,
            chunk: Vec::new(),
            chunk_at: 0,
            bad: 0,
        }
    }

    pub fn size(&self) -> u64 {
        HEADER as u64 + self.track.sectors as u64 * SECTOR as u64
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    pub fn seek(&mut self, pos: u64) {
        self.pos = pos.min(self.size());
    }

    /// 0 at the end.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        if self.pos >= self.size() || buf.is_empty() {
            return Ok(0);
        }
        let from = if self.pos < HEADER as u64 {
            &self.header[self.pos as usize..]
        } else {
            let at = self.pos - HEADER as u64;
            let sector = (at / SECTOR as u64) as u32;
            let have = (self.chunk.len() / SECTOR) as u32;
            if !(self.chunk_at..self.chunk_at + have).contains(&sector) {
                self.fill(sector)?;
            }
            &self.chunk[(at - self.chunk_at as u64 * SECTOR as u64) as usize..]
        };
        let n = from.len().min(buf.len());
        buf[..n].copy_from_slice(&from[..n]);
        self.pos += n as u64;
        Ok(n)
    }

    /// Read the sectors from `sector` of the track on.
    fn fill(&mut self, sector: u32) -> Result<(), String> {
        let n = CHUNK.min(self.track.sectors - sector);
        let lba = self.track.start + sector;
        self.chunk.clear();
        self.chunk.resize(n as usize * SECTOR, 0);
        self.chunk_at = sector;
        for _ in 0..2 {
            match self.from.read_sectors(lba, &mut self.chunk) {
                Ok(()) => {
                    self.bad = 0;
                    return Ok(());
                }
                Err(e) if gone(&e) => return Err(self.lost("the CD was taken out")),
                Err(_) => {}
            }
        }
        // One by one: only what can't be read is lost.
        let mut silent = 0;
        for i in 0..n {
            let at = i as usize * SECTOR;
            let one = &mut self.chunk[at..at + SECTOR];
            let mut r = Ok(());
            for _ in 0..3 {
                r = self.from.read_sectors(lba + i, one);
                if r.is_ok() {
                    break;
                }
            }
            match r {
                Ok(()) => self.bad = 0,
                Err(e) if gone(&e) => return Err(self.lost("the CD was taken out")),
                Err(_) => {
                    one.fill(0);
                    silent += 1;
                    self.bad += 1;
                    if self.bad > MAX_BAD {
                        return Err(self.lost("the CD is too damaged here"));
                    }
                }
            }
        }
        if silent > 0 {
            log::warn!("cd: {silent} sectors can't be read near {lba}: silent");
        }
        Ok(())
    }

    /// Nothing read is kept after a failure.
    fn lost(&mut self, why: &str) -> String {
        self.chunk.clear();
        why.into()
    }
}

/// No disc, or no drive, any more.
fn gone(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOMEDIUM | libc::ENODEV | libc::ENXIO)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_structures() {
        assert_eq!(std::mem::size_of::<TocEntry>(), 12);
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<ReadAudio>(), 24);
            assert_eq!(std::mem::size_of::<SgIo>(), 88);
        }
    }

    #[test]
    fn tracks_end_where_the_next_starts() {
        let t = Toc::from_entries(&[(1, 0, true), (2, 15_213, true)], 32_164);
        assert_eq!(t.tracks[0].sectors, 15_213);
        assert_eq!(t.tracks[1].sectors, 16_951);
        assert_eq!(t.tracks[0].duration_ms(), 202_840);
        assert_eq!(t.end, 32_164);
        // An enhanced CD: the data session isn't the last track's.
        let t = Toc::from_entries(&[(1, 0, true), (2, 31_400, false)], 60_000);
        assert_eq!(t.tracks.len(), 1);
        assert_eq!((t.tracks[0].sectors, t.end), (20_000, 20_000));
        // A mixed CD: its data first (a game).
        let t = Toc::from_entries(&[(1, 0, false), (2, 9_000, true)], 10_000);
        assert_eq!(t.track(2).unwrap().sectors, 1_000);
        assert!(t.track(1).is_none());
    }

    #[test]
    fn uris_go_both_ways_and_name_optical_drives_only() {
        let l = Location {
            device: "/dev/sr0".into(),
            track: 3,
        };
        assert_eq!(l.uri(), "cdda:///dev/sr0?track=3");
        assert_eq!(Location::parse(&l.uri()), Some(l));
        for bad in [
            "cdda:///dev/sda?track=1",
            "cdda:///dev/sr0/../sda?track=1",
            "cdda:///dev/sr?track=1",
            "cdda:///dev/sr0",
            "file:///dev/sr0?track=1",
        ] {
            assert_eq!(Location::parse(bad), None, "{bad}");
        }
    }

    /// Each sector full of its own number; `bad` ones can't be read.
    struct Fake {
        bad: Vec<u32>,
        gone: bool,
    }

    impl Sectors for Fake {
        fn read_sectors(&mut self, lba: u32, buf: &mut [u8]) -> io::Result<()> {
            if self.gone {
                return Err(io::Error::from_raw_os_error(libc::ENOMEDIUM));
            }
            for (i, s) in buf.chunks_mut(SECTOR).enumerate() {
                let n = lba + i as u32;
                if self.bad.contains(&n) {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                s.fill(n as u8);
            }
            Ok(())
        }
    }

    fn reader(sectors: u32, bad: Vec<u32>) -> Reader {
        let track = Track {
            number: 1,
            start: 100,
            sectors,
        };
        Reader::new(Box::new(Fake { bad, gone: false }), track)
    }

    fn all(r: &mut Reader) -> Result<Vec<u8>, String> {
        let (mut out, mut buf) = (Vec::new(), [0; 5000]);
        loop {
            match r.read(&mut buf)? {
                0 => return Ok(out),
                n => out.extend_from_slice(&buf[..n]),
            }
        }
    }

    #[test]
    fn a_track_reads_as_a_wav_file_and_seeks_to_the_byte() {
        let mut r = reader(60, vec![]);
        let wav = all(&mut r).unwrap();
        assert_eq!(wav.len() as u64, r.size());
        assert_eq!(&wav[..4], b"RIFF");
        for i in 0..60 {
            assert_eq!(wav[HEADER + i * SECTOR], 100 + i as u8);
        }
        for at in [0usize, 10, HEADER, HEADER + 7 * SECTOR + 5, wav.len() - 1] {
            r.seek(at as u64);
            assert_eq!(all(&mut r).unwrap(), wav[at..], "from {at}");
        }
    }

    #[test]
    fn a_scratch_is_silent_and_the_rest_plays() {
        let wav = all(&mut reader(60, vec![130])).unwrap();
        let first = |i: usize| wav[HEADER + i * SECTOR];
        assert_eq!((first(29), first(30), first(31)), (129, 0, 131));
    }

    #[test]
    fn a_ruined_or_removed_disc_is_an_error() {
        assert!(all(&mut reader(1000, (100..1100).collect())).is_err());
        let mut r = reader(60, vec![]);
        r.from = Box::new(Fake {
            bad: vec![],
            gone: true,
        });
        assert_eq!(all(&mut r).unwrap_err(), "the CD was taken out");
    }
}
