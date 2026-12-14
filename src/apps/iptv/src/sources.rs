//! The viewer's playlists, and what publishing them takes: the playlist
//! and its guide fetched (or read, for a copy from a USB drive), the
//! channels matched to the guide, their logos downloaded.

use crate::{m3u, xmltv};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use matte_app::{ChannelSource, LiveChannel, LiveStream, Programme};

/// A playlist answer larger than this is refused.
const PLAYLIST_LIMIT: u64 = 16 << 20;
/// A guide, as downloaded (compressed or not).
const GUIDE_LIMIT: u64 = 96 << 20;
const LOGO_LIMIT: u64 = 2 << 20;
/// Logos fetched in one refresh at most (the rest come next time).
const LOGOS_PER_REFRESH: usize = 400;
/// The guide is kept this far ahead (what the shell keeps).
const GUIDE_AHEAD: i64 = matte_live::GUIDE_DAYS * 86400;

/// A playlist the viewer added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// "1", "2": the start of its channels' ids.
    pub id: String,
    pub name: String,
    /// Where it is: an address…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// …or a copy in the app's folder (from a USB drive), by file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The guide: an address the viewer typed (else the playlist's own)…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_url: Option<String>,
    /// …or a copy, found next to the playlist on its drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_file: Option<String>,
    /// The last refresh: when, what it found, what went wrong.
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub channels: usize,
    /// Channels the guide had programmes for.
    #[serde(default)]
    pub with_guide: usize,
    /// Channels left out (a stream that isn't http(s)).
    #[serde(default)]
    pub skipped: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide_error: Option<String>,
}

/// What a refresh found: the lineup, each channel's guide, and how each
/// playlist went (in the order given).
pub struct Refreshed {
    pub channels: Vec<LiveChannel>,
    pub guides: Vec<(String, Vec<Programme>)>,
    pub sources: Vec<Source>,
}

fn client() -> matte_http::Client {
    matte_http::Client::new(Duration::from_secs(10), Duration::from_secs(120))
}

/// A short, stable name for a URL (a logo's file).
fn hash(s: &str) -> String {
    // FNV-1a, 64 bits.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// A guide's bytes, decompressed if they are gzip.
fn guide_reader(bytes: Vec<u8>) -> Box<dyn std::io::BufRead> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        Box::new(std::io::BufReader::new(flate2::read::GzDecoder::new(
            std::io::Cursor::new(bytes),
        )))
    } else {
        Box::new(std::io::Cursor::new(bytes))
    }
}

/// The name a playlist is given: its address's host, or its file's name.
pub fn name_of(url_or_path: &str) -> String {
    if let Some(rest) = url_or_path.split_once("://").map(|(_, r)| r) {
        let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let host = host.rsplit('@').next().unwrap_or(host);
        return host.split(':').next().unwrap_or(host).to_string();
    }
    Path::new(url_or_path)
        .file_stem()
        .map_or_else(|| url_or_path.into(), |s| s.to_string_lossy().into_owned())
}

/// What the viewer reads when `what` failed: the reason goes to the log, and
/// on screen only when error details are shown.
fn fail(what: &str, reason: impl std::fmt::Display) -> String {
    log::warn!("{what}: {reason}");
    matte_settings::failure(what, reason)
}

/// The playlist's text.
fn playlist_text(s: &Source, dir: &Path) -> Result<String, String> {
    let bytes = match (&s.url, &s.file) {
        (Some(url), _) => client()
            .get(url, &vec![], PLAYLIST_LIMIT)
            .map_err(|e| fail("Couldn't load the playlist", e))?,
        (None, Some(f)) => std::fs::read(dir.join("playlists").join(f))
            .map_err(|e| fail("Couldn't read the playlist's copy", e))?,
        (None, None) => return Err("This playlist has no address".into()),
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The guide's bytes, if the playlist has one.
fn guide_bytes(s: &Source, list: &m3u::Playlist, dir: &Path) -> Option<Result<Vec<u8>, String>> {
    if let Some(f) = &s.guide_file {
        return Some(
            std::fs::read(dir.join("playlists").join(f))
                .map_err(|e| fail("Couldn't read the guide's copy", e)),
        );
    }
    let urls: Vec<&String> = s.guide_url.iter().chain(list.guides.iter()).collect();
    let first = urls.first()?;
    Some(
        client()
            .get(first, &vec![], GUIDE_LIMIT)
            .map_err(|e| fail("Couldn't load the guide", e)),
    )
}

/// A channel's logo, downloaded into `logos/` once (kept across
/// refreshes): its path, or None.
fn logo(url: &str, dir: &Path, budget: &mut usize) -> Option<String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let path = dir.join("logos").join(hash(url));
    if path.is_file() {
        return Some(path.to_string_lossy().into_owned());
    }
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    let bytes = match client().get(url, &vec![], LOGO_LIMIT) {
        Ok(b) => b,
        Err(e) => {
            log::info!("logo {url}: {e}");
            return None;
        }
    };
    // Only pictures the system reads (not SVG).
    if matte_picture::from_bytes(&bytes).is_err() {
        log::info!("logo {url}: not a picture this box reads");
        return None;
    }
    std::fs::create_dir_all(dir.join("logos")).ok()?;
    std::fs::write(&path, bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// What a playlist gave last time it could be read: published again when
/// it can't be (the server is down for a moment).
#[derive(Serialize, Deserialize)]
struct Kept {
    channels: Vec<LiveChannel>,
    guides: Vec<(String, Vec<Programme>)>,
}

fn kept_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("kept").join(format!("{}.json", hash(id)))
}

/// Forget what playlist `id` gave (it was removed).
pub fn forget(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(kept_path(dir, id));
    let _ = std::fs::remove_file(dir.join("playlists").join(format!("{id}.m3u")));
    for x in ["xml", "xml.gz"] {
        let _ = std::fs::remove_file(dir.join("playlists").join(format!("{id}.{x}")));
    }
}

/// Fetch and read every playlist and its guide. Slow: off the UI thread.
pub fn refresh(sources: &[Source], dir: &Path, now: i64) -> Refreshed {
    let mut channels = Vec::new();
    let mut guides = Vec::new();
    let mut out = Vec::new();
    let mut budget = LOGOS_PER_REFRESH;
    let mut number = 0u32;
    for s in sources {
        let mut s = s.clone();
        s.updated_at = now;
        s.error = None;
        s.guide_error = None;
        let before = channels.len();
        let list = match playlist_text(&s, dir).map(|t| m3u::parse(&t)) {
            Ok(l) if l.entries.is_empty() => {
                s.error = Some("No channels in this playlist".into());
                s.channels = 0;
                out.push(s);
                continue;
            }
            Ok(l) => l,
            Err(e) => {
                log::warn!("{}: {e}", s.name);
                // What it gave last time stays on.
                let kept: Option<Kept> = std::fs::read(kept_path(dir, &s.id))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok());
                if let Some(k) = kept {
                    number += k.channels.len() as u32;
                    channels.extend(k.channels);
                    guides.extend(k.guides);
                }
                s.error = Some(e);
                s.channels = channels.len() - before;
                out.push(s);
                continue;
            }
        };
        let entries: Vec<&m3u::Entry> = list
            .entries
            .iter()
            .filter(|e| e.url.starts_with("http://") || e.url.starts_with("https://"))
            .collect();
        s.skipped = list.entries.len() - entries.len();
        // The guide, for the channels of this playlist only.
        let ids: HashSet<String> = entries.iter().map(|e| e.tvg_id.clone()).collect();
        let names: HashSet<String> = entries
            .iter()
            .flat_map(|e| [e.name.to_lowercase(), e.tvg_name.to_lowercase()])
            .collect();
        let guide = match guide_bytes(&s, &list, dir) {
            None => None,
            Some(Err(e)) => {
                log::warn!("{}: {e}", s.name);
                s.guide_error = Some(e);
                None
            }
            Some(Ok(bytes)) => {
                // Channels are matched by id, or by name when the guide
                // has its channels first (as XMLTV files do): every
                // programme of an unknown id is read meanwhile.
                let r = xmltv::read(guide_reader(bytes), now, now + GUIDE_AHEAD, |c| {
                    ids.is_empty() || ids.contains(c) || !names.is_empty()
                });
                match r {
                    Ok(g) => Some(g),
                    Err(e) => {
                        log::warn!("{}: {e}", s.name);
                        s.guide_error = Some(matte_settings::failure("Couldn't read the guide", e));
                        None
                    }
                }
            }
        };
        let mut seen: HashMap<String, u32> = HashMap::new();
        let mut with_guide = 0;
        for e in entries {
            number += 1;
            // Stable within the playlist: its guide id, else its name.
            let key = if e.tvg_id.is_empty() {
                e.name.clone()
            } else {
                e.tvg_id.clone()
            };
            let n = seen.entry(key.clone()).or_default();
            *n += 1;
            let id = if *n == 1 {
                format!("{}/{key}", s.id)
            } else {
                format!("{}/{key}#{n}", s.id)
            };
            let guide_id = guide
                .as_ref()
                .and_then(|g| g.find(&e.tvg_id, &[&e.tvg_name, &e.name]).map(String::from));
            let logo_url = if !e.logo.is_empty() {
                Some(e.logo.clone())
            } else {
                guide_id
                    .as_ref()
                    .and_then(|id| guide.as_ref()?.channels.get(id)?.1.clone())
            };
            let logo = logo_url.and_then(|u| logo(&u, dir, &mut budget));
            let programmes = guide_id
                .as_ref()
                .and_then(|id| guide.as_ref()?.programmes.get(id).cloned())
                .unwrap_or_default();
            if !programmes.is_empty() {
                with_guide += 1;
            }
            channels.push(LiveChannel {
                id: id.clone(),
                number: if e.number.is_empty() {
                    number.to_string()
                } else {
                    e.number.clone()
                },
                name: e.name.chars().take(200).collect(),
                logo,
                groups: e.groups.iter().take(5).cloned().collect(),
                source: ChannelSource::Stream(LiveStream {
                    url: e.url.clone(),
                    headers: e.headers.clone(),
                }),
            });
            guides.push((id, programmes));
        }
        s.channels = channels.len() - before;
        s.with_guide = with_guide;
        let kept = Kept {
            channels: channels[before..].to_vec(),
            guides: guides[before..].to_vec(),
        };
        if let Ok(b) = serde_json::to_vec(&kept) {
            let path = kept_path(dir, &s.id);
            let _ = std::fs::create_dir_all(dir.join("kept"));
            if let Err(e) = std::fs::write(&path, b) {
                log::warn!("{}: {e}", path.display());
            }
        }
        log::info!(
            "{}: {} channels, {} with a guide, {} not http(s)",
            s.name,
            s.channels,
            s.with_guide,
            s.skipped
        );
        out.push(s);
    }
    Refreshed {
        channels,
        guides,
        sources: out,
    }
}

/// Playlists on a USB drive: `.m3u` and `.m3u8` files at its root and one
/// folder down.
pub fn find_playlists(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let is_list = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8"))
    };
    let Ok(rd) = std::fs::read_dir(root) else {
        return out;
    };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                out.extend(
                    rd.filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .filter(|p| is_list(p)),
                );
            }
        } else if is_list(&p) {
            out.push(p);
        }
    }
    out.sort();
    out.truncate(50);
    out
}

/// A guide next to `playlist` on its drive: the same name, `.xml` or
/// `.xml.gz`.
pub fn guide_beside(playlist: &Path) -> Option<PathBuf> {
    let stem = playlist.file_stem()?.to_string_lossy().into_owned();
    let dir = playlist.parent()?;
    ["xml", "xml.gz", "XML"]
        .iter()
        .map(|x| dir.join(format!("{stem}.{x}")))
        .find(|p| p.is_file())
}

/// Copy a file from a drive into the app's folder: its name there.
pub fn keep_copy(from: &Path, dir: &Path, name: &str) -> Result<String, String> {
    let to = dir.join("playlists");
    std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
    let mut f = std::fs::File::open(from).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    f.by_ref()
        .take(GUIDE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > GUIDE_LIMIT {
        return Err("the file is too large".into());
    }
    std::fs::write(to.join(name), bytes).map_err(|e| e.to_string())?;
    Ok(name.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_are_named_by_their_host_or_file() {
        assert_eq!(
            name_of("http://user:pw@iptv.example.com:8080/get.php?x=1"),
            "iptv.example.com"
        );
        assert_eq!(name_of("/run/media/sda1/Channels.m3u"), "Channels");
    }

    #[test]
    fn a_playlist_file_and_its_guide_are_published() {
        let dir = std::env::temp_dir().join(format!("matte-iptv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("playlists")).unwrap();
        std::fs::write(
            dir.join("playlists/1.m3u"),
            "#EXTM3U\n#EXTINF:-1 tvg-id=\"a\",Alpha\nhttp://s/a.ts\n#EXTINF:-1,Beta\nhttp://s/b.ts\n#EXTINF:-1,Beta\nhttp://s/b2.ts\n#EXTINF:-1,Radio\nrtp://239.0.0.1:5000\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("playlists/1.xml"),
            r#"<tv><channel id="b.id"><display-name>Beta</display-name></channel>
<programme start="20251207190000 +0000" stop="20251207200000 +0000" channel="a"><title>A1</title></programme>
<programme start="20251207190000 +0000" stop="20251207200000 +0000" channel="b.id"><title>B1</title></programme></tv>"#,
        )
        .unwrap();
        let s = Source {
            id: "1".into(),
            name: "Test".into(),
            file: Some("1.m3u".into()),
            guide_file: Some("1.xml".into()),
            ..Default::default()
        };
        let r = refresh(&[s], &dir, 1_765_134_000);
        let ids: Vec<&str> = r.channels.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["1/a", "1/Beta", "1/Beta#2"]);
        assert_eq!(r.channels[1].number, "2");
        assert_eq!(r.sources[0].channels, 3);
        assert_eq!(r.sources[0].skipped, 1, "rtp isn't played");
        assert_eq!(r.sources[0].with_guide, 3, "by id, and by name");
        assert_eq!(r.guides[0].1[0].title, "A1");
        assert_eq!(r.guides[1].1[0].title, "B1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
