//! The player's decoder and sound output: FFmpeg (libavformat, libavcodec,
//! VA-API) and alsa-lib, behind the small C layer in `csrc/tav.c`. Only
//! mechanics live there; every decision is the player's.

use std::ffi::{c_char, c_int, CStr, CString};

#[repr(C)]
struct RawInfo {
    duration_us: i64,
    width: c_int,
    height: c_int,
    fps_num: c_int,
    fps_den: c_int,
    transfer: c_int,
    hw: c_int,
    audio_channels: c_int,
    audio_rate: c_int,
    video_codec: [c_char; 32],
    audio_codec: [c_char; 32],
    audio_lang: [c_char; 16],
    title: [c_char; 256],
    container: [c_char; 64],
    video_profile: [c_char; 32],
    pixel_format: [c_char; 32],
    bit_depth: c_int,
    primaries: [c_char; 24],
    transfer_name: [c_char; 24],
    range: [c_char; 8],
    video_bitrate: i64,
    audio_bitrate: i64,
    bitrate: i64,
    audio_profile: [c_char; 32],
    audio_layout: [c_char; 64],
    audio_sample_format: [c_char; 16],
    audio_tracks: c_int,
    subtitle_tracks: c_int,
    decode_threads: c_int,
    hw_driver: [c_char; 160],
    frame_format: [c_char; 32],
    frame_sw_format: [c_char; 32],
    frames_decoded: i64,
    gpu_frames: i64,
}

#[allow(non_camel_case_types)]
type tav = std::ffi::c_void;

extern "C" {
    fn tav_open(url: *const c_char, hwaccel: c_int, err: *mut c_char, len: c_int) -> *mut tav;
    fn tav_close(t: *mut tav);
    fn tav_info(t: *mut tav, i: *mut RawInfo);
    fn tav_set_video_output(t: *mut tav, w: c_int, h: c_int) -> c_int;
    fn tav_set_audio_output(t: *mut tav, rate: c_int, channels: c_int) -> c_int;
    fn tav_next(t: *mut tav, pts_us: *mut i64) -> c_int;
    fn tav_video(t: *mut tav, dst: *mut u8, stride: c_int) -> c_int;
    fn tav_audio(t: *mut tav, data: *mut *const i16) -> c_int;
    fn tav_seek(t: *mut tav, us: i64) -> c_int;
    fn tav_strerror(e: c_int, buf: *mut c_char, len: c_int);
    fn tav_pcm_open(dev: *const c_char, rate: c_int, ch: c_int, err: *mut c_char, len: c_int) -> *mut tav;
    fn tav_pcm_write(p: *mut tav, data: *const i16, frames: c_int) -> c_int;
    fn tav_pcm_delay_us(p: *mut tav) -> i64;
    fn tav_pcm_drop(p: *mut tav);
    fn tav_pcm_drain(p: *mut tav);
    fn tav_pcm_close(p: *mut tav);
}

fn cstr(b: &[c_char]) -> String {
    unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned()
}

fn av_error(e: c_int) -> String {
    let mut buf = [0 as c_char; 128];
    unsafe { tav_strerror(e, buf.as_mut_ptr(), buf.len() as c_int) };
    cstr(&buf)
}

/// Dynamic range of the video, from its transfer function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Sdr,
    Pq,
    Hlg,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    /// None for streams without a known end (live).
    pub duration_us: Option<i64>,
    /// (width, height) of the video; None for audio only.
    pub video: Option<(u32, u32)>,
    pub fps: (u32, u32),
    pub transfer: Transfer,
    /// Decoded by the GPU.
    pub hw: bool,
    pub video_codec: String,
    /// (codec, channels, rate, language) of the audio.
    pub audio: Option<(String, u32, u32, Option<String>)>,
    pub title: Option<String>,
    pub details: Details,
}

/// What the player's information panel shows about the media and the
/// decoder. Strings are empty when unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub container: String,
    pub video_profile: String,
    /// As coded, e.g. "yuv420p10le".
    pub pixel_format: String,
    pub bit_depth: u32,
    pub primaries: String,
    pub transfer: String,
    pub range: String,
    /// Bits per second, if the file says.
    pub video_bitrate: Option<u64>,
    pub audio_bitrate: Option<u64>,
    pub bitrate: Option<u64>,
    pub audio_profile: String,
    pub audio_layout: String,
    pub audio_sample_format: String,
    pub audio_tracks: u32,
    pub subtitle_tracks: u32,
    /// Threads of the software decoder.
    pub decode_threads: u32,
    /// The VA-API driver's description, when the GPU decodes.
    pub hw_driver: String,
    /// What the decoder hands out ("vaapi": frames in GPU memory) and,
    /// for those, the format they are copied out in ("p010le").
    pub frame_format: String,
    pub frame_sw_format: String,
    pub frames_decoded: u64,
    pub gpu_frames: u64,
}

/// What `next` decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// A video frame with this presentation time (µs); take it with `video`.
    Video(Option<i64>),
    /// Audio; take it with `audio`.
    Audio(Option<i64>),
    End,
}

/// An open file or stream.
pub struct Media {
    t: *mut tav,
    /// Audio output channels (set_audio_output).
    channels: usize,
}

// The C side has no thread affinity; one owner at a time.
unsafe impl Send for Media {}

impl Media {
    /// Open `url` (a path or anything FFmpeg opens). With `hwaccel`, video
    /// decodes on the GPU (VA-API) when it can.
    pub fn open(url: &str, hwaccel: bool) -> Result<Self, String> {
        let u = CString::new(url).map_err(|e| e.to_string())?;
        let mut err = [0 as c_char; 256];
        let t = unsafe { tav_open(u.as_ptr(), hwaccel as c_int, err.as_mut_ptr(), err.len() as c_int) };
        if t.is_null() {
            return Err(cstr(&err));
        }
        Ok(Self { t, channels: 0 })
    }

    pub fn info(&self) -> Info {
        let mut r: RawInfo = unsafe { std::mem::zeroed() };
        unsafe { tav_info(self.t, &mut r) };
        let opt = |s: String| (!s.is_empty()).then_some(s);
        Info {
            duration_us: (r.duration_us > 0).then_some(r.duration_us),
            video: (r.width > 0).then_some((r.width as u32, r.height as u32)),
            fps: if r.fps_num > 0 && r.fps_den > 0 { (r.fps_num as u32, r.fps_den as u32) } else { (0, 1) },
            transfer: match r.transfer {
                1 => Transfer::Pq,
                2 => Transfer::Hlg,
                _ => Transfer::Sdr,
            },
            hw: r.hw != 0,
            video_codec: cstr(&r.video_codec),
            audio: (r.audio_channels > 0).then(|| {
                (cstr(&r.audio_codec), r.audio_channels as u32, r.audio_rate as u32, opt(cstr(&r.audio_lang)))
            }),
            title: opt(cstr(&r.title)),
            details: Details {
                container: cstr(&r.container),
                video_profile: cstr(&r.video_profile),
                pixel_format: cstr(&r.pixel_format),
                bit_depth: r.bit_depth.max(0) as u32,
                primaries: cstr(&r.primaries),
                transfer: cstr(&r.transfer_name),
                range: cstr(&r.range),
                video_bitrate: (r.video_bitrate > 0).then_some(r.video_bitrate as u64),
                audio_bitrate: (r.audio_bitrate > 0).then_some(r.audio_bitrate as u64),
                bitrate: (r.bitrate > 0).then_some(r.bitrate as u64),
                audio_profile: cstr(&r.audio_profile),
                audio_layout: cstr(&r.audio_layout),
                audio_sample_format: cstr(&r.audio_sample_format),
                audio_tracks: r.audio_tracks.max(0) as u32,
                subtitle_tracks: r.subtitle_tracks.max(0) as u32,
                decode_threads: r.decode_threads.max(0) as u32,
                hw_driver: cstr(&r.hw_driver),
                frame_format: cstr(&r.frame_format),
                frame_sw_format: cstr(&r.frame_sw_format),
                frames_decoded: r.frames_decoded.max(0) as u64,
                gpu_frames: r.gpu_frames.max(0) as u64,
            },
        }
    }

    pub fn set_video_output(&mut self, w: u32, h: u32) {
        unsafe { tav_set_video_output(self.t, w as c_int, h as c_int) };
    }

    /// Returns the channel count used (2, 6 or 8).
    pub fn set_audio_output(&mut self, rate: u32, channels: u32) -> Result<u32, String> {
        let r = unsafe { tav_set_audio_output(self.t, rate as c_int, channels as c_int) };
        if r < 0 {
            return Err(av_error(r));
        }
        self.channels = r as usize;
        Ok(r as u32)
    }

    /// Decode until the next frame (or the end).
    pub fn next_frame(&mut self) -> Result<Frame, String> {
        let mut pts = i64::MIN;
        let r = unsafe { tav_next(self.t, &mut pts) };
        let pts = (pts != i64::MIN).then_some(pts);
        match r {
            1 => Ok(Frame::Video(pts)),
            2 => Ok(Frame::Audio(pts)),
            0 => Ok(Frame::End),
            e => Err(av_error(e)),
        }
    }

    /// Convert the last video frame into `dst` (BGRX, `stride` bytes a row).
    pub fn video(&mut self, dst: &mut [u8], stride: usize) -> Result<(), String> {
        let r = unsafe { tav_video(self.t, dst.as_mut_ptr(), stride as c_int) };
        if r < 0 { Err("can't convert the video frame".into()) } else { Ok(()) }
    }

    /// The last audio frame, interleaved.
    pub fn audio(&mut self) -> Result<&[i16], String> {
        let mut p: *const i16 = std::ptr::null();
        let n = unsafe { tav_audio(self.t, &mut p) };
        if n < 0 {
            return Err(av_error(n));
        }
        Ok(unsafe { std::slice::from_raw_parts(p, n as usize * self.channels) })
    }

    /// Has an audio stream (set_audio_output was accepted).
    pub fn has_audio_output(&self) -> bool {
        self.channels > 0
    }

    pub fn seek(&mut self, us: i64) -> Result<(), String> {
        let r = unsafe { tav_seek(self.t, us) };
        if r < 0 { Err(av_error(r)) } else { Ok(()) }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        unsafe { tav_close(self.t) }
    }
}

/// An ALSA playback device.
pub struct Pcm {
    p: *mut tav,
    channels: u32,
}

unsafe impl Send for Pcm {}

impl Pcm {
    pub fn open(dev: &str, rate: u32, channels: u32) -> Result<Self, String> {
        let d = CString::new(dev).map_err(|e| e.to_string())?;
        let mut err = [0 as c_char; 256];
        let p = unsafe { tav_pcm_open(d.as_ptr(), rate as c_int, channels as c_int, err.as_mut_ptr(), err.len() as c_int) };
        if p.is_null() {
            return Err(cstr(&err));
        }
        Ok(Self { p, channels })
    }

    /// Write interleaved samples; blocks while the device's buffer is full.
    pub fn write(&mut self, samples: &[i16]) -> Result<(), String> {
        let frames = samples.len() / self.channels as usize;
        let r = unsafe { tav_pcm_write(self.p, samples.as_ptr(), frames as c_int) };
        if r < 0 { Err(format!("ALSA write failed ({r})")) } else { Ok(()) }
    }

    /// How long until what was written last is heard.
    pub fn delay_us(&self) -> i64 {
        unsafe { tav_pcm_delay_us(self.p) }
    }

    /// Throw away what is buffered (pause, seek).
    pub fn drop_buffered(&mut self) {
        unsafe { tav_pcm_drop(self.p) }
    }

    /// Play out what is buffered (end of stream).
    pub fn drain(&mut self) {
        unsafe { tav_pcm_drain(self.p) }
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        unsafe { tav_pcm_close(self.p) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip made by the ffmpeg CLI from FFmpeg's test sources (`inputs`
    /// are lavfi graphs), or None without the CLI.
    fn clip(name: &str, inputs: &[&str], codecs: &[&str]) -> Option<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!("tvos-av-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y"]);
        for i in inputs {
            cmd.args(["-f", "lavfi", "-i", i]);
        }
        let ok = cmd.args(codecs).arg(&path).status().is_ok_and(|s| s.success());
        if !ok {
            eprintln!("no ffmpeg CLI: skipped");
        }
        ok.then_some(path)
    }

    #[test]
    fn decodes_video_and_audio_in_order() {
        // 2 s of 1280x720 at 24000/1001 with a stereo tone, losslessly coded
        // so every frame and sample comes back.
        let Some(path) = clip(
            "av.mkv",
            &["testsrc2=size=1280x720:rate=24000/1001:duration=2", "sine=frequency=440:sample_rate=48000:duration=2"],
            &["-c:v", "ffv1", "-c:a", "pcm_s16le", "-ac", "2"],
        ) else {
            return;
        };
        let mut m = Media::open(path.to_str().unwrap(), false).unwrap();
        let i = m.info();
        assert_eq!(i.video, Some((1280, 720)));
        assert_eq!(i.fps, (24000, 1001));
        assert_eq!(i.audio.as_ref().map(|a| a.1), Some(2));
        m.set_video_output(1920, 1080);
        assert_eq!(m.set_audio_output(48000, 2).unwrap(), 2);
        let mut frame = vec![0u8; 1920 * 1080 * 4];
        let (mut videos, mut samples, mut last) = (0, 0, -1);
        loop {
            match m.next_frame().unwrap() {
                Frame::Video(pts) => {
                    let pts = pts.unwrap();
                    assert!(pts > last, "video in order");
                    last = pts;
                    m.video(&mut frame, 1920 * 4).unwrap();
                    videos += 1;
                }
                Frame::Audio(_) => samples += m.audio().unwrap().len() / 2,
                Frame::End => break,
            }
        }
        assert_eq!(videos, 48, "2 s at 23.976");
        assert!((95_000..=96_100).contains(&samples), "{samples} samples");
        // 16:9 into 16:9: no bars, picture everywhere.
        let px = |x: usize, y: usize| &frame[(y * 1920 + x) * 4..][..3];
        assert_ne!(px(960, 540), [0, 0, 0]);
    }

    #[test]
    fn letterboxes_a_4_3_picture() {
        let Some(path) = clip("4x3.mkv", &["testsrc2=size=640x480:rate=25:duration=1"], &["-c:v", "ffv1"]) else { return };
        let mut m = Media::open(path.to_str().unwrap(), false).unwrap();
        m.set_video_output(1920, 1080);
        let mut frame = vec![0u8; 1920 * 1080 * 4];
        while m.next_frame().unwrap() != Frame::End {
            if m.video(&mut frame, 1920 * 4).is_ok() {
                break;
            }
        }
        let px = |x: usize, y: usize| &frame[(y * 1920 + x) * 4..][..3];
        // 4:3 in 1080 tall is 1440 wide: 240 px bars each side.
        assert_eq!(px(100, 540), [0, 0, 0]);
        assert_eq!(px(1820, 540), [0, 0, 0]);
        assert_ne!(px(960, 300), [0, 0, 0]);
    }

    #[test]
    fn seeks_in_a_file() {
        let Some(path) = clip("seek.mkv", &["testsrc2=size=320x240:rate=25:duration=6"], &["-g", "25"]) else { return };
        let mut m = Media::open(path.to_str().unwrap(), false).unwrap();
        let i = m.info();
        assert!(i.duration_us.is_some_and(|d| (5_900_000..=6_100_000).contains(&d)));
        assert!(i.details.container.contains("Matroska"), "{:?}", i.details);
        assert_eq!((i.details.bit_depth, i.details.pixel_format.as_str()), (8, "yuv420p"));
        assert!(i.details.decode_threads >= 1);
        m.seek(4_000_000).unwrap();
        let first = loop {
            if let Frame::Video(p) = m.next_frame().unwrap() {
                break p.unwrap();
            }
        };
        // Lands on the keyframe at or before 4 s.
        assert!((3_000_000..=4_000_000).contains(&first), "{first}");
    }
}

#[cfg(test)]
mod gpu {
    /// Decodes with VA-API on this machine's GPU and prints the details:
    /// `TAV_CLIP=file cargo test -p tvos-av -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn gpu_details() {
        let path = std::env::var("TAV_CLIP").unwrap();
        let mut m = super::Media::open(&path, true).unwrap();
        let (w, h) = (1920, 1080);
        m.set_video_output(w as u32, h as u32);
        let mut frame = vec![0u8; w * h * 4];
        let (mut videos, mut convert) = (0, std::time::Duration::ZERO);
        while videos < 60 {
            if let super::Frame::Video(_) = m.next_frame().unwrap() {
                let t = std::time::Instant::now();
                m.video(&mut frame, w * 4).unwrap();
                convert += t.elapsed();
                videos += 1;
            }
        }
        println!("{:#?}", m.info());
        println!("to {w}x{h} BGRX: {:.1} ms a frame", convert.as_secs_f64() * 1000.0 / videos as f64);
    }
}
