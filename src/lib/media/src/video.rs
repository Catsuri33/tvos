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

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

const MAGIC: u32 = 0x7476_6631; // "tvf1"
pub const MAX_SLOTS: usize = 16;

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
}

#[repr(C)]
struct Header {
    magic: u32,
    _pad: u32,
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
}

/// CLOCK_MONOTONIC in nanoseconds: the time base both processes share.
pub fn mono_ns() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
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
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0)
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(p as *mut u8)
    }

    /// The player: a new ring of `slots` frames of width x height (BGRX).
    /// Others open it at [`Ring::path`].
    pub fn create(width: u32, height: u32, slots: usize) -> io::Result<Self> {
        let slots = slots.clamp(2, MAX_SLOTS);
        let stride = width as usize * 4;
        let frame_size = stride * height as usize;
        let data_offset = std::mem::size_of::<Header>().next_multiple_of(4096);
        let len = data_offset + frame_size * slots;
        let fd = unsafe { libc::memfd_create(c"tvos-video".as_ptr(), libc::MFD_CLOEXEC) };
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
            std::sync::atomic::fence(Ordering::Release);
            h.magic = MAGIC;
        }
        let path = PathBuf::from(format!("/proc/{}/fd/{fd}", std::process::id()));
        Ok(Self { _file: file, path, ptr, len })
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
        let r = Self { _file: file, path: path.into(), ptr, len };
        let h = r.header();
        if h.magic != MAGIC || h.data_offset as usize + h.frame_size as usize * h.slots as usize > len {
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
            self.slot(i).state.compare_exchange(FREE, WRITING, Ordering::AcqRel, Ordering::Relaxed).is_ok()
        })
    }

    /// Hand a filled slot to the shell, due at `pts_ns`.
    pub fn publish(&self, i: usize, pts_ns: i64, generation: u64) {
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
            let _ = self.slot(i).state.compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Relaxed);
        }
        g
    }

    /// How many frames wait to be shown.
    pub fn queued(&self) -> usize {
        (0..self.slots()).filter(|&i| self.slot(i).state.load(Ordering::Acquire) == READY).count()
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
                let _ = s.state.compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Relaxed);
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
        if c.state.compare_exchange(READY, SHOWN, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            return Pick::Keep;
        }
        if c.generation.load(Ordering::Relaxed) != self.generation() {
            c.state.store(FREE, Ordering::Release);
            return Pick::Keep;
        }
        let mut dropped = 0;
        for i in 0..self.slots() {
            if i == chosen.0 {
                continue;
            }
            let s = self.slot(i);
            match s.state.load(Ordering::Acquire) {
                // What was on screen until now.
                SHOWN => {
                    let _ = s.state.compare_exchange(SHOWN, FREE, Ordering::AcqRel, Ordering::Relaxed);
                }
                READY if s.pts_ns.load(Ordering::Relaxed) < chosen.1
                    && s.state.compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Relaxed).is_ok() =>
                {
                    dropped += 1;
                }
                _ => {}
            }
        }
        Pick::Show { slot: chosen.0, dropped }
    }

    /// The shell lets go of what it shows (playback ended).
    pub fn release_shown(&self) {
        for i in 0..self.slots() {
            let _ = self.slot(i).state.compare_exchange(SHOWN, FREE, Ordering::AcqRel, Ordering::Relaxed);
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
        let Pick::Show { slot, dropped: 0 } = r.pick(10_000_000, false) else { panic!() };
        assert_eq!(r.frame(slot)[0], 0);
        // The shell fell behind: at 100 ms, the 80 ms frame shows and 40 is dropped.
        let Pick::Show { slot, dropped } = r.pick(100_000_000, false) else { panic!() };
        assert_eq!((r.frame(slot)[0], dropped), (80, 1));
        // Shown and dropped slots are free again for the player.
        assert_eq!(w.queued(), 1);
        assert!(w.acquire().is_some() && w.acquire().is_some());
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
        let Pick::Show { slot, .. } = r.pick(5_000_000_000, true) else { panic!() };
        assert_eq!(r.frame(slot)[0], (5020 % 256) as u8);
        assert_eq!(r.pick(5_000_000_000, true), Pick::Keep);
    }

    #[test]
    fn clock_round_trips() {
        let (w, r) = ring();
        let c = ClockPoint { media_ns: 5_000_000_000, mono_ns: 100, rate: 1 };
        w.set_clock(c);
        assert_eq!(r.clock(), c);
        assert_eq!(r.clock().at(1_000_100), 5_001_000_000);
    }
}
