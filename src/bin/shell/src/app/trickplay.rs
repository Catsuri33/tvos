//! Seeking on the progress bar (decision 0030): Left and Right move where
//! the viewer takes the title, the playhead and its time with them, and the
//! app's trickplay picture for that time shows above it. The seek itself
//! happens once the viewer stops (`SCRUB_COMMIT`) or presses OK; Back
//! leaves it where it plays.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use matte_ipc::app::TrickplayImage;

/// The seek happens this long after the last Left or Right.
pub(super) const SCRUB_COMMIT: Duration = Duration::from_millis(1000);

/// A trickplay picture's box on the stage: it fits in it, its shape kept.
pub(super) const TRICK_BOX: (u32, u32) = (384, 216);

/// Where the viewer takes the title, before it seeks there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Scrub {
    pub(super) to_ms: u64,
    /// When it seeks there.
    pub(super) at: Instant,
}

/// The last file read, kept: the tiles of one sheet are read once.
pub(super) type SheetCache = Arc<Mutex<Option<(String, Arc<image::RgbImage>)>>>;

/// The pictures of a title as the app gave them, in the order of their
/// times, without those that can't be (no path, a crop of no size).
pub(super) fn sorted(mut images: Vec<TrickplayImage>) -> Vec<TrickplayImage> {
    images.retain(|i| !i.path.is_empty() && i.crop.is_none_or(|c| c[2] > 0 && c[3] > 0));
    images.sort_by_key(|i| i.start_ms);
    images
}

/// The picture for `ms`: the last one that starts at or before it.
pub(super) fn index_at(images: &[TrickplayImage], ms: u64) -> Option<usize> {
    images.partition_point(|i| i.start_ms <= ms).checked_sub(1)
}

/// Picture `img` made to fit `TRICK_BOX` at `scale`: its file read (or
/// taken from `cache`), cut to its crop (a crop past the file's edges
/// stops at them).
pub(super) fn picture(
    img: &TrickplayImage,
    cache: &SheetCache,
    scale: f32,
) -> Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>> {
    let sheet = {
        // Held while a file is read: another picture of the same sheet
        // waits for it rather than read it again.
        let mut c = cache.lock().unwrap();
        match c.as_ref() {
            Some((path, sheet)) if *path == img.path => sheet.clone(),
            _ => {
                let decoded = matte_picture::open(std::path::Path::new(&img.path));
                let sheet = match decoded {
                    Ok(i) => Arc::new(i.into_rgb8()),
                    Err(e) => {
                        log::warn!("trickplay: {}: {e}", img.path);
                        return None;
                    }
                };
                *c = Some((img.path.clone(), sheet.clone()));
                sheet
            }
        }
    };
    let (w, h) = sheet.dimensions();
    let [x, y, cw, ch] = img.crop.unwrap_or([0, 0, w, h]);
    let (x, y) = (x.min(w), y.min(h));
    let (cw, ch) = (cw.min(w - x), ch.min(h - y));
    if cw == 0 || ch == 0 {
        log::warn!("trickplay: {}: its crop is outside the picture", img.path);
        return None;
    }
    let tile = image::imageops::crop_imm(&*sheet, x, y, cw, ch).to_image();
    // Its size on the stage, then in the window's pixels.
    let (tw, th) = matte_picture::contain_size((cw, ch), TRICK_BOX, true);
    let out = matte_picture::resize_rgb(&tile, matte_picture::px((tw as f32, th as f32), scale));
    Some(matte_picture::rgb_buffer(&out))
}

/// What the player screen keeps for seeking.
#[derive(Debug, Default)]
pub(super) struct ScrubView {
    pub(super) scrub: Option<Scrub>,
    /// The picture shown above the playhead: which, and the picture.
    pub(super) shown: Option<(usize, slint::Image)>,
    /// The picture asked for last (pictures are made on threads: only the
    /// last asked is shown).
    pub(super) asked: Option<usize>,
    pub(super) request: u64,
    pub(super) latest: Arc<AtomicU64>,
    pub(super) sheet: SheetCache,
}

impl ScrubView {
    /// A new title: nothing of the last one's.
    pub(super) fn reset(&mut self) {
        self.scrub = None;
        self.shown = None;
        self.asked = None;
        // Pictures still being made are for the last title.
        self.request += 1;
        self.latest.store(self.request, Ordering::Relaxed);
        *self.sheet.lock().unwrap() = None;
    }
}

impl Shell {
    /// Left or Right on the progress bar: take the title `delta` ms from
    /// where it is being taken (else from where it plays), not past its
    /// ends; it seeks there once the viewer stops.
    pub(super) fn scrub(&mut self, delta: i64) {
        // Live TV that is kept: within what is kept, its end being live
        // (u64::MAX: live, however much more is kept by the time it seeks).
        if let Some((at, len)) = self.live_span() {
            let from = self.player.seeking.scrub.map_or(at, |s| s.to_ms).min(len);
            let to = (from as i64).saturating_add(delta).max(0) as u64;
            let to = if to >= len { u64::MAX } else { to };
            self.player.seeking.scrub = Some(Scrub {
                to_ms: to,
                at: Instant::now() + SCRUB_COMMIT,
            });
            self.show_controls();
            return;
        }
        // Nothing to seek in until the title has opened, nor in an app's
        // music that can't.
        let can = self.music.now_playing().is_none_or(|np| np.can.seek);
        let Some(duration_ms) = self.title_duration_ms().filter(|_| can) else {
            self.show_controls();
            return;
        };
        let from = self
            .player
            .seeking
            .scrub
            .map_or(self.player.position_ms, |s| s.to_ms);
        let mut to = (from as i64).saturating_add(delta).max(0) as u64;
        // A length of 0 is unknown (a stream): no end to stop at.
        if duration_ms > 0 {
            to = to.min(duration_ms);
        }
        self.player.seeking.scrub = Some(Scrub {
            to_ms: to,
            at: Instant::now() + SCRUB_COMMIT,
        });
        self.want_trick(to);
        self.show_controls();
    }

    /// Seek where the viewer took it (OK, or the viewer stopped).
    pub(super) fn scrub_commit(&mut self) {
        if let Some(s) = self.player.seeking.scrub.take() {
            self.seek_to(s.to_ms);
        }
        self.show_controls();
    }

    /// Back while seeking: it stays where it plays.
    pub(super) fn scrub_cancel(&mut self) {
        self.player.seeking.scrub = None;
        self.show_controls();
    }

    /// Make the picture for `ms` on a thread, if it isn't shown or asked
    /// for already.
    fn want_trick(&mut self, ms: u64) {
        let Some(now) = &self.player.now else { return };
        let v = &mut self.player.seeking;
        let Some(i) = index_at(&now.trickplay, ms) else {
            // Before the first picture.
            v.shown = None;
            v.asked = None;
            return;
        };
        if v.asked == Some(i) {
            return;
        }
        v.asked = Some(i);
        v.request += 1;
        let request = v.request;
        v.latest.store(request, Ordering::Relaxed);
        let (img, cache, latest) = (now.trickplay[i].clone(), v.sheet.clone(), v.latest.clone());
        let scale = self.picture_scale();
        let spawned = std::thread::Builder::new()
            .name("trickplay".into())
            .spawn(move || {
                // Another asked since (the viewer kept going): not this one.
                if latest.load(Ordering::Relaxed) != request {
                    return;
                }
                let Some(buf) = picture(&img, &cache, scale) else {
                    return;
                };
                on_ui(move |s| {
                    if s.player.seeking.request == request {
                        s.player.seeking.shown = Some((i, slint::Image::from_rgb8(buf)));
                        s.sync();
                    }
                });
            });
        if let Err(e) = spawned {
            log::warn!("trickplay: {e}");
        }
    }

    /// The trickplay picture asked for last is shown (headless renders
    /// wait for it).
    pub fn trick_ready(&self) -> bool {
        let v = &self.player.seeking;
        v.asked.is_none() || v.shown.as_ref().map(|s| s.0) == v.asked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(start_ms: u64, path: &str, crop: Option<[u32; 4]>) -> TrickplayImage {
        TrickplayImage {
            start_ms,
            path: path.into(),
            crop,
        }
    }

    #[test]
    fn the_picture_for_a_time_is_the_last_one_started() {
        let images = sorted(vec![
            img(20_000, "/c", None),
            img(0, "/a", None),
            img(10_000, "/b", None),
            img(30_000, "", None),
            img(40_000, "/d", Some([0, 0, 0, 180])),
        ]);
        assert_eq!(
            images.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["/a", "/b", "/c"]
        );
        assert_eq!(index_at(&images, 0), Some(0));
        assert_eq!(index_at(&images, 9_999), Some(0));
        assert_eq!(index_at(&images, 10_000), Some(1));
        assert_eq!(index_at(&images, 5_000_000), Some(2));
        let late = sorted(vec![img(5_000, "/a", None)]);
        assert_eq!(index_at(&late, 4_999), None);
        assert_eq!(index_at(&[], 0), None);
    }

    #[test]
    fn tiles_of_a_sheet_are_cut_out_and_fit_the_box() {
        // A 2 x 1 sheet of 160 x 90 tiles: red, then blue.
        let mut sheet = image::RgbImage::new(320, 90);
        for (x, _, p) in sheet.enumerate_pixels_mut() {
            *p = if x < 160 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            };
        }
        let path = std::env::temp_dir().join(format!("matte-trick-{}.png", std::process::id()));
        sheet.save(&path).unwrap();
        let path = path.to_string_lossy().into_owned();
        let cache = SheetCache::default();
        let blue = picture(&img(10_000, &path, Some([160, 0, 160, 90])), &cache, 1.0).unwrap();
        assert_eq!((blue.width(), blue.height()), TRICK_BOX);
        let px = blue.as_slice()[blue.as_slice().len() / 2];
        assert!(px.b > 200 && px.r < 50, "{px:?}");
        // The file was read once: the next tile comes from the cache even
        // once the file is gone.
        std::fs::remove_file(&path).unwrap();
        let red = picture(&img(0, &path, Some([0, 0, 160, 90])), &cache, 1.0).unwrap();
        assert!(red.as_slice()[0].r > 200);
        // A crop past the edges stops at them; one outside has nothing.
        let edge = picture(&img(0, &path, Some([300, 0, 160, 90])), &cache, 1.0).unwrap();
        assert_eq!((edge.width(), edge.height()), (48, 216));
        assert!(picture(&img(0, &path, Some([400, 0, 10, 10])), &cache, 1.0).is_none());
        // A whole picture of another shape keeps it.
        let tall = picture(&img(0, &path, None), &cache, 1.0).unwrap();
        assert_eq!((tall.width(), tall.height()), (384, 108));
        // No such file: none.
        assert!(picture(&img(0, "/nope/none.jpg", None), &SheetCache::default(), 1.0).is_none());
    }
}
