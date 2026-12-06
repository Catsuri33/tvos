//! What the store fetches to browse (repository files, pictures), kept on
//! disk with its ETag (decision 0028): browsing works offline, and a
//! refresh asks the server only whether the copy kept is still current.

use std::path::{Path, PathBuf};
use std::time::Duration;
use tvos_http::{Client, Fetched};

/// A folder of copies, by URL.
#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: &Path) -> Self {
        Cache {
            dir: dir.to_path_buf(),
        }
    }

    fn path(&self, url: &str) -> PathBuf {
        self.dir.join(&crate::install::sha256(url.as_bytes())[..32])
    }

    /// The copy kept of `url`, if there is one.
    pub fn kept(&self, url: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(url)).ok()
    }

    /// `url`, fresh: the copy kept when the server says it is current.
    pub fn fetch(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let path = self.path(url);
        let tag_path = path.with_extension("etag");
        let tag = std::fs::read_to_string(&tag_path)
            .ok()
            .filter(|_| path.exists());
        let client = Client::new(Duration::from_secs(10), Duration::from_secs(30));
        match client.get_cached(url, &Vec::new(), limit, tag.as_deref()) {
            Ok(Fetched::NotModified) => std::fs::read(&path).map_err(|e| e.to_string()),
            Ok(Fetched::Body { bytes, etag, .. }) => {
                let _ = std::fs::create_dir_all(&self.dir);
                let tmp = path.with_extension("new");
                if std::fs::write(&tmp, &bytes)
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .is_ok()
                {
                    match etag {
                        Some(e) => {
                            let _ = std::fs::write(&tag_path, e);
                        }
                        None => {
                            let _ = std::fs::remove_file(&tag_path);
                        }
                    }
                }
                Ok(bytes)
            }
            Err(tvos_http::Error::Status(404)) => Err("there is no such file (404)".into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The largest picture decoded, in bytes once decoded.
const MAX_DECODE: u64 = 96 << 20;

/// Decode a picture (PNG, JPEG, WebP) and scale it down to cover `w`×`h`
/// at most, for the UI thread to show.
pub fn picture(
    bytes: &[u8],
    (w, h): (u32, u32),
) -> Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
    let (iw, ih) = img.dimensions();
    let scale = (w as f64 / iw as f64).max(h as f64 / ih as f64).min(1.0);
    let (tw, th) = (
        ((iw as f64 * scale).round() as u32).max(1),
        ((ih as f64 * scale).round() as u32).max(1),
    );
    let img = if (tw, th) == (iw, ih) {
        img
    } else {
        image::imageops::thumbnail(&img, tw, th)
    };
    Ok(slint::SharedPixelBuffer::clone_from_slice(
        img.as_raw(),
        tw,
        th,
    ))
}
