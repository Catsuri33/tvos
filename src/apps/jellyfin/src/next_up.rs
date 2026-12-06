//! Jellyfin's Next up on Home: the next episode of each show being
//! watched, published as Home's Up next row (decision 0022,
//! docs/apps/content.md). Picking a card opens `jellyfin://item/<id>`
//! here, which plays it from where it was left.
//!
//! Home shows the row while Jellyfin isn't running, so it is refreshed
//! when the app starts signed in, after signing in and after playback;
//! signing out takes it off Home.

use crate::api::{Api, Item};
use std::path::{Path, PathBuf};
use tvos_app::{Channel, ChannelKind, ContentItem};
use tvos_http::Error;

/// The channel's id, unique within the app.
pub const CHANNEL: &str = "next-up";
/// Cards in the row: a glance, not the library.
const SHOWN: usize = 10;
/// Card stills, 16:9 at their size on Home (the shell scales them to fit).
const STILL: (u32, u32) = (400, 225);
/// The URIs the cards open, `jellyfin://item/<id>`.
const ITEM_URI: &str = "jellyfin://item/";

/// The URI that opens `id`.
pub fn uri(id: &str) -> String {
    format!("{ITEM_URI}{id}")
}

/// The item a `jellyfin://item/<id>` URI names.
pub fn item_of(uri: &str) -> Option<&str> {
    uri.strip_prefix(ITEM_URI)
        .map(|id| id.trim_end_matches('/'))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

/// Where the cards' stills are kept: Home reads them while Jellyfin isn't
/// running.
pub fn dir(data: &Path) -> PathBuf {
    data.join("next-up")
}

/// Fetch Next up and the stills of its episodes into `dir` (on a worker
/// thread). Stills of episodes no longer listed are deleted.
pub fn fetch(api: &Api, dir: &Path) -> Result<Vec<(Item, Option<PathBuf>)>, Error> {
    let items = api.next_up(SHOWN)?.items;
    let _ = std::fs::create_dir_all(dir);
    let mut out = Vec::new();
    for item in items {
        let path = dir.join(format!("{}.jpg", item.id));
        let still = if path.exists() {
            Some(path)
        } else if item.has_poster() {
            match api.poster(&item.id, STILL.0, STILL.1) {
                Ok(bytes) => match std::fs::write(&path, bytes) {
                    Ok(()) => Some(path),
                    Err(e) => {
                        log::warn!("jellyfin: {}: {e}", path.display());
                        None
                    }
                },
                // The card shows its title instead.
                Err(e) => {
                    log::info!("jellyfin: no still for a Next up episode: {e}");
                    None
                }
            }
        } else {
            None
        };
        out.push((item, still));
    }
    forget_others(dir, &out);
    Ok(out)
}

/// Delete the stills of episodes that aren't in `kept`.
fn forget_others(dir: &Path, kept: &[(Item, Option<PathBuf>)]) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if !kept.iter().any(|(_, s)| s.as_deref() == Some(p.as_path())) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Everything about the row goes: signed out, or server forgotten.
pub fn forget(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// "S2 · E4 · The Episode" under the show's name.
fn episode_line(i: &Item) -> String {
    match (i.parent_index_number, i.index_number) {
        (Some(s), Some(e)) => format!("S{s} · E{e} · {}", i.name),
        (None, Some(e)) => format!("E{e} · {}", i.name),
        _ => i.name.clone(),
    }
}

/// Home's Up next row from Next up.
pub fn channel(items: &[(Item, Option<PathBuf>)]) -> Channel {
    Channel {
        id: CHANNEL.into(),
        kind: ChannelKind::UpNext,
        title: "Next up".into(),
        items: items
            .iter()
            .map(|(i, still)| ContentItem {
                id: i.id.clone(),
                title: if i.series_name.is_empty() {
                    i.name.clone()
                } else {
                    i.series_name.clone()
                },
                subtitle: episode_line(i),
                uri: uri(&i.id),
                image: still.as_ref().map(|p| p.to_string_lossy().into_owned()),
                // Left in the middle: how far.
                progress: (i.resume_ms() > 0).then(|| i.progress()),
                ..Default::default()
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: &str, series: &str, s: u32, e: u32, name: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "Id": id, "Name": name, "Type": "Episode", "SeriesName": series,
            "ParentIndexNumber": s, "IndexNumber": e, "RunTimeTicks": 36_000_000_000u64,
            "UserData": { "PlaybackPositionTicks": 9_000_000_000u64 }
        }))
        .unwrap()
    }

    #[test]
    fn the_row_names_the_show_and_opens_the_episode() {
        let id = "0123456789abcdef0123456789abcdef";
        let items = vec![(
            episode(id, "Severance", 2, 4, "Woe's Hollow"),
            Some(PathBuf::from("/data/app-data/tvos.jellyfin/next-up/x.jpg")),
        )];
        let c = channel(&items);
        assert_eq!((c.id.as_str(), c.kind), (CHANNEL, ChannelKind::UpNext));
        let card = &c.items[0];
        assert_eq!(card.title, "Severance");
        assert_eq!(card.subtitle, "S2 · E4 · Woe's Hollow");
        assert_eq!(card.uri, format!("jellyfin://item/{id}"));
        assert_eq!(card.progress, Some(0.25), "left a quarter of the way in");
        assert_eq!(
            card.image.as_deref(),
            Some("/data/app-data/tvos.jellyfin/next-up/x.jpg")
        );
        assert_eq!(item_of(&card.uri), Some(id));
    }

    #[test]
    fn only_item_uris_are_understood() {
        assert_eq!(item_of("jellyfin://item/abc/"), Some("abc"));
        assert_eq!(item_of("jellyfin://item/"), None);
        assert_eq!(item_of("jellyfin://item/a/b"), None);
        assert_eq!(item_of("jellyfin://show/abc"), None);
        assert_eq!(item_of("https://example.com"), None);
    }
}
