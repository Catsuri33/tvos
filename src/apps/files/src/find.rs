//! Answers to the system's search (decision 0047): the videos and songs of
//! every mounted drive, by name.
//!
//! The drives are walked once for a run and the names kept: the viewer
//! types on, and each letter is another search. The walk is bounded in time
//! and number, never leaves the drives (links aren't followed, as in `fs`),
//! and starts with the folders nearest the top.

use crate::fs::{self, Kind};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tvos_app::search::{fold, matches};
use tvos_app::ContentItem;

/// The shell gives up on an app after 5 s (search.toml): a drive that takes
/// longer to walk is answered for with what was seen.
pub const WALK_MAX: Duration = Duration::from_secs(3);
const FILES_MAX: usize = 50_000;
/// Folders inside folders.
const DEPTH_MAX: usize = 16;

/// A drive to look in: its name, and where it is mounted.
pub type Drive = (String, PathBuf);

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    folded: String,
    title: String,
    /// Its drive, and its folder there.
    place: String,
    path: PathBuf,
}

/// Every video and song on `drives`, and whether all were seen.
pub fn walk(drives: &[Drive], limit: Duration) -> (Vec<File>, bool) {
    let until = Instant::now() + limit;
    let mut out = Vec::new();
    let mut folders: VecDeque<(&str, PathBuf, usize)> = drives
        .iter()
        .map(|(name, path)| (name.as_str(), path.clone(), 0))
        .collect();
    while let Some((drive, dir, depth)) = folders.pop_front() {
        if Instant::now() >= until || out.len() >= FILES_MAX {
            return (out, false);
        }
        let entries = match fs::list_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                log::warn!("files: search: {e}");
                continue;
            }
        };
        for e in entries {
            let path = dir.join(&e.name);
            match e.kind {
                Kind::Folder if depth < DEPTH_MAX => folders.push_back((drive, path, depth + 1)),
                Kind::Video | Kind::Audio => {
                    let title = Path::new(&e.name)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| e.name.clone());
                    let place = match dir.file_name().filter(|_| depth > 0) {
                        Some(folder) => format!("{drive} · {}", folder.to_string_lossy()),
                        None => drive.to_string(),
                    };
                    out.push(File {
                        folded: fold(&title),
                        title,
                        place,
                        path,
                    });
                }
                _ => {}
            }
        }
    }
    (out, true)
}

/// The files whose name answers `query`, the best first.
pub fn search(files: &[File], query: &str, limit: usize) -> Vec<ContentItem> {
    let query = fold(query);
    let mut found: Vec<_> = files
        .iter()
        .filter_map(|f| Some((matches(&query, &f.folded)?, f)))
        .collect();
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| fs::natural_cmp(&x.title, &y.title)));
    found
        .into_iter()
        .take(limit)
        .map(|(_, f)| {
            let uri = tvos_app::uri::file_uri(&f.path);
            ContentItem {
                id: uri.clone(),
                title: f.title.clone(),
                subtitle: f.place.clone(),
                uri,
                ..Default::default()
            }
        })
        // The shell refuses an answer with a longer link in it.
        .filter(|i| i.uri.len() <= 500 && i.title.len() <= 500 && i.subtitle.len() <= 500)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive() -> PathBuf {
        let d = std::env::temp_dir().join(format!("tvos-files-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Films/Été")).unwrap();
        for f in [
            "Alien.mkv",
            "Films/Aliens (1986).mkv",
            "Films/Été/Amélie.mp4",
            "Films/Alien.srt",
            "Films/.Alien hidden.mkv",
        ] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        // A link out of the drive, or round in it, is never followed.
        std::os::unix::fs::symlink(&d, d.join("Films/loop")).unwrap();
        d
    }

    #[test]
    fn finds_videos_and_songs_by_name() {
        let d = drive();
        let (files, all) = walk(&[("STICK".into(), d.clone())], WALK_MAX);
        assert!(all);
        assert_eq!(files.len(), 3, "{files:?}");

        let f = search(&files, "alien", 20);
        assert_eq!(
            f.iter()
                .map(|i| (i.title.as_str(), i.subtitle.as_str()))
                .collect::<Vec<_>>(),
            [("Alien", "STICK"), ("Aliens (1986)", "STICK · Films")]
        );
        assert_eq!(
            tvos_app::uri::file_path(&f[1].uri),
            Some(d.join("Films/Aliens (1986).mkv"))
        );
        assert_eq!(search(&files, "AMELIE", 20)[0].title, "Amélie");
        assert_eq!(search(&files, "alien", 1).len(), 1);
        assert!(search(&files, "nothing", 20).is_empty());

        // No time left: what was seen, and that it isn't all.
        let (seen, all) = walk(&[("STICK".into(), d.clone())], Duration::ZERO);
        assert!(seen.is_empty() && !all);
        let _ = std::fs::remove_dir_all(&d);
    }
}
