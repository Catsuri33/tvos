//! Files app: directory listing and the rules for what it shows.
//!
//! Only drives devd reports as volumes are browsable, and only below their
//! mount point: names come from `read_dir` and symlinks are never followed,
//! so nothing outside the drive (system files, settings) can be reached.

use std::cmp::Ordering;
use std::path::Path;
use matte_ipc::{Volume, VolumeState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Video,
    Audio,
    Image,
    Subtitle,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
}

/// Never listed: hidden files and the bookkeeping folders operating systems
/// leave on drives. They are noise on a TV.
const HIDDEN: [&str; 6] = [
    "System Volume Information",
    "$RECYCLE.BIN",
    "$Recycle.Bin",
    "RECYCLER",
    "lost+found",
    "FOUND.000",
];

/// A folder with more entries than this shows the first ones only.
pub const MAX_ENTRIES: usize = 5000;

pub fn kind_of(name: &str) -> Kind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mkv" | "mp4" | "m4v" | "mov" | "avi" | "ts" | "m2ts" | "webm" | "mpg" | "mpeg" | "wmv" => {
            Kind::Video
        }
        "mp3" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wav" | "alac" | "wma" => Kind::Audio,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "bmp" | "tif" | "tiff" => Kind::Image,
        "srt" | "ass" | "ssa" | "vtt" | "sub" | "idx" => Kind::Subtitle,
        _ => Kind::Other,
    }
}

fn visible(name: &str) -> bool {
    !name.starts_with('.') && !HIDDEN.contains(&name)
}

/// Natural, case-insensitive order: "Episode 2" before "Episode 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Folders first, then files, each in natural order.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|x, y| {
        (x.kind != Kind::Folder)
            .cmp(&(y.kind != Kind::Folder))
            .then_with(|| natural_cmp(&x.name, &y.name))
    });
}

pub fn list_dir(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if !visible(&name) {
            continue;
        }
        // symlink_metadata: a link is never followed, so it can't lead off
        // the drive.
        let Ok(meta) = e.path().symlink_metadata() else {
            continue;
        };
        let kind = if meta.is_dir() {
            Kind::Folder
        } else if meta.is_file() {
            kind_of(&name)
        } else {
            continue; // symlinks, devices, sockets
        };
        out.push(Entry {
            name,
            kind,
            size: meta.len(),
        });
        if out.len() >= MAX_ENTRIES {
            log::warn!(
                "files: {} has more than {MAX_ENTRIES} entries; showing the first",
                dir.display()
            );
            break;
        }
    }
    sort(&mut out);
    Ok(out)
}

/// Sizes as drives are sold: decimal units.
pub fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{:.0} {}", v, UNITS[u])
    } else {
        format!("{:.1} {}", v, UNITS[u]).replace(".0 ", " ")
    }
}

pub fn volume_name(v: &Volume) -> String {
    match &v.label {
        Some(l) => l.clone(),
        None => format!("{} drive", fmt_size(v.size_bytes)),
    }
}

/// One line about a volume: format, size, free space, access.
pub fn volume_info(v: &Volume) -> String {
    match &v.state {
        VolumeState::Mounted {
            free_bytes,
            read_only,
            ..
        } => format!(
            "{} · {} · {} free{}",
            v.format,
            fmt_size(v.size_bytes),
            fmt_size(*free_bytes),
            if *read_only { " · Read-only" } else { "" }
        ),
        _ => format!("{} · {}", v.format, fmt_size(v.size_bytes)),
    }
}

/// Why a volume can't be browsed, or `None` if it can.
pub fn unavailable_reason(v: &Volume, supported: &str) -> Option<String> {
    match &v.state {
        VolumeState::Mounted { .. } => None,
        VolumeState::AudioCd { .. } => Some("This is an audio CD: the CD/DVD/Blu-ray app plays it.".into()),
        VolumeState::Unsupported => {
            Some(format!("This drive is formatted as {}, which Matte doesn't read. Supported formats: {supported}.", v.format))
        }
        VolumeState::NotMounted => Some("Drives aren't mounted in development mode (devd runs without --manage).".into()),
        VolumeState::Failed { message } => {
            let what = matte_settings::failure("This drive couldn't be opened", message);
            Some(format!("{what}."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_and_folders_first() {
        let mut v: Vec<Entry> = [
            "Episode 10.mkv",
            "episode 2.mkv",
            "Extras",
            "a.srt",
            "Episode 1.mkv",
        ]
        .iter()
        .map(|n| Entry {
            name: n.to_string(),
            kind: if *n == "Extras" {
                Kind::Folder
            } else {
                kind_of(n)
            },
            size: 0,
        })
        .collect();
        sort(&mut v);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Extras",
                "a.srt",
                "Episode 1.mkv",
                "episode 2.mkv",
                "Episode 10.mkv"
            ]
        );
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("Film.MKV"), Kind::Video);
        assert_eq!(kind_of("song.flac"), Kind::Audio);
        assert_eq!(kind_of("IMG_001.JPG"), Kind::Image);
        assert_eq!(kind_of("notes"), Kind::Other);
    }

    #[test]
    fn sizes_are_decimal() {
        assert_eq!(fmt_size(512), "512 bytes");
        assert_eq!(fmt_size(16_000_000_000), "16 GB");
        assert_eq!(fmt_size(1_536_000), "1.5 MB");
        assert_eq!(fmt_size(734_003_200), "734 MB");
    }

    #[test]
    fn listing_hides_system_clutter_and_never_follows_links() {
        let d = std::env::temp_dir().join(format!("matte-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Movies")).unwrap();
        std::fs::create_dir_all(d.join("System Volume Information")).unwrap();
        std::fs::write(d.join(".hidden"), b"x").unwrap();
        std::fs::write(d.join("clip.mp4"), b"12345").unwrap();
        std::os::unix::fs::symlink("/etc", d.join("etc")).unwrap();
        let v = list_dir(&d).unwrap();
        assert_eq!(
            v,
            vec![
                Entry {
                    name: "Movies".into(),
                    kind: Kind::Folder,
                    size: v[0].size
                },
                Entry {
                    name: "clip.mp4".into(),
                    kind: Kind::Video,
                    size: 5
                },
            ]
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
