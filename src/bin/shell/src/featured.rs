//! Featured titles: the films and series shown full screen on Home, one
//! after the other.
//!
//! They come from a folder holding `featured.toml` and the backdrop images
//! it names (`$TVOS_FEATURED_DIR`, else `/usr/share/tvos/featured`). For
//! now it is a fixed stand-in shipped with the system; an online catalogue
//! (TMDB) will fill a folder of the same shape later.
//!
//! Pictures are decoded once, off the UI thread: backdrops scaled to fill
//! the 1920x1080 stage, logos trimmed of their transparent margins and
//! scaled to fit where the title goes. Drawing them is then a copy.

use serde::Deserialize;
use slint::{Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};

/// The stage the UI is drawn on (the platform scales it to the screen).
const STAGE: (u32, u32) = (1920, 1080);
/// The most room a logo takes, in place of the title: every title about
/// as wide, a tall logo (Blade Runner 2099's) limited by the height.
const LOGO_BOX: (u32, u32) = (540, 240);
/// Memory one picture may take while decoding: a huge file is refused (a
/// logo then falls back to the text title) rather than starve the box.
const MAX_DECODE_BYTES: u64 = 96 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Movie,
    Series,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub title: String,
    pub kind: Kind,
    pub year: u32,
    #[serde(default)]
    pub genres: Vec<String>,
    /// Films only.
    pub runtime_min: Option<u32>,
    /// Series only.
    pub seasons: Option<u32>,
    /// Age rating, as given ("12", "TV-14").
    pub rating: Option<String>,
    pub overview: String,
    /// Image file, next to featured.toml.
    pub backdrop: String,
    /// The title as a picture (transparent around it), shown in place of
    /// the text title when it loads. Optional: the text title otherwise.
    pub logo: Option<String>,
    /// Where it comes from ("movie/1368337"), for later.
    pub tmdb: Option<String>,
    /// What Watch opens (with the app that handles it). None: Watch says
    /// there is nothing to open yet.
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    item: Vec<Item>,
}

/// A title ready to show: its details and its backdrop at stage size.
pub struct Featured {
    pub item: Item,
    pub backdrop: SharedPixelBuffer<Rgb8Pixel>,
    /// At its size on the stage, at most `LOGO_BOX`.
    pub logo: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

pub fn dir() -> PathBuf {
    std::env::var_os("TVOS_FEATURED_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/tvos/featured"))
}

/// Every title in `dir` whose backdrop loads, in the file's order. No
/// folder or no file: none (Home shows its apps alone).
#[cfg(test)]
pub fn load(dir: &Path) -> Vec<Featured> {
    let mut all = Vec::new();
    load_each(dir, |f| all.push(f));
    all
}

/// Like `load`, handing each title to `f` as soon as its pictures are
/// decoded (Home shows the first one without waiting for the others).
/// How many there were.
pub fn load_each(dir: &Path, mut f: impl FnMut(Featured)) -> usize {
    let path = dir.join("featured.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            log::info!("featured: {}: {e}; none shown", path.display());
            return 0;
        }
    };
    let file: File = match toml::from_str(&text) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("featured: {}: {e}", path.display());
            return 0;
        }
    };
    let mut count = 0;
    for t in file.item.into_iter().filter_map(|item| prepare(item, dir)) {
        count += 1;
        f(t);
    }
    count
}

/// Decode a title's pictures (paths relative to `dir`, or absolute): none
/// if its backdrop doesn't load.
pub fn prepare(item: Item, dir: &Path) -> Option<Featured> {
    let backdrop = match backdrop(&dir.join(&item.backdrop)) {
        Ok(b) => b,
        Err(e) => {
            log::warn!("featured: {}: {}: {e}", item.title, item.backdrop);
            return None;
        }
    };
    let logo = item.logo.as_ref().and_then(|l| match logo(&dir.join(l)) {
        Ok(l) => Some(l),
        Err(e) => {
            log::warn!("featured: {}: {l}: {e}; the text title instead", item.title);
            None
        }
    });
    Some(Featured {
        item,
        backdrop,
        logo,
    })
}

/// A featured title an app published (decision 0022), as Home shows them.
pub fn from_app(title: &str, uri: &str, d: &tvos_ipc::app::FeaturedDetails) -> Item {
    Item {
        title: title.into(),
        kind: if d.kind == "series" {
            Kind::Series
        } else {
            Kind::Movie
        },
        year: d.year,
        genres: d.genres.clone(),
        runtime_min: d.runtime_min,
        seasons: d.seasons,
        rating: d.rating.clone(),
        overview: d.overview.clone(),
        backdrop: d.backdrop.clone(),
        logo: d.logo.clone(),
        tmdb: None,
        uri: (!uri.is_empty()).then(|| uri.to_string()),
    }
}

fn decode(path: &Path) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

/// Decode a logo, cut its transparent margins and scale it down to fit
/// `LOGO_BOX` (never up).
fn logo(path: &Path) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
    let img = decode(path)?.into_rgba8();
    let (w, h) = img.dimensions();
    // The smallest rectangle holding every pixel that isn't (almost) clear.
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 8 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return Err("fully transparent".into());
    }
    let img = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
    let (w, h) = img.dimensions();
    let scale = (LOGO_BOX.0 as f64 / w as f64)
        .min(LOGO_BOX.1 as f64 / h as f64)
        .min(1.0);
    let (tw, th) = (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    );
    let img = if (tw, th) == (w, h) {
        img
    } else {
        image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle)
    };
    Ok(SharedPixelBuffer::clone_from_slice(img.as_raw(), tw, th))
}

/// Decode an image and scale it to fill the stage, cropped in the middle.
fn backdrop(path: &Path) -> Result<SharedPixelBuffer<Rgb8Pixel>, String> {
    let img = decode(path)?.into_rgb8();
    let (w, h) = img.dimensions();
    let (sw, sh) = STAGE;
    // Scale so it covers the stage, then cut the overflow off both sides.
    let scale = (sw as f64 / w as f64).max(sh as f64 / h as f64);
    let (tw, th) = (
        ((w as f64 * scale).round() as u32).max(sw),
        ((h as f64 * scale).round() as u32).max(sh),
    );
    let scaled = if (tw, th) == (w, h) {
        img
    } else {
        image::imageops::thumbnail(&img, tw, th)
    };
    let mut cropped =
        image::imageops::crop_imm(&scaled, (tw - sw) / 2, (th - sh) / 2, sw, sh).to_image();
    shade(&mut cropped);
    Ok(SharedPixelBuffer::clone_from_slice(
        cropped.as_raw(),
        sw,
        sh,
    ))
}

/// The shades Home draws over a backdrop so its text and apps read on any
/// picture, computed into the picture once instead of blended over it at
/// every redraw: one along the left (where the title and overview are),
/// one up from the bottom (the apps), a lighter one down from the top (the
/// top bar). All are the ground colour (`Theme.ground`, also what's behind
/// the pictures, so the dissolve between two shaded pictures looks as it
/// did with the shades over both). The stops are the gradients home.slint
/// had; positions are taken at pixel centres, as Slint does.
const SHADES: [Shade; 3] = [
    // @linear-gradient(90deg, #0B0D10E6 0%, #0B0D10A6 30%, #0B0D1000 62%), full stage
    Shade {
        length: STAGE.0,
        stops: &[(0.0, 0xE6), (0.30, 0xA6), (0.62, 0x00)],
    },
    // @linear-gradient(0deg, #0B0D10 0%, #0B0D10E0 22%, #0B0D1000 52%), full stage, from the bottom
    Shade {
        length: STAGE.1,
        stops: &[(0.0, 0xFF), (0.22, 0xE0), (0.52, 0x00)],
    },
    // @linear-gradient(180deg, #0B0D1099 0%, #0B0D1000 100%), the top 200 px
    Shade {
        length: 200,
        stops: &[(0.0, 0x99), (1.0, 0x00)],
    },
];

/// `Theme.ground`.
const GROUND: [f32; 3] = [11.0, 13.0, 16.0];

/// A gradient of the ground colour, its alpha going through `stops`
/// (position along the gradient, alpha).
struct Shade {
    /// Pixels the gradient spans.
    length: u32,
    stops: &'static [(f32, u8)],
}

impl Shade {
    /// Alpha (0..=1) at position `t` along the gradient.
    fn alpha(&self, t: f32) -> f32 {
        let s = self.stops;
        if t <= s[0].0 {
            return s[0].1 as f32 / 255.0;
        }
        for w in s.windows(2) {
            let ((p0, a0), (p1, a1)) = (w[0], w[1]);
            if t <= p1 {
                let f = if p1 > p0 { (t - p0) / (p1 - p0) } else { 1.0 };
                return (a0 as f32 + (a1 as f32 - a0 as f32) * f) / 255.0;
            }
        }
        s[s.len() - 1].1 as f32 / 255.0
    }
}

/// Lay the shades into a stage-sized backdrop, in drawing order: the
/// ground over the picture with the shade's alpha, then the next shade
/// over that. Over is linear in the colour under it, so together they come
/// to `ground * (1 - keep) + pixel * keep`, where `keep` is the product of
/// each shade's `1 - alpha`: a factor per column (the horizontal shade)
/// times a factor per row (the other two).
fn shade(img: &mut image::RgbImage) {
    let (w, h) = img.dimensions();
    let at = |s: &Shade, i: u32| s.alpha((i as f32 + 0.5) / s.length as f32);
    let cols: Vec<f32> = (0..w).map(|x| 1.0 - at(&SHADES[0], x)).collect();
    let rows: Vec<f32> = (0..h)
        .map(|y| {
            // 0deg: from the bottom edge up; 180deg: from the top down,
            // over its own height only.
            let bottom = 1.0 - at(&SHADES[1], h - 1 - y);
            let top = if y < SHADES[2].length {
                1.0 - at(&SHADES[2], y)
            } else {
                1.0
            };
            bottom * top
        })
        .collect();
    for (y, row) in img.rows_mut().enumerate() {
        for (x, p) in row.enumerate() {
            let keep = cols[x] * rows[y];
            for c in 0..3 {
                p[c] = (GROUND[c] * (1.0 - keep) + p[c] as f32 * keep)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// The line under the title: "2026 · Film · Adventure, Action · 2h 52m · 12".
pub fn details(i: &Item) -> String {
    let mut parts = vec![i.year.to_string()];
    parts.push(match i.kind {
        Kind::Movie => "Film".into(),
        Kind::Series => "Series".into(),
    });
    if !i.genres.is_empty() {
        parts.push(i.genres.join(", "));
    }
    match (i.kind, i.runtime_min, i.seasons) {
        (Kind::Movie, Some(m), _) if m >= 60 => parts.push(format!("{}h {:02}m", m / 60, m % 60)),
        (Kind::Movie, Some(m), _) => parts.push(format!("{m}m")),
        (Kind::Series, _, Some(1)) => parts.push("1 season".into()),
        (Kind::Series, _, Some(n)) => parts.push(format!("{n} seasons")),
        _ => {}
    }
    if let Some(r) = &i.rating {
        parts.push(r.clone());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/featured")
    }

    #[test]
    fn shipped_list_parses() {
        let f: File =
            toml::from_str(&std::fs::read_to_string(shipped().join("featured.toml")).unwrap())
                .unwrap();
        assert_eq!(f.item.len(), 3);
        assert_eq!(
            details(&f.item[0]),
            "2026 · Film · Adventure, Action, Fantasy · 2h 52m · 12"
        );
        assert_eq!(
            details(&f.item[2]),
            "2026 · Series · Sci-fi & Fantasy, Drama · 1 season · TV-14"
        );
    }

    #[test]
    fn logos_are_trimmed_and_fit_the_box() {
        let dir = std::env::temp_dir().join(format!("tvos-logo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 2000x1000, transparent but for a 1600x400 block at (100, 50).
        let mut img = image::RgbaImage::new(2000, 1000);
        for y in 50..450 {
            for x in 100..1700 {
                img.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let path = dir.join("logo.png");
        img.save(&path).unwrap();
        let l = logo(&path).unwrap();
        assert_eq!(
            (l.width(), l.height()),
            (540, 135),
            "trimmed to 1600x400, then fit 540 wide"
        );
        let clear = dir.join("clear.png");
        image::RgbaImage::new(10, 10).save(&clear).unwrap();
        assert!(logo(&clear).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn shades_are_laid_into_the_backdrop() {
        let mut img = image::RgbImage::from_pixel(STAGE.0, STAGE.1, image::Rgb([200, 100, 50]));
        shade(&mut img);
        // The bottom row is all ground; right of the left shade and between
        // the top and bottom ones, the picture is as it was.
        assert_eq!(img.get_pixel(1900, STAGE.1 - 1).0, [11, 13, 16]);
        assert_eq!(img.get_pixel(1900, 400).0, [200, 100, 50]);
        // The left edge, halfway down: 0xE6 of ground over the picture.
        let k = 0xE6 as f32 / 255.0;
        let want = |g: f32, p: f32| (g * k + p * (1.0 - k)).round() as u8;
        let p = img.get_pixel(0, 400).0;
        assert!((p[0] as i32 - want(11.0, 200.0) as i32).abs() <= 1, "{p:?}");
        // Under the top bar: 0x99 at the very top, fading out by 200 px.
        assert!(img.get_pixel(1900, 0).0[0] < 130);
        assert_eq!(img.get_pixel(1900, 200).0, [200, 100, 50]);
    }

    #[test]
    fn missing_folder_means_none() {
        assert!(load(Path::new("/nonexistent/featured")).is_empty());
    }
}
