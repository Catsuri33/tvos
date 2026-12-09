//! Where the viewer stopped in each video, kept in the app's data folder,
//! and the Continue watching channel made from it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use matte_app::{Channel, ChannelKind, ContentItem};

/// Stopped before this, nothing is kept: the viewer only had a look.
const MIN_KEPT_MS: u64 = 30_000;
/// Stopped this close to the end (or past 95 %), it counts as watched.
const END_MS: u64 = 120_000;
/// Titles kept, newest first.
const KEPT: usize = 20;
/// Shown on Home.
const SHOWN: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub position_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Default)]
pub struct Progress {
    path: PathBuf,
    /// Newest first.
    pub entries: Vec<Entry>,
}

impl Progress {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("progress.json");
        let entries = match std::fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
                log::warn!("{}: {e}; starting afresh", path.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self { path, entries }
    }

    /// Where to start `uri` again (0: from the beginning).
    pub fn resume_at(&self, uri: &str) -> u64 {
        self.entries
            .iter()
            .find(|e| e.uri == uri)
            .map_or(0, |e| e.position_ms)
    }

    /// Playback of `entry` stopped at its position: keep it (first), or
    /// forget it if it was barely started or watched to the end. Whether
    /// anything changed.
    pub fn stopped(&mut self, entry: Entry, finished: bool) -> bool {
        let before = self.entries.clone();
        self.entries.retain(|e| e.uri != entry.uri);
        let near_end = entry.duration_ms > 0
            && (entry.position_ms + END_MS >= entry.duration_ms
                || entry.position_ms * 20 >= entry.duration_ms * 19);
        if !finished && !near_end && entry.position_ms >= MIN_KEPT_MS {
            self.entries.insert(0, entry);
            self.entries.truncate(KEPT);
        }
        if self.entries == before {
            return false;
        }
        let text = serde_json::to_string_pretty(&self.entries).unwrap_or_default();
        let tmp = self.path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.path))
        {
            log::warn!("{}: {e}", self.path.display());
        }
        true
    }

    /// The channel Home shows.
    pub fn channel(&self) -> Channel {
        Channel {
            id: "continue".into(),
            kind: ChannelKind::ContinueWatching,
            title: "Continue watching".into(),
            items: self
                .entries
                .iter()
                .take(SHOWN)
                .map(|e| ContentItem {
                    id: e.uri.clone(),
                    title: e.title.clone(),
                    subtitle: e.subtitle.clone(),
                    uri: e.uri.clone(),
                    progress: (e.duration_ms > 0)
                        .then(|| (e.position_ms as f32 / e.duration_ms as f32).clamp(0.0, 1.0)),
                    ..Default::default()
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(uri: &str, pos: u64) -> Entry {
        Entry {
            uri: uri.into(),
            title: "T".into(),
            subtitle: String::new(),
            position_ms: pos,
            duration_ms: 3_600_000,
        }
    }

    #[test]
    fn keeps_what_was_left_midway_newest_first() {
        let dir = std::env::temp_dir().join(format!("matte-files-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = Progress::open(&dir);
        assert!(
            !p.stopped(entry("file:///a", 10_000), false),
            "barely started"
        );
        assert!(p.stopped(entry("file:///a", 600_000), false));
        assert!(p.stopped(entry("file:///b", 60_000), false));
        assert_eq!(
            p.entries.iter().map(|e| e.uri.as_str()).collect::<Vec<_>>(),
            ["file:///b", "file:///a"]
        );
        assert_eq!(p.resume_at("file:///a"), 600_000);
        // Kept on disk.
        assert_eq!(Progress::open(&dir).entries, p.entries);
        // Watched to the end (or nearly): forgotten.
        assert!(p.stopped(entry("file:///a", 3_550_000), false));
        assert!(p.stopped(entry("file:///b", 100_000), true));
        assert!(p.entries.is_empty());
        let c = p.channel();
        assert_eq!(c.kind, ChannelKind::ContinueWatching);
        assert!(c.items.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_channel_shows_progress() {
        let mut p = Progress::default();
        p.entries.push(entry("file:///a", 900_000));
        let c = p.channel();
        assert_eq!(c.items[0].progress, Some(0.25));
        assert_eq!(c.items[0].uri, "file:///a");
    }
}
