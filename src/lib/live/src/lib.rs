//! Live TV (decision 0034): what channel providers publish, their channels
//! and guides, kept on the data partition by the shell, which is the only
//! one to write here, and read by the TV app (and the shell itself, for the
//! player's banner and Home's On now row).
//!
//! ```text
//! <data>/live/
//!   providers/<app id>/lineup.json         the channels and when they came
//!   providers/<app id>/guide/<hex id>.json  one channel's programmes
//!   viewer.json                             favourites, channels watched
//! ```
//!
//! Files are replaced whole (written aside, then renamed): a reader never
//! sees half of one. A lineup can hold credentials (a stream's headers):
//! the files are the shell's user's only.

pub mod time;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
pub use matte_ipc::app::{ChannelRef, ChannelSource, LiveChannel, LiveStream, Programme};

/// One provider's channels: more is refused, not cut, so it finds out.
pub const MAX_CHANNELS: usize = 3000;
/// One channel's programmes, once those out of the window are dropped.
pub const MAX_PROGRAMMES: usize = 2000;
const MAX_TEXT: usize = 500;
const MAX_DESCRIPTION: usize = 4000;
const MAX_ID: usize = 200;
const MAX_URL: usize = 4096;
/// A programme longer than this is a mistake (a filler with no end).
const MAX_PROGRAMME_SECS: i64 = 48 * 3600;
/// The guide goes this far ahead: programmes starting later are dropped.
pub const GUIDE_DAYS: i64 = 7;
/// What a provider published is asked for again (`RefreshLineup`) once it
/// is this old, when the TV app opens.
pub const STALE_SECS: i64 = 12 * 3600;
/// Channels watched kept, the latest first.
pub const RECENT_KEPT: usize = 20;

/// One provider's channels, as kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lineup {
    /// When it was published last, in seconds since 1970.
    pub published_at: i64,
    /// In the order they are listed: by number, then by name.
    pub channels: Vec<LiveChannel>,
}

/// The viewer's channels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Viewer {
    #[serde(default)]
    pub favourites: Vec<ChannelRef>,
    /// Channels watched, the latest first.
    #[serde(default)]
    pub recent: Vec<Watched>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    #[serde(flatten)]
    pub channel: ChannelRef,
    /// When it was last tuned to, in seconds since 1970.
    pub at: i64,
}

impl Viewer {
    pub fn is_favourite(&self, c: &ChannelRef) -> bool {
        self.favourites.contains(c)
    }
}

/// The live TV kept on disk.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

/// The `tv://` URI of a channel, which the TV app opens (Home's On now
/// row): `tv://channel/<provider>/<channel id, escaped>`.
pub fn uri(c: &ChannelRef) -> String {
    format!(
        "tv://channel/{}/{}",
        escape(&c.provider),
        escape(&c.channel)
    )
}

/// The channel a `tv://channel/…` URI names.
pub fn parse_uri(uri: &str) -> Option<ChannelRef> {
    let rest = uri
        .get(..13)
        .filter(|s| s.eq_ignore_ascii_case("tv://channel/"))
        .map(|_| &uri[13..])?;
    let (provider, channel) = rest.split_once('/')?;
    let (provider, channel) = (unescape(provider)?, unescape(channel)?);
    (!provider.is_empty() && !channel.is_empty()).then_some(ChannelRef { provider, channel })
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unescape(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The programme on at `t`, and the one after it.
pub fn now_next(guide: &[Programme], t: i64) -> (Option<&Programme>, Option<&Programme>) {
    let i = guide.partition_point(|p| p.end <= t);
    match guide.get(i) {
        Some(p) if p.start <= t => (Some(p), guide.get(i + 1)),
        next => (None, next),
    }
}

/// How channel numbers sort: "2" before "10", "5.1" after "5".
fn number_key(n: &str) -> Vec<u64> {
    n.split(['.', '-', ' '])
        .map(|p| p.trim().parse().unwrap_or(u64::MAX))
        .collect()
}

/// Channels in the order they are listed: numbered ones by number, then
/// the others by name.
pub fn sort_channels(channels: &mut [LiveChannel]) {
    channels.sort_by(|a, b| {
        (a.number.is_empty(), number_key(&a.number))
            .cmp(&(b.number.is_empty(), number_key(&b.number)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// A path the shell reads for an app: absolute.
fn absolute(what: &str, p: &Option<String>) -> Result<(), String> {
    match p {
        Some(p) if !Path::new(p).is_absolute() => Err(format!("{what} {p} isn't an absolute path")),
        _ => Ok(()),
    }
}

fn check_channel(c: &LiveChannel) -> Result<(), String> {
    let long = |s: &str| s.len() > MAX_TEXT;
    if c.id.is_empty() || c.id.len() > MAX_ID {
        return Err(format!("channel `{}`: an id of 1 to {MAX_ID} bytes", c.id));
    }
    if c.name.trim().is_empty() || long(&c.name) || long(&c.number) {
        return Err(format!("channel `{}`: a name, and short texts", c.id));
    }
    if c.groups.len() > 20 || c.groups.iter().any(|g| long(g)) {
        return Err(format!("channel `{}`: at most 20 short groups", c.id));
    }
    absolute(&format!("channel `{}`: logo", c.id), &c.logo)?;
    if let ChannelSource::Stream(s) = &c.source {
        let scheme = s.url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
        if !matches!(scheme.as_deref(), Some("http" | "https")) || s.url.len() > MAX_URL {
            return Err(format!(
                "channel `{}`: its stream must be an http(s) URL",
                c.id
            ));
        }
    }
    Ok(())
}

/// The programmes to keep of `programmes` at `now`: those not over yet and
/// starting within the window, in order, none overlapping the next.
fn normalize(programmes: Vec<Programme>, now: i64) -> Result<Vec<Programme>, String> {
    let long = |s: &str| s.len() > MAX_TEXT;
    let mut keep = Vec::with_capacity(programmes.len());
    for p in programmes {
        if p.end <= p.start || p.end - p.start > MAX_PROGRAMME_SECS {
            return Err(format!(
                "`{}` at {}: it must end after it starts, within 48 h",
                p.title, p.start
            ));
        }
        if p.title.trim().is_empty()
            || long(&p.title)
            || long(&p.subtitle)
            || long(&p.episode)
            || long(&p.rating)
            || p.description.len() > MAX_DESCRIPTION
            || p.categories.len() > 20
            || p.categories.iter().any(|c| long(c))
        {
            return Err(format!(
                "`{}` at {}: a title, and short texts",
                p.title, p.start
            ));
        }
        absolute(&format!("`{}`: image", p.title), &p.image)?;
        if p.end > now && p.start < now + GUIDE_DAYS * 86400 {
            keep.push(p);
        }
    }
    keep.sort_by_key(|p| (p.start, p.end));
    keep.dedup_by(|b, a| a.start == b.start);
    // A programme ends when the next one starts at the latest.
    for i in 1..keep.len() {
        let next = keep[i].start;
        if keep[i - 1].end > next {
            keep[i - 1].end = next;
        }
    }
    if keep.len() > MAX_PROGRAMMES {
        return Err(format!(
            "{} programmes in the next {GUIDE_DAYS} days: at most {MAX_PROGRAMMES}",
            keep.len()
        ));
    }
    Ok(keep)
}

/// Write `bytes` to `path` whole: aside, then renamed over it. Only the
/// shell's user may read it.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(tmp, path)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("live: {}: {e}", path.display());
            return None;
        }
    };
    serde_json::from_slice(&text)
        .map_err(|e| log::warn!("live: {}: {e}", path.display()))
        .ok()
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// An app id as a folder name: nothing that leaves the folder.
fn safe_provider(p: &str) -> Result<&str, String> {
    if p.is_empty() || p.starts_with('.') || p.contains(['/', '\0']) {
        return Err(format!("provider `{p}`"));
    }
    Ok(p)
}

impl Store {
    /// `<data>/live`.
    pub fn default_dir() -> PathBuf {
        matte_settings::data_dir().join("live")
    }

    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn open_default() -> Self {
        Self::new(Self::default_dir())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn provider_dir(&self, provider: &str) -> Result<PathBuf, String> {
        Ok(self.dir.join("providers").join(safe_provider(provider)?))
    }

    fn guide_path(&self, provider: &str, channel: &str) -> Result<PathBuf, String> {
        Ok(self
            .provider_dir(provider)?
            .join("guide")
            .join(format!("{}.json", hex(channel))))
    }

    /// Every provider that published, by id.
    pub fn providers(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.join("providers"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.path().join("lineup.json").is_file())
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn lineup(&self, provider: &str) -> Option<Lineup> {
        read_json(&self.provider_dir(provider).ok()?.join("lineup.json"))
    }

    pub fn channel(&self, c: &ChannelRef) -> Option<LiveChannel> {
        self.lineup(&c.provider)?
            .channels
            .into_iter()
            .find(|x| x.id == c.channel)
    }

    /// What is on `c`, in order (some may have ended since it was kept).
    pub fn guide(&self, c: &ChannelRef) -> Vec<Programme> {
        self.guide_path(&c.provider, &c.channel)
            .ok()
            .and_then(|p| read_json(&p))
            .unwrap_or_default()
    }

    pub fn viewer(&self) -> Viewer {
        read_json(&self.dir.join("viewer.json")).unwrap_or_default()
    }

    /// What `provider` published is old enough to be asked for again (or
    /// it never published).
    pub fn stale(&self, provider: &str, now: i64) -> bool {
        self.lineup(provider)
            .is_none_or(|l| now - l.published_at >= STALE_SECS)
    }

    // ------------------------------------------------- the shell writes

    /// `provider`'s channels, in place of those it published before (whose
    /// guides go if they aren't listed any more). Whether the channels
    /// changed: the same again only says when it was published.
    pub fn publish_lineup(
        &self,
        provider: &str,
        mut channels: Vec<LiveChannel>,
        now: i64,
    ) -> Result<bool, String> {
        if channels.len() > MAX_CHANNELS {
            return Err(format!(
                "{} channels: at most {MAX_CHANNELS}",
                channels.len()
            ));
        }
        let mut ids = HashSet::new();
        for c in &channels {
            check_channel(c)?;
            if !ids.insert(c.id.as_str()) {
                return Err(format!("channel `{}` twice", c.id));
            }
        }
        sort_channels(&mut channels);
        let dir = self.provider_dir(provider)?;
        let before = self.lineup(provider);
        let changed = before.as_ref().is_none_or(|b| b.channels != channels);
        let lineup = Lineup {
            published_at: now,
            channels,
        };
        let bytes = serde_json::to_vec(&lineup).map_err(|e| e.to_string())?;
        write_whole(&dir.join("lineup.json"), &bytes).map_err(|e| e.to_string())?;
        // The guides of channels gone.
        let kept: HashSet<String> = lineup
            .channels
            .iter()
            .map(|c| format!("{}.json", hex(&c.id)))
            .collect();
        if let Ok(rd) = std::fs::read_dir(dir.join("guide")) {
            for e in rd.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                if !kept.contains(&name) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(changed)
    }

    /// What is on `provider`'s `channel`, in place of what was published
    /// for it before. Whether it changed.
    pub fn publish_guide(
        &self,
        provider: &str,
        channel: &str,
        programmes: Vec<Programme>,
        now: i64,
    ) -> Result<bool, String> {
        let known = self
            .lineup(provider)
            .is_some_and(|l| l.channels.iter().any(|c| c.id == channel));
        if !known {
            return Err(format!(
                "channel `{channel}` isn't in the lineup: publish the lineup first"
            ));
        }
        let programmes = normalize(programmes, now)?;
        let c = ChannelRef {
            provider: provider.into(),
            channel: channel.into(),
        };
        if self.guide(&c) == programmes {
            return Ok(false);
        }
        let path = self.guide_path(provider, channel)?;
        let bytes = serde_json::to_vec(&programmes).map_err(|e| e.to_string())?;
        write_whole(&path, &bytes).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Everything `provider` published (it was removed).
    pub fn remove_provider(&self, provider: &str) -> Result<bool, String> {
        let dir = self.provider_dir(provider)?;
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set_viewer(&self, v: &Viewer) -> Result<(), String> {
        let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
        write_whole(&self.dir.join("viewer.json"), &bytes).map_err(|e| e.to_string())
    }

    /// Whether it changed.
    pub fn set_favourite(&self, c: &ChannelRef, on: bool) -> Result<bool, String> {
        let mut v = self.viewer();
        if v.is_favourite(c) == on {
            return Ok(false);
        }
        if on {
            v.favourites.push(c.clone());
        } else {
            v.favourites.retain(|f| f != c);
        }
        self.set_viewer(&v)?;
        Ok(true)
    }

    /// `c` was tuned to at `now`.
    pub fn watched(&self, c: &ChannelRef, now: i64) -> Result<(), String> {
        let mut v = self.viewer();
        v.recent.retain(|w| w.channel != *c);
        v.recent.insert(
            0,
            Watched {
                channel: c.clone(),
                at: now,
            },
        );
        v.recent.truncate(RECENT_KEPT);
        self.set_viewer(&v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("matte-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    fn channel(id: &str, number: &str) -> LiveChannel {
        LiveChannel {
            id: id.into(),
            number: number.into(),
            name: id.to_uppercase(),
            source: ChannelSource::Stream(LiveStream {
                url: format!("http://tuner/{id}"),
                headers: vec![],
            }),
            ..Default::default()
        }
    }

    fn prog(title: &str, start: i64, end: i64) -> Programme {
        Programme {
            start,
            end,
            title: title.into(),
            ..Default::default()
        }
    }

    fn r(p: &str, c: &str) -> ChannelRef {
        ChannelRef {
            provider: p.into(),
            channel: c.into(),
        }
    }

    #[test]
    fn lineups_are_kept_sorted_and_replaced() {
        let s = store("lineup");
        let chans = vec![
            channel("radio", ""),
            channel("ten", "10"),
            channel("two", "2"),
            channel("twoone", "2.1"),
            channel("alpha", ""),
        ];
        assert!(s.publish_lineup("a.b", chans.clone(), 100).unwrap());
        let ids: Vec<String> = s
            .lineup("a.b")
            .unwrap()
            .channels
            .iter()
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(ids, ["two", "twoone", "ten", "alpha", "radio"]);
        assert_eq!(s.providers(), ["a.b"]);
        assert!(
            !s.publish_lineup("a.b", chans.clone(), 200).unwrap(),
            "the same again"
        );
        assert_eq!(s.lineup("a.b").unwrap().published_at, 200, "but refreshed");
        assert!(!s.stale("a.b", 200 + STALE_SECS - 1));
        assert!(s.stale("a.b", 200 + STALE_SECS));
        assert!(s.stale("other", 0), "never published");

        // A guide, then the channel goes and its guide with it.
        assert!(s
            .publish_guide("a.b", "ten", vec![prog("News", 0, 1000)], 100)
            .unwrap());
        assert_eq!(s.guide(&r("a.b", "ten")).len(), 1);
        s.publish_lineup("a.b", vec![channel("two", "2")], 300)
            .unwrap();
        assert!(s.guide(&r("a.b", "ten")).is_empty());
        assert!(s.channel(&r("a.b", "two")).is_some());
        assert!(s.remove_provider("a.b").unwrap());
        assert!(s.providers().is_empty());
        let _ = std::fs::remove_dir_all(s.dir());
    }

    #[test]
    fn refuses_what_it_cant_use() {
        let s = store("refuse");
        let twice = vec![channel("x", "1"), channel("x", "2")];
        assert!(s.publish_lineup("p", twice, 0).is_err());
        let mut rel = channel("x", "1");
        rel.logo = Some("logo.png".into());
        assert!(s.publish_lineup("p", vec![rel], 0).is_err());
        let mut file = channel("x", "1");
        file.source = ChannelSource::Stream(LiveStream {
            url: "file:///etc/passwd".into(),
            headers: vec![],
        });
        assert!(s.publish_lineup("p", vec![file], 0).is_err());
        assert!(s
            .publish_lineup("../x", vec![channel("x", "1")], 0)
            .is_err());
        assert!(
            s.publish_guide("p", "x", vec![], 0).is_err(),
            "no lineup yet"
        );
        s.publish_lineup("p", vec![channel("x", "1")], 0).unwrap();
        assert!(s
            .publish_guide("p", "x", vec![prog("Backwards", 10, 5)], 0)
            .is_err());
        assert!(s
            .publish_guide("p", "x", vec![prog("", 10, 20)], 0)
            .is_err());
        let _ = std::fs::remove_dir_all(s.dir());
    }

    #[test]
    fn the_guide_keeps_the_window_in_order() {
        let s = store("guide");
        s.publish_lineup("p", vec![channel("x", "1")], 0).unwrap();
        let now = 10_000;
        let far = now + GUIDE_DAYS * 86400 + 1;
        s.publish_guide(
            "p",
            "x",
            vec![
                prog("Later", 12_000, 13_000),
                prog("Over", 1_000, 2_000),
                prog("Now", 9_000, 12_500),
                prog("Too far", far, far + 100),
            ],
            now,
        )
        .unwrap();
        let g = s.guide(&r("p", "x"));
        let titles: Vec<&str> = g.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(titles, ["Now", "Later"]);
        assert_eq!(g[0].end, 12_000, "cut where the next starts");
        assert_eq!(now_next(&g, now).0.map(|p| p.title.as_str()), Some("Now"));
        assert_eq!(now_next(&g, now).1.map(|p| p.title.as_str()), Some("Later"));
        assert_eq!(
            now_next(&g, 12_000).0.map(|p| p.title.as_str()),
            Some("Later")
        );
        let (on, next) = now_next(&g, 13_500);
        assert!(on.is_none() && next.is_none());
        let (on, next) = now_next(&g, 100);
        assert!(on.is_none() && next.map(|p| p.title.as_str()) == Some("Now"));
        let _ = std::fs::remove_dir_all(s.dir());
    }

    #[test]
    fn favourites_and_channels_watched() {
        let s = store("viewer");
        let (a, b) = (r("p", "a"), r("p", "b"));
        assert!(s.set_favourite(&a, true).unwrap());
        assert!(!s.set_favourite(&a, true).unwrap());
        assert!(s.viewer().is_favourite(&a));
        assert!(s.set_favourite(&a, false).unwrap());
        assert!(!s.viewer().is_favourite(&a));
        s.watched(&a, 1).unwrap();
        s.watched(&b, 2).unwrap();
        s.watched(&a, 3).unwrap();
        let recent: Vec<_> = s
            .viewer()
            .recent
            .into_iter()
            .map(|w| (w.channel.channel, w.at))
            .collect();
        assert_eq!(recent, [("a".to_string(), 3), ("b".to_string(), 2)]);
        let _ = std::fs::remove_dir_all(s.dir());
    }

    #[test]
    fn channel_uris() {
        let c = r("matte.iptv", "BBC One/HD é");
        let u = uri(&c);
        assert_eq!(u, "tv://channel/matte.iptv/BBC%20One%2FHD%20%C3%A9");
        assert_eq!(parse_uri(&u), Some(c));
        assert_eq!(parse_uri("TV://Channel/p/x"), Some(r("p", "x")));
        assert_eq!(parse_uri("tv://channel/p"), None);
        assert_eq!(parse_uri("tv://channel//x"), None);
        assert_eq!(parse_uri("tv://guide"), None);
        assert_eq!(parse_uri("tv://channel/p/%zz"), None);
    }
}
