//! Pictures as the system draws them: decoded once, off the UI thread, and
//! resized to the exact physical pixels they take on screen.
//!
//! Slint's software renderer (the shell's and every app's) scales an image
//! by taking the nearest pixel: anything drawn at another size than its
//! own comes out jagged, and shimmers as it moves. So pictures are resized
//! here, with a filter that averages every pixel it covers (Catmull-Rom,
//! widened when shrinking), to their size in logical pixels times the
//! window's scale (`px`). The renderer then copies them pixel for pixel.
//! When the scale changes (the display mode), they are made again.
//!
//! Pictures with transparency are resized with their colours premultiplied
//! by alpha, or transparent pixels' colour would bleed into the edges (a
//! dark fringe round a logo). They come out premultiplied: show them with
//! `rgba_image`.

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageBuffer, ImageReader, Pixel, RgbImage, RgbaImage};
use slint::{Image, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer};
use std::io::{BufRead, Cursor, Seek};
use std::path::Path;

/// Memory one picture may take while decoding: a huge file is refused
/// rather than starve the box.
pub const MAX_DECODE: u64 = 96 << 20;

/// Decode the picture at `path` (PNG, JPEG, WebP).
pub fn open(path: &Path) -> Result<DynamicImage, String> {
    let reader = ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    decode(reader)
}

/// Decode a picture from its file's bytes.
pub fn from_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    decode(reader)
}

fn decode<R: BufRead + Seek>(mut reader: ImageReader<R>) -> Result<DynamicImage, String> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

/// Physical pixels of a `(width, height)` in logical pixels at `scale`,
/// rounded as the renderer rounds them. At least 1 each.
pub fn px((w, h): (f32, f32), scale: f32) -> (u32, u32) {
    (
        ((w * scale).round() as u32).max(1),
        ((h * scale).round() as u32).max(1),
    )
}

/// The largest size of `size`'s shape that fits `bounds`, never larger
/// than `size` itself unless `upscale`.
pub fn contain_size(size: (u32, u32), bounds: (u32, u32), upscale: bool) -> (u32, u32) {
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let mut s = (bounds.0 as f64 / w).min(bounds.1 as f64 / h);
    if !upscale {
        s = s.min(1.0);
    }
    (
        ((w * s).round() as u32).clamp(1, bounds.0.max(1)),
        ((h * s).round() as u32).clamp(1, bounds.1.max(1)),
    )
}

type Buf<P> = ImageBuffer<P, Vec<u8>>;

/// `img` at exactly `w`×`h`, smoothly.
fn resample<P: Pixel<Subpixel = u8> + 'static>(img: &Buf<P>, (w, h): (u32, u32)) -> Buf<P> {
    let (w, h) = (w.max(1), h.max(1));
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let (sw, sh) = img.dimensions();
    // A big reduction (a 4000 px poster on a 400 px card): an area average
    // to twice the size first, which is quick and alias-free, then the
    // filter for the rest.
    if sw >= 4 * w && sh >= 4 * h {
        let half = imageops::thumbnail(img, 2 * w, 2 * h);
        return imageops::resize(&half, w, h, FilterType::CatmullRom);
    }
    imageops::resize(img, w, h, FilterType::CatmullRom)
}

/// `img` filling exactly `w`×`h`: its middle, cut to that shape, resized.
fn fill<P: Pixel<Subpixel = u8> + 'static>(img: &Buf<P>, (w, h): (u32, u32)) -> Buf<P> {
    let (w, h) = (w.max(1) as u64, h.max(1) as u64);
    let (sw, sh) = (img.width().max(1) as u64, img.height().max(1) as u64);
    let (cw, ch) = if sw * h > sh * w {
        // Wider than the box: its sides are cut.
        (((sh * w + h / 2) / h).clamp(1, sw), sh)
    } else {
        (sw, ((sw * h + w / 2) / w).clamp(1, sh))
    };
    let (cw, ch) = (cw as u32, ch as u32);
    let middle =
        imageops::crop_imm(img, (img.width() - cw) / 2, (img.height() - ch) / 2, cw, ch).to_image();
    resample(&middle, (w as u32, h as u32))
}

/// `img` filling `size` exactly, cut in the middle to its shape.
pub fn cover_rgb(img: &RgbImage, size: (u32, u32)) -> RgbImage {
    fill(img, size)
}

/// `img` resized to `size` exactly (its shape is the caller's business:
/// `contain_size`).
pub fn resize_rgb(img: &RgbImage, size: (u32, u32)) -> RgbImage {
    resample(img, size)
}

/// Like `cover_rgb`, for a picture with transparency (straight alpha, as
/// decoded). Premultiplied out.
pub fn cover_rgba(img: &RgbaImage, size: (u32, u32)) -> RgbaImage {
    settle(fill(&premultiply(img), size))
}

/// Like `resize_rgb`, for a picture with transparency (straight alpha, as
/// decoded). Premultiplied out.
pub fn resize_rgba(img: &RgbaImage, size: (u32, u32)) -> RgbaImage {
    settle(resample(&premultiply(img), size))
}

fn premultiply(img: &RgbaImage) -> RgbaImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
    out
}

/// The filter overshoots a little at sharp edges: a colour can't be more
/// than its alpha once premultiplied.
fn settle(mut img: RgbaImage) -> RgbaImage {
    for p in img.pixels_mut() {
        let a = p[3];
        for c in 0..3 {
            p[c] = p[c].min(a);
        }
    }
    img
}

/// For Slint, from any thread (an `Image` is made on the UI thread).
pub fn rgb_buffer(img: &RgbImage) -> SharedPixelBuffer<Rgb8Pixel> {
    SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height())
}

/// For Slint, from any thread: a premultiplied picture (`cover_rgba`,
/// `resize_rgba`).
pub fn rgba_buffer(img: &RgbaImage) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height())
}

pub fn rgb_image(buf: SharedPixelBuffer<Rgb8Pixel>) -> Image {
    Image::from_rgb8(buf)
}

/// A premultiplied picture (`rgba_buffer`) as Slint shows it.
pub fn rgba_image(buf: SharedPixelBuffer<Rgba8Pixel>) -> Image {
    Image::from_rgba8_premultiplied(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, Rgba};

    #[test]
    fn sizes_are_physical_pixels() {
        assert_eq!(px((400.0, 225.0), 1.0), (400, 225));
        assert_eq!(px((400.0, 225.0), 2.0), (800, 450));
        assert_eq!(px((208.0, 117.0), 2.0 / 3.0), (139, 78));
        assert_eq!(px((0.2, 0.2), 1.0), (1, 1));
        assert_eq!(contain_size((1600, 400), (540, 240), false), (540, 135));
        assert_eq!(contain_size((100, 50), (540, 240), false), (100, 50));
        assert_eq!(contain_size((100, 50), (540, 240), true), (480, 240));
    }

    #[test]
    fn cover_cuts_the_middle_to_the_shape() {
        // 300x100: a red third, a green third, a blue third.
        let img = RgbImage::from_fn(300, 100, |x, _| match x / 100 {
            0 => Rgb([255, 0, 0]),
            1 => Rgb([0, 255, 0]),
            _ => Rgb([0, 0, 255]),
        });
        let out = cover_rgb(&img, (50, 50));
        assert_eq!(out.dimensions(), (50, 50));
        // Square: the green third alone.
        assert!(out
            .pixels()
            .all(|p| p.0[1] > 240 && p.0[0] < 15 && p.0[2] < 15));
        assert_eq!(cover_rgb(&img, (600, 100)).dimensions(), (600, 100));
    }

    #[test]
    fn shrinking_averages_instead_of_picking() {
        // One-pixel stripes, black and white: nearest-pixel picking at 1/4
        // gives all black or all white; averaging gives grey.
        let img = RgbImage::from_fn(400, 400, |x, _| {
            if x % 2 == 0 {
                Rgb([0, 0, 0])
            } else {
                Rgb([255, 255, 255])
            }
        });
        let out = resize_rgb(&img, (100, 100));
        let p = out.get_pixel(50, 50).0[0];
        assert!((110..=145).contains(&p), "grey, not {p}");
        // Big reductions too (through the area average).
        let p = resize_rgb(&img, (40, 40)).get_pixel(20, 20).0[0];
        assert!((110..=145).contains(&p), "grey, not {p}");
    }

    #[test]
    fn transparent_pixels_dont_darken_the_edges() {
        // White on the left, clear (black, as files often store it) on the
        // right: the edge fades out, still white.
        let img = RgbaImage::from_fn(64, 8, |x, _| {
            if x < 32 {
                Rgba([255, 255, 255, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        let out = resize_rgba(&img, (16, 2));
        for p in out.pixels() {
            let [r, g, b, a] = p.0;
            assert!(r <= a && g <= a && b <= a, "premultiplied: {:?}", p.0);
            // White, once unpremultiplied.
            if a > 16 {
                assert!(r as u32 * 255 / a as u32 >= 240, "{:?}", p.0);
            }
        }
    }

    #[test]
    fn same_size_is_untouched() {
        let img = RgbImage::from_fn(7, 5, |x, y| Rgb([x as u8, y as u8, 9]));
        assert_eq!(resize_rgb(&img, (7, 5)), img);
        assert_eq!(cover_rgb(&img, (7, 5)), img);
    }
}
