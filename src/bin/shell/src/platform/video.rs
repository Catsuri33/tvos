//! Video under the UI.
//!
//! While something plays, the player's frames (the ring of
//! `tvos_media::video`) are the bottom layer and the UI is drawn over them:
//! Slint renders into a transparent overlay (it still only redraws what
//! changed), and at each refresh the frame that is due by the media clock
//! is written into the scanout buffer in one pass, the overlay blended over
//! it only on the rows where the UI paints something (the controls, a
//! toast, a dialog). Those rows are blended in a cached row buffer: the
//! scanout buffer is write-combined, never read back. Nothing is composed
//! when neither the frame nor the UI changed.
//!
//! While the TV is in HDR the frames are 10-bit (XRGB2101010) in its
//! signal, and the UI, which is SDR, is converted into it as it is
//! blended (`tvos_display::hdr::SdrInHdr`).

use slint::platform::software_renderer::PremultipliedRgbaColor;
use std::path::Path;
use std::time::{Duration, Instant};
use tvos_display::hdr::{Eotf, SdrInHdr};
use tvos_media::video::{mono_ns, Pick, Ring};

const CLEAR: PremultipliedRgbaColor = PremultipliedRgbaColor { red: 0, green: 0, blue: 0, alpha: 0 };

pub struct VideoLayer {
    ring: Ring,
    /// The UI, premultiplied RGBA, at the screen's size.
    pub overlay: Vec<PremultipliedRgbaColor>,
    /// Rows where the overlay has something.
    rows: Vec<bool>,
    width: usize,
    height: usize,
    shown: Option<usize>,
    /// One row being blended (cached memory).
    row: Vec<u32>,
    /// The overlay must be drawn whole (just started).
    pub fresh: bool,
    stats: (u64, u64, Instant),
    /// Since the start: frames shown, dropped, and the summed lateness of
    /// shown frames at the moment they were picked (µs).
    pub totals: FrameTotals,
    /// The TV's HDR signal: frames are 10-bit in it, the UI is converted.
    hdr: Option<SdrInHdr>,
}

/// How frames reached the screen, for the information panel.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameTotals {
    pub shown: u64,
    pub dropped: u64,
    pub late_us_sum: u64,
}

impl VideoLayer {
    pub fn open(path: &Path, (w, h): (u32, u32), hdr: Option<Eotf>) -> std::io::Result<Self> {
        let ring = Ring::open(path)?;
        log::info!(
            "video: showing frames from {} ({:?}, screen {w}x{h}{})",
            path.display(),
            ring.size(),
            hdr.map(|e| format!(", {e:?} signal")).unwrap_or_default()
        );
        Ok(Self {
            ring,
            overlay: vec![CLEAR; w as usize * h as usize],
            rows: vec![false; h as usize],
            width: w as usize,
            height: h as usize,
            shown: None,
            row: vec![0; w as usize],
            fresh: true,
            stats: (0, 0, Instant::now()),
            totals: FrameTotals::default(),
            hdr: hdr.map(SdrInHdr::new),
        })
    }

    /// Slint redrew these rectangles (x, y, w, h) of the overlay.
    pub fn ui_rendered(&mut self, region: &[(i32, i32, u32, u32)]) {
        for &(_, y, _, h) in region {
            let y0 = y.max(0) as usize;
            let y1 = (y.max(0) as usize + h as usize).min(self.height);
            for row in y0..y1 {
                let px = &self.overlay[row * self.width..(row + 1) * self.width];
                self.rows[row] = px.iter().any(|p| p.alpha != 0);
            }
        }
    }

    /// Take the frame due at the coming refresh (`lead` from now). True if
    /// it's a new one.
    pub fn tick(&mut self, lead: Duration) -> bool {
        let clock = self.ring.clock();
        let now = clock.at(mono_ns() + lead.as_nanos() as i64);
        let new = match self.ring.pick(now, clock.rate == 0) {
            Pick::Show { slot, dropped } => {
                self.shown = Some(slot);
                self.stats.0 += 1;
                self.stats.1 += dropped as u64;
                self.totals.shown += 1;
                self.totals.dropped += dropped as u64;
                // How long after its time this frame goes up (at the refresh).
                let pts = self.ring.pts_ns(slot);
                if clock.rate != 0 {
                    self.totals.late_us_sum += ((now - pts).max(0) / 1000) as u64;
                }
                true
            }
            Pick::Keep => false,
        };
        if self.stats.2.elapsed() > Duration::from_secs(10) {
            log::info!("video: {} frames shown, {} dropped (late) in the last 10 s", self.stats.0, self.stats.1);
            self.stats = (0, 0, Instant::now());
        }
        new
    }

    /// The current frame with the UI over it, into `dst` (the screen,
    /// `stride` pixels a row). Each pixel of `dst` is written once and
    /// never read.
    pub fn compose(&mut self, dst: &mut [u32], stride: usize) {
        let (vw, vh) = self.ring.size();
        let (vw, vh) = (vw as usize, vh as usize);
        let src_stride = self.ring.stride();
        let frame = self.shown.map(|i| self.ring.frame(i));
        let w = self.width.min(stride);
        let rows = self.height.min(dst.len() / stride.max(1));
        let n = vw.min(w);
        for y in 0..rows {
            // The picture's row (none before the first frame, or below a
            // ring of another size during a mode change).
            let src: Option<&[u32]> = match frame {
                Some(f) if y < vh => Some(unsafe { std::slice::from_raw_parts(f[y * src_stride..].as_ptr() as *const u32, n) }),
                _ => None,
            };
            let out = &mut dst[y * stride..y * stride + w];
            if !self.rows[y] {
                match src {
                    Some(s) => {
                        out[..n].copy_from_slice(s);
                        out[n..].fill(0);
                    }
                    None => out.fill(0),
                }
                continue;
            }
            let row = &mut self.row[..w];
            match src {
                Some(s) => {
                    row[..n].copy_from_slice(s);
                    row[n..].fill(0);
                }
                None => row.fill(0),
            }
            let ov = &self.overlay[y * self.width..y * self.width + w];
            if let Some(conv) = &self.hdr {
                for (o, p) in row.iter_mut().zip(ov) {
                    *o = conv.blend((p.red, p.green, p.blue, p.alpha), *o);
                }
                out.copy_from_slice(row);
                continue;
            }
            for (o, p) in row.iter_mut().zip(ov) {
                match p.alpha {
                    0 => {}
                    255 => *o = (p.red as u32) << 16 | (p.green as u32) << 8 | p.blue as u32,
                    a => {
                        let k = 255 - a as u32;
                        let v = *o;
                        let mix = |ov: u8, shift: u32| (ov as u32 + (((v >> shift) & 0xff) * k + 127) / 255).min(255) << shift;
                        *o = mix(p.red, 16) | mix(p.green, 8) | mix(p.blue, 0);
                    }
                }
            }
            out.copy_from_slice(row);
        }
    }
}

impl Drop for VideoLayer {
    fn drop(&mut self) {
        log::info!("video: {} frames shown, {} dropped (late) since the last report; stopped", self.stats.0, self.stats.1);
        self.ring.release_shown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_blends_over_the_picture_only_where_it_paints() {
        let ring = Ring::create(4, 2, 2).unwrap();
        let path = ring.path().to_path_buf();
        let i = ring.acquire().unwrap();
        ring.frame_mut(i).chunks_mut(4).for_each(|p| p.copy_from_slice(&[0x40, 0x80, 0xC0, 0])); // B G R X
        ring.publish(i, 0, 0);
        let mut v = VideoLayer::open(&path, (4, 2), None).unwrap();
        assert!(v.tick(Duration::ZERO));
        // Row 1, pixel 0: half-transparent white (premultiplied 128).
        v.overlay[4] = PremultipliedRgbaColor { red: 128, green: 128, blue: 128, alpha: 128 };
        v.ui_rendered(&[(0, 0, 4, 2)]);
        // A wider scanout buffer (pitch > width), like real ones.
        let mut dst = vec![0xDEAD_BEEFu32; 6 * 2];
        v.compose(&mut dst, 6);
        assert_eq!(dst[0], 0xC08040, "untouched picture");
        assert_eq!(dst[6], (128 + (0xC0 * 127 + 127) / 255) << 16 | (128 + (0x80 * 127 + 127) / 255) << 8 | (128 + (0x40 * 127 + 127) / 255));
        assert_eq!(dst[7], 0xC08040);
        assert_eq!(dst[4], 0xDEAD_BEEF, "padding past the width is left alone");
    }
}
