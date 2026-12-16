//! Decoded video frames, shared between the player (writes them) and the
//! shell (shows them).
//!
//! The player decodes and scales frames to the screen's size into slots of
//! shared memory (a memfd, which the shell opens through
//! `/proc/<player>/fd/<n>`: no filesystem size limit, freed when both let
//! go), each with its presentation time. The shell owns the display: at every refresh it asks [`Ring::pick`]
//! which frame is due by the media clock, also kept here, and shows it
//! under the UI. So the player decides *what* the frames are, the shell
//! *when* each is on screen, both against one clock.
//!
//! Slot hand-off is lock free: a slot is FREE (the player may fill it),
//! WRITING (the player is), READY (waiting for its time) or SHOWN (on
//! screen; the shell frees it when the next one replaces it). A seek bumps
//! the generation: frames of an older one are never shown.
//!
//! A ring holds one of two kinds of frames ([`Kind`]): pixels at the
//! screen's size, or, for a display plane, references to the decoder's
//! own GPU surfaces (DMA-BUFs listed in the ring's surface table, opened by
//! the shell with `pidfd_getfd`) and where each picture goes on the screen.
//! Nothing is copied then; a plane frame stays SHOWN until the screen has
//! flipped past it ([`Ring::release_shown_except`]), as the GPU reads it
//! until then. Its subtitles, which can't be drawn into it, are a layer of
//! their own: one of the ring's subtitle buffers (screen-sized, premultiplied
//! ARGB8888), named by the frame with the rows they cover. A buffer is only
//! drawn into while no frame names it.
//!
//! A pixel frame may instead be left in Y'CbCr for the shell's GPU to
//! convert and tone-map ([`YuvPixels`], decision 0044): HDR for an SDR
//! screen decoded in software, or copied out of a decoder the GPU can't
//! import from. Its subtitles are a layer then, as a plane frame's.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

const MAGIC: u32 = 0x7476_6635; // "tvf5"
pub const MAX_SLOTS: usize = 16;
/// Surfaces a plane ring can list (the decoder's pool).
pub const MAX_SURFACES: usize = 64;

/// What a ring's slots hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The picture at the screen's size, BGRX (XRGB2101010 in HDR), or
    /// XV30 Y'CbCr for the shell's GPU ([`Ring::yuv_pixels`]).
    Pixels,
    /// A GPU surface for a display plane, and where it goes.
    Planes,
}

/// A decoder surface shared as DMA-BUFs: the fd in the player of the
/// buffer each plane is in (planes of one buffer share it; -1 past
/// `planes`), size, DRM format and modifier, and its planes' offsets and
/// pitches.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Surface {
    pub fds: [i32; 4],
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub planes: u32,
    pub offsets: [u32; 4],
    pub pitches: [u32; 4],
}

/// The YCbCr matrix of a plane frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Bt601,
    Bt709,
    Bt2020,
}

/// A frame on a display plane: the picture (x, y, w, h) in surface
/// `surface` of the table, onto `dst` (x, y, w, h) of the screen, and its
/// subtitles: subtitle buffer `buffer`, on rows `rows` (start, end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneFrame {
    pub surface: u32,
    pub src: [u32; 4],
    pub dst: (i32, i32, u32, u32),
    pub encoding: Encoding,
    pub full_range: bool,
    pub subtitles: Option<SubtitleLayer>,
    /// HDR the shell tone-maps for an SDR screen (decision 0044): transfer
    /// (1 PQ, 2 HLG), curve (0 Natural, 1 Bright, 2 Filmic, 3 Reference)
    /// and the content's peak in nits. None: shown as it is.
    pub hdr: Option<(u8, u8, u32)>,
}

/// A pixel frame left in Y'CbCr for the shell's GPU: XV30 (packed 10-bit
/// 4:4:4; Cb in the low bits, then Y, then Cr) at the screen's size, the
/// picture at `dst` (x, y, w, h), the bars black; its matrix and range, the
/// HDR to tone-map (transfer, curve, peak as [`PlaneFrame::hdr`]) and its
/// subtitles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YuvPixels {
    pub dst: (i32, i32, u32, u32),
    pub encoding: Encoding,
    pub full_range: bool,
    pub subtitles: Option<SubtitleLayer>,
    pub hdr: (u8, u8, u32),
}

/// Subtitles shown with a plane frame: which subtitle buffer, which rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleLayer {
    pub buffer: u32,
    pub rows: (u32, u32),
}

const FREE: u32 = 0;
const WRITING: u32 = 1;
const READY: u32 = 2;
const SHOWN: u32 = 3;

#[repr(C)]
struct Slot {
    state: AtomicU32,
    _pad: u32,
    pts_ns: AtomicI64,
    generation: AtomicU64,
    _pad2: u64,
    // Plane rings: the frame (written while WRITING, read once READY).
    surface: u32,
    src: [u32; 4],
    dst: [i32; 4],
    encoding: u32,
    full_range: u32,
    /// Subtitle buffer + 1 (0: none) and the rows it covers.
    sub: u32,
    sub_rows: [u32; 2],
    /// HDR for the shell to tone-map: transfer (0 none), curve, peak.
    hdr: [u32; 3],
    /// Pixel rings: 1 if the slot's pixels are Y'CbCr ([`YuvPixels`]).
    yuv: u32,
}

#[repr(C)]
struct Header {
    magic: u32,
    /// 0 pixels, 1 planes.
    kind: u32,
    width: u32,
    height: u32,
    stride: u32,
    slots: u32,
    data_offset: u64,
    frame_size: u64,
    /// Seqlock over the clock fields: odd while being written.
    clock_seq: AtomicU64,
    media_ns: AtomicI64,
    mono_ns: AtomicI64,
    /// 1 playing, 0 paused.
    rate: AtomicI64,
    generation: AtomicU64,
    slot: [Slot; MAX_SLOTS],
    /// Plane rings: the surface table. `table_gen` changes when the
    /// decoder's surfaces do; entries below `table_len` are valid.
    table_gen: AtomicU64,
    table_len: AtomicU32,
    /// 1: a realtime stream (`Ring::set_realtime`).
    realtime: AtomicU32,
    table: [Surface; MAX_SURFACES],
    /// Subtitle buffers (after the frames).
    subs: u32,
    _pad4: u32,
    sub_size: u64,
}

/// CLOCK_MONOTONIC in nanoseconds: the time base both processes share.
pub fn mono_ns() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec * 1_000_000_000 + ts.tv_nsec
}

/// The media clock: media time `media_ns` at monotonic time `mono_ns`,
/// advancing at `rate` (1 playing, 0 paused).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPoint {
    pub media_ns: i64,
    pub mono_ns: i64,
    pub rate: i64,
}

impl ClockPoint {
    pub fn at(&self, mono: i64) -> i64 {
        self.media_ns + (mono - self.mono_ns) * self.rate
    }
}

/// What the shell should do at this refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Show slot `slot` (a new frame); `dropped` frames were never shown
    /// because they came too late.
    Show { slot: usize, dropped: u32 },
    /// Keep what is on screen.
    Keep,
}

pub struct Ring {
    _file: File,
    path: PathBuf,
    ptr: *mut u8,
    len: usize,
}

// The mapping is shared memory accessed through atomics.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

impl Ring {
    fn header(&self) -> &Header {
        unsafe { &*(self.ptr as *const Header) }
    }

    fn map(file: &File, len: usize) -> io::Result<*mut u8> {
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(p as *mut u8)
    }

    /// The player: a new ring of `slots` frames of width x height (BGRX).
    /// Others open it at [`Ring::path`].
    pub fn create(width: u32, height: u32, slots: usize) -> io::Result<Self> {
        Self::create_kind(Kind::Pixels, width, height, slots)
    }

    /// The player: a new ring of `slots` plane frames for a width x height
    /// screen (no pixels in it).
    pub fn create_planes(width: u32, height: u32, slots: usize) -> io::Result<Self> {
        Self::create_kind(Kind::Planes, width, height, slots)
    }

    fn create_kind(kind: Kind, width: u32, height: u32, slots: usize) -> io::Result<Self> {
        let slots = slots.clamp(2, MAX_SLOTS);
        let stride = width as usize * 4;
        let frame_size = if kind == Kind::Pixels {
            stride * height as usize
        } else {
            0
        };
        // One subtitle buffer more than frames can name: one is always free.
        // Pages are only used where something is drawn (in a pixel ring,
        // only for Y'CbCr frames).
        let (subs, sub_size) = (slots + 1, (stride * height as usize).next_multiple_of(4096));
        let data_offset = std::mem::size_of::<Header>().next_multiple_of(4096);
        let len = data_offset + frame_size * slots + sub_size * subs;
        let fd = unsafe { libc::memfd_create(c"matte-video".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
        file.set_len(len as u64)?;
        let ptr = Self::map(&file, len)?;
        unsafe {
            let h = &mut *(ptr as *mut Header);
            h.width = width;
            h.height = height;
            h.stride = stride as u32;
            h.slots = slots as u32;
            h.data_offset = data_offset as u64;
            h.frame_size = frame_size as u64;
            h.kind = (kind == Kind::Planes) as u32;
            h.subs = subs as u32;
            h.sub_size = sub_size as u64;
            std::sync::atomic::fence(Ordering::Release);
            h.magic = MAGIC;
        }
        let path = PathBuf::from(format!("/proc/{}/fd/{fd}", std::process::id()));
        Ok(Self {
            _file: file,
            path,
            ptr,
            len,
        })
    }

    /// Where the other side opens this ring.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The shell: map the player's ring.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let len = file.metadata()?.len() as usize;
        if len < std::mem::size_of::<Header>() {
            return Err(io::Error::other("video ring too small"));
        }
        let ptr = Self::map(&file, len)?;
        let r = Self {
            _file: file,
            path: path.into(),
            ptr,
            len,
        };
        let h = r.header();
        let data = h.frame_size as usize * h.slots as usize + h.sub_size as usize * h.subs as usize;
        if h.magic != MAGIC || h.data_offset as usize + data > len {
            return Err(io::Error::other("not a video ring"));
        }
        Ok(r)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.header().width, self.header().height)
    }

    pub fn stride(&self) -> usize {
        self.header().stride as usize
    }

    pub fn slots(&self) -> usize {
        self.header().slots as usize
    }

    /// A realtime stream (decision 0066): each frame's time is when its
    /// bytes reached the player (CLOCK_MONOTONIC), and the clock runs on
    /// the monotonic clock itself, so the newest frame decoded is always
    /// due. What the shell shows minus a frame's time is its latency.
    pub fn realtime(&self) -> bool {
        self.header().realtime.load(Ordering::Relaxed) == 1
    }

    /// Mark it realtime, before the shell is told of it.
    pub fn set_realtime(&self) {
        self.header().realtime.store(1, Ordering::Relaxed);
    }

    pub fn kind(&self) -> Kind {
        if self.header().kind == 1 {
            Kind::Planes
        } else {
            Kind::Pixels
        }
    }

    /// The player's process (it owns the surfaces' fds), from the path.
    pub fn owner_pid(&self) -> Option<i32> {
        self.path
            .to_str()?
            .strip_prefix("/proc/")?
            .split('/')
            .next()?
            .parse()
            .ok()
    }

    /// Where subtitle buffer `i` starts.
    fn subtitle_offset(&self, i: usize) -> usize {
        let h = self.header();
        assert!(i < h.subs as usize);
        h.data_offset as usize + h.frame_size as usize * h.slots as usize + i * h.sub_size as usize
    }

    /// Subtitle buffer `i`, screen-sized ARGB8888.
    pub fn subtitle_buffer(&self, i: usize) -> &[u8] {
        let h = self.header();
        let off = self.subtitle_offset(i);
        unsafe { std::slice::from_raw_parts(self.ptr.add(off), h.sub_size as usize) }
    }

    /// Subtitle buffer `i`, for the player while no frame names it.
    #[allow(clippy::mut_from_ref)]
    pub fn subtitle_buffer_mut(&self, i: usize) -> &mut [u8] {
        let h = self.header();
        let off = self.subtitle_offset(i);
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), h.sub_size as usize) }
    }

    /// A subtitle buffer no frame names (waiting or shown), other than
    /// `not` (the one about to be named again).
    pub fn free_subtitle_buffer(&self, not: Option<u32>) -> Option<u32> {
        let n = self.header().subs;
        let named: Vec<u32> = (0..self.slots())
            .filter(|&i| self.slot(i).state.load(Ordering::Acquire) != FREE)
            .filter_map(|i| self.slot(i).sub.checked_sub(1))
            .collect();
        (0..n).find(|b| Some(*b) != not && !named.contains(b))
    }

    /// Slot `i`'s plane frame (plane rings, while the slot is the shell's).
    pub fn plane_frame(&self, i: usize) -> PlaneFrame {
        let s = self.slot(i);
        PlaneFrame {
            surface: s.surface,
            src: s.src,
            dst: (
                s.dst[0],
                s.dst[1],
                s.dst[2].max(0) as u32,
                s.dst[3].max(0) as u32,
            ),
            encoding: match s.encoding {
                2 => Encoding::Bt2020,
                1 => Encoding::Bt709,
                _ => Encoding::Bt601,
            },
            full_range: s.full_range != 0,
            subtitles: s.sub.checked_sub(1).map(|buffer| SubtitleLayer {
                buffer,
                rows: (s.sub_rows[0], s.sub_rows[1]),
            }),
            hdr: (s.hdr[0] != 0).then_some((s.hdr[0] as u8, s.hdr[1] as u8, s.hdr[2])),
        }
    }

    /// Slot `i`'s pixels as Y'CbCr for the GPU, if they are (pixel rings,
    /// while the slot is the shell's); None: BGRX (XRGB2101010 in HDR).
    pub fn yuv_pixels(&self, i: usize) -> Option<YuvPixels> {
        let s = self.slot(i);
        if s.yuv == 0 {
            return None;
        }
        let f = self.plane_frame(i);
        Some(YuvPixels {
            dst: f.dst,
            encoding: f.encoding,
            full_range: f.full_range,
            subtitles: f.subtitles,
            hdr: f.hdr.unwrap_or((s.hdr[0] as u8, s.hdr[1] as u8, s.hdr[2])),
        })
    }

    /// The surface table: its generation and entries.
    pub fn surfaces(&self) -> (u64, Vec<Surface>) {
        let h = self.header();
        loop {
            let g1 = h.table_gen.load(Ordering::Acquire);
            let n = (h.table_len.load(Ordering::Acquire) as usize).min(MAX_SURFACES);
            let list = h.table[..n].to_vec();
            std::sync::atomic::fence(Ordering::Acquire);
            if h.table_gen.load(Ordering::Relaxed) == g1 {
                return (g1, list);
            }
        }
    }

    fn slot(&self, i: usize) -> &Slot {
        &self.header().slot[i]
    }

    /// Slot `i`'s presentation time.
    pub fn pts_ns(&self, i: usize) -> i64 {
        self.slot(i).pts_ns.load(Ordering::Relaxed)
    }

    /// Slot `i`'s pixels.
    pub fn frame(&self, i: usize) -> &[u8] {
        let h = self.header();
        let off = h.data_offset as usize + i * h.frame_size as usize;
        unsafe { std::slice::from_raw_parts(self.ptr.add(off), h.frame_size as usize) }
    }

    /// Slot `i`'s pixels, for the player while it holds the slot (WRITING).
    #[allow(clippy::mut_from_ref)]
    pub fn frame_mut(&self, i: usize) -> &mut [u8] {
        let h = self.header();
        let off = h.data_offset as usize + i * h.frame_size as usize;
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), h.frame_size as usize) }
    }

    pub fn generation(&self) -> u64 {
        self.header().generation.load(Ordering::Acquire)
    }

    // ------------------------------------------------------------ player --

    /// A free slot to decode into, if any.
    pub fn acquire(&self) -> Option<usize> {
        (0..self.slots()).find(|&i| {
            self.slot(i)
                .state
                .compare_exchange(FREE, WRITING, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        })
    }

    /// The decoder's surfaces as they are now (`generation`: the player's
    /// count, a new one when the surfaces are new). Entries are only ever
    /// added within a generation.
    pub fn set_surfaces(&self, generation: u64, list: &[Surface]) {
        let h = self.header() as *const Header as *mut Header;
        let n = list.len().min(MAX_SURFACES);
        unsafe {
            if (*h).table_gen.load(Ordering::Relaxed) != generation {
                (*h).table_len.store(0, Ordering::Release);
                (*h).table_gen.store(generation, Ordering::Release);
            } else if (*h).table_len.load(Ordering::Relaxed) as usize >= n {
                return;
            }
            let old = (*h).table_len.load(Ordering::Relaxed) as usize;
            for (i, s) in list.iter().enumerate().take(n).skip(old) {
                std::ptr::write_volatile(std::ptr::addr_of_mut!((*h).table[i]), *s);
            }
            (*h).table_len.store(n as u32, Ordering::Release);
        }
    }

    /// Hand a filled plane slot to the shell, due at `pts_ns`.
    pub fn publish_plane(&self, i: usize, f: &PlaneFrame, pts_ns: i64, generation: u64) {
        self.describe(i, f, false);
        self.publish_described(i, pts_ns, generation);
    }

    /// Hand a slot of Y'CbCr pixels to the shell, due at `pts_ns`.
    pub fn publish_yuv(&self, i: usize, f: &YuvPixels, pts_ns: i64, generation: u64) {
        let p = PlaneFrame {
            surface: 0,
            src: [0, 0, f.dst.2, f.dst.3],
            dst: f.dst,
            encoding: f.encoding,
            full_range: f.full_range,
            subtitles: f.subtitles,
            hdr: Some(f.hdr),
        };
        self.describe(i, &p, true);
        self.publish_described(i, pts_ns, generation);
    }

    /// Write slot `i`'s description (the player holds it: WRITING).
    fn describe(&self, i: usize, f: &PlaneFrame, yuv: bool) {
        let s = self.slot(i) as *const Slot as *mut Slot;
        unsafe {
            (*s).yuv = yuv as u32;
            (*s).surface = f.surface;
            (*s).src = f.src;
            (*s).dst = [f.dst.0, f.dst.1, f.dst.2 as i32, f.dst.3 as i32];
            (*s).encoding = match f.encoding {
                Encoding::Bt601 => 0,
                Encoding::Bt709 => 1,
                Encoding::Bt2020 => 2,
            };
            (*s).full_range = f.full_range as u32;
            (*s).sub = f.subtitles.map_or(0, |l| l.buffer + 1);
            (*s).sub_rows = f.subtitles.map_or([0, 0], |l| [l.rows.0, l.rows.1]);
            (*s).hdr = f.hdr.map_or([0; 3], |(t, c, p)| [t as u32, c as u32, p]);
        }
    }

    /// Hand a filled slot of pixels (BGRX) to the shell, due at `pts_ns`.
    pub fn publish(&self, i: usize, pts_ns: i64, generation: u64) {
        let s = self.slot(i) as *const Slot as *mut Slot;
        unsafe {
            (*s).yuv = 0;
            (*s).sub = 0;
            (*s).hdr = [0; 3];
        }
        self.publish_described(i, pts_ns, generation);
    }

    fn publish_described(&self, i: usize, pts_ns: i64, generation: u64) {
        let s = self.slot(i);
        s.pts_ns.store(pts_ns, Ordering::Relaxed);
        s.generation.store(generation, Ordering::Relaxed);
        s.state.store(READY, Ordering::Release);
    }

    /// Give a slot back without showing it.
    pub fn release(&self, i: usize) {
        self.slot(i).state.store(FREE, Ordering::Release);
    }

    /// A seek: frames decoded so far will never be shown. Returns the new
    /// generation.
    pub fn flush(&self) -> u64 {
        let g = self.header().generation.fetch_add(1, Ordering::AcqRel) + 1;
        for i in 0..self.slots() {
            let _ = self.slot(i).state.compare_exchange(
                READY,
                FREE,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
        g
    }

    /// How many frames wait to be shown.
    pub fn queued(&self) -> usize {
        (0..self.slots())
            .filter(|&i| self.slot(i).state.load(Ordering::Acquire) == READY)
            .count()
    }

    pub fn set_clock(&self, c: ClockPoint) {
        let h = self.header();
        h.clock_seq.fetch_add(1, Ordering::AcqRel);
        h.media_ns.store(c.media_ns, Ordering::Relaxed);
        h.mono_ns.store(c.mono_ns, Ordering::Relaxed);
        h.rate.store(c.rate, Ordering::Relaxed);
        h.clock_seq.fetch_add(1, Ordering::AcqRel);
    }

    // ------------------------------------------------------------- shell --

    pub fn clock(&self) -> ClockPoint {
        let h = self.header();
        loop {
            let s1 = h.clock_seq.load(Ordering::Acquire);
            if !s1.is_multiple_of(2) {
                std::hint::spin_loop();
                continue;
            }
            let c = ClockPoint {
                media_ns: h.media_ns.load(Ordering::Relaxed),
                mono_ns: h.mono_ns.load(Ordering::Relaxed),
                rate: h.rate.load(Ordering::Relaxed),
            };
            // The fields must be read before the sequence is checked again
            // (a seqlock reader; on x86 this costs nothing).
            std::sync::atomic::fence(Ordering::Acquire);
            if h.clock_seq.load(Ordering::Relaxed) == s1 {
                return c;
            }
        }
    }

    /// The frame to show at media time `now_ns` (the refresh about to
    /// happen). The newest frame that is due wins; older ones that were
    /// never shown are dropped. While paused, the first frame after a seek
    /// shows even if it starts a little after the position.
    pub fn pick(&self, now_ns: i64, paused: bool) -> Pick {
        let gen = self.generation();
        let mut best: Option<(usize, i64)> = None;
        let mut earliest: Option<(usize, i64)> = None;
        for i in 0..self.slots() {
            let s = self.slot(i);
            if s.state.load(Ordering::Acquire) != READY {
                continue;
            }
            if s.generation.load(Ordering::Relaxed) != gen {
                let _ = s
                    .state
                    .compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Relaxed);
                continue;
            }
            let pts = s.pts_ns.load(Ordering::Relaxed);
            if pts <= now_ns && best.is_none_or(|b| pts > b.1) {
                best = Some((i, pts));
            }
            if earliest.is_none_or(|e| pts < e.1) {
                earliest = Some((i, pts));
            }
        }
        let shown_gen_ok = (0..self.slots()).any(|i| {
            let s = self.slot(i);
            s.state.load(Ordering::Acquire) == SHOWN && s.generation.load(Ordering::Relaxed) == gen
        });
        let chosen = match best {
            Some(b) => b,
            None if paused && !shown_gen_ok => match earliest {
                Some(e) => e,
                None => return Pick::Keep,
            },
            None => return Pick::Keep,
        };
        // Claim it first: the player may have flushed it (a seek) and even
        // be writing into it again since it was looked at.
        let c = self.slot(chosen.0);
        if c.state
            .compare_exchange(READY, SHOWN, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Pick::Keep;
        }
        if c.generation.load(Ordering::Relaxed) != self.generation() {
            c.state.store(FREE, Ordering::Release);
            return Pick::Keep;
        }
        let mut dropped = 0;
        let planes = self.kind() == Kind::Planes;
        for i in 0..self.slots() {
            if i == chosen.0 {
                continue;
            }
            let s = self.slot(i);
            match s.state.load(Ordering::Acquire) {
                // What was on screen until now. A plane frame is read by the
                // screen until the flip: freed then, see
                // `release_shown_except`.
                SHOWN if !planes => {
                    let _ =
                        s.state
                            .compare_exchange(SHOWN, FREE, Ordering::AcqRel, Ordering::Relaxed);
                }
                READY
                    if s.pts_ns.load(Ordering::Relaxed) < chosen.1
                        && s.state
                            .compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Relaxed)
                            .is_ok() =>
                {
                    dropped += 1;
                }
                _ => {}
            }
        }
        Pick::Show {
            slot: chosen.0,
            dropped,
        }
    }

    /// The screen now shows slot `keep` (the flip happened): every other
    /// shown frame is free again.
    pub fn release_shown_except(&self, keep: usize) {
        for i in (0..self.slots()).filter(|&i| i != keep) {
            let _ = self.slot(i).state.compare_exchange(
                SHOWN,
                FREE,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
    }

    /// The shell lets go of what it shows (playback ended).
    pub fn release_shown(&self) {
        for i in 0..self.slots() {
            let _ = self.slot(i).state.compare_exchange(
                SHOWN,
                FREE,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> (Ring, Ring) {
        let w = Ring::create(8, 4, 4).unwrap();
        let r = Ring::open(w.path()).unwrap();
        (w, r)
    }

    fn put(w: &Ring, pts_ms: i64, gen: u64) -> usize {
        let i = w.acquire().unwrap();
        w.frame_mut(i)[0] = pts_ms as u8;
        w.publish(i, pts_ms * 1_000_000, gen);
        i
    }

    #[test]
    fn shows_the_frame_that_is_due_and_drops_late_ones() {
        let (w, r) = ring();
        assert_eq!(r.size(), (8, 4));
        for ms in [0, 40, 80, 120] {
            put(&w, ms, 0);
        }
        assert!(w.acquire().is_none(), "all four slots taken");
        assert_eq!(r.pick(-1, false), Pick::Keep, "nothing due yet");
        let Pick::Show { slot, dropped: 0 } = r.pick(10_000_000, false) else {
            panic!()
        };
        assert_eq!(r.frame(slot)[0], 0);
        // The shell fell behind: at 100 ms, the 80 ms frame shows and 40 is dropped.
        let Pick::Show { slot, dropped } = r.pick(100_000_000, false) else {
            panic!()
        };
        assert_eq!((r.frame(slot)[0], dropped), (80, 1));
        // Shown and dropped slots are free again for the player.
        assert_eq!(w.queued(), 1);
        assert!(w.acquire().is_some() && w.acquire().is_some());
    }

    #[test]
    fn pixel_frames_may_be_ycbcr_with_subtitles_as_a_layer() {
        let (w, r) = ring();
        // Subtitle buffers come after the frames: neither overwrites the other.
        let b = w.free_subtitle_buffer(None).unwrap();
        w.subtitle_buffer_mut(b as usize).fill(0xab);
        let i = w.acquire().unwrap();
        w.frame_mut(i).fill(0x11);
        let f = YuvPixels {
            dst: (0, 1, 8, 2),
            encoding: Encoding::Bt2020,
            full_range: false,
            subtitles: Some(SubtitleLayer {
                buffer: b,
                rows: (1, 3),
            }),
            hdr: (1, 2, 1000),
        };
        w.publish_yuv(i, &f, 0, 0);
        assert_eq!(w.free_subtitle_buffer(None).map(|n| n != b), Some(true), "named");
        let Pick::Show { slot, .. } = r.pick(0, false) else {
            panic!()
        };
        assert_eq!(r.yuv_pixels(slot), Some(f));
        assert!(r.frame(slot).iter().all(|&v| v == 0x11));
        assert!(r.subtitle_buffer(b as usize).iter().all(|&v| v == 0xab));
        // The slot used again for BGRX: nothing of the Y'CbCr frame stays.
        let j = put(&w, 40, 0);
        let Pick::Show { slot, .. } = r.pick(40_000_000, false) else {
            panic!()
        };
        assert_eq!((slot, r.yuv_pixels(slot)), (j, None));
    }

    #[test]
    fn realtime_shows_the_newest_frame_at_the_next_refresh() {
        let (w, r) = ring();
        assert!(!r.realtime());
        w.set_realtime();
        assert!(r.realtime());
        // Frames are stamped with when their bytes came, the clock is the
        // monotonic clock: whatever was decoded is due.
        w.set_clock(ClockPoint {
            media_ns: 7,
            mono_ns: 7,
            rate: 1,
        });
        let now = mono_ns();
        let ms = |t: i64| (now - t * 1_000_000) / 1_000_000;
        put(&w, ms(30), 0);
        put(&w, ms(14), 0);
        put(&w, ms(2), 0);
        let c = r.clock();
        let Pick::Show { slot, dropped } = r.pick(c.at(mono_ns() + 8_000_000), false) else {
            panic!()
        };
        // The newest one, the two before never shown.
        assert_eq!((r.frame(slot)[0], dropped), (ms(2) as u8, 2));
        assert_eq!(r.pick(c.at(mono_ns()), false), Pick::Keep);
    }

    #[test]
    fn a_seek_discards_old_frames_and_paused_shows_the_first_new_one() {
        let (w, r) = ring();
        put(&w, 0, 0);
        assert!(matches!(r.pick(0, false), Pick::Show { .. }));
        put(&w, 40, 0);
        let g = w.flush();
        assert_eq!(w.queued(), 0);
        // Seeked to 5 s while paused: the first frame starts at 5.02 s.
        put(&w, 5020, g);
        let Pick::Show { slot, .. } = r.pick(5_000_000_000, true) else {
            panic!()
        };
        assert_eq!(r.frame(slot)[0], (5020 % 256) as u8);
        assert_eq!(r.pick(5_000_000_000, true), Pick::Keep);
    }

    #[test]
    fn plane_frames_stay_shown_until_the_flip_past_them() {
        let w = Ring::create_planes(1920, 1080, 4).unwrap();
        let r = Ring::open(w.path()).unwrap();
        assert_eq!(
            (r.kind(), r.owner_pid()),
            (Kind::Planes, Some(std::process::id() as i32))
        );
        let s = Surface {
            fds: [7, 7, -1, -1],
            width: 3840,
            height: 2176,
            fourcc: 1,
            modifier: 9,
            planes: 2,
            offsets: [0, 9, 0, 0],
            pitches: [7680; 4],
        };
        w.set_surfaces(1, &[s]);
        w.set_surfaces(
            1,
            &[
                s,
                Surface {
                    fds: [8, 8, -1, -1],
                    ..s
                },
            ],
        );
        assert_eq!(
            r.surfaces(),
            (
                1,
                vec![
                    s,
                    Surface {
                        fds: [8, 8, -1, -1],
                        ..s
                    }
                ]
            )
        );
        let f = PlaneFrame {
            surface: 1,
            src: [0, 0, 3840, 2160],
            dst: (0, 0, 1920, 1080),
            encoding: Encoding::Bt2020,
            full_range: false,
            subtitles: None,
            hdr: None,
        };
        for ms in [0, 40] {
            let i = w.acquire().unwrap();
            w.publish_plane(
                i,
                &PlaneFrame {
                    surface: ms as u32 / 40,
                    ..f
                },
                ms * 1_000_000,
                0,
            );
        }
        let Pick::Show { slot: a, .. } = r.pick(0, false) else {
            panic!()
        };
        assert_eq!(r.plane_frame(a), PlaneFrame { surface: 0, ..f });
        let Pick::Show { slot: b, .. } = r.pick(40_000_000, false) else {
            panic!()
        };
        assert_eq!(r.plane_frame(b).surface, 1);
        // Both are still the screen's until it has flipped to the new one.
        assert!(w.acquire().is_some() && w.acquire().is_some() && w.acquire().is_none());
        r.release_shown_except(b);
        assert!(w.acquire().is_some(), "the old one is free after the flip");
        // A new decoder: a new table.
        w.set_surfaces(
            2,
            &[Surface {
                fds: [9, 10, -1, -1],
                ..s
            }],
        );
        assert_eq!(
            r.surfaces(),
            (
                2,
                vec![Surface {
                    fds: [9, 10, -1, -1],
                    ..s
                }]
            )
        );
    }

    #[test]
    fn subtitle_buffers_are_only_drawn_into_while_no_frame_names_them() {
        let w = Ring::create_planes(64, 32, 3).unwrap();
        let r = Ring::open(w.path()).unwrap();
        let f = PlaneFrame {
            surface: 0,
            src: [0; 4],
            dst: (0, 0, 64, 32),
            encoding: Encoding::Bt709,
            full_range: false,
            subtitles: None,
            hdr: None,
        };
        // Four buffers for three frames: one is always free.
        let b = w.free_subtitle_buffer(None).unwrap();
        w.subtitle_buffer_mut(b as usize)[64 * 4 * 20] = 0xAB;
        let with = PlaneFrame {
            subtitles: Some(SubtitleLayer {
                buffer: b,
                rows: (20, 30),
            }),
            ..f
        };
        for ms in [0, 40, 80] {
            let i = w.acquire().unwrap();
            w.publish_plane(i, &with, ms * 1_000_000, 0);
        }
        assert_ne!(
            w.free_subtitle_buffer(None),
            Some(b),
            "named by waiting frames"
        );
        assert!(w.free_subtitle_buffer(None).is_some());
        let Pick::Show { slot, .. } = r.pick(0, false) else {
            panic!()
        };
        assert_eq!(
            r.plane_frame(slot).subtitles,
            Some(SubtitleLayer {
                buffer: b,
                rows: (20, 30)
            })
        );
        assert_eq!(r.subtitle_buffer(b as usize)[64 * 4 * 20], 0xAB);
        assert_eq!(r.subtitle_buffer(b as usize).len() % 4096, 0);
    }

    #[test]
    fn clock_round_trips() {
        let (w, r) = ring();
        let c = ClockPoint {
            media_ns: 5_000_000_000,
            mono_ns: 100,
            rate: 1,
        };
        w.set_clock(c);
        assert_eq!(r.clock(), c);
        assert_eq!(r.clock().at(1_000_100), 5_001_000_000);
    }
}
