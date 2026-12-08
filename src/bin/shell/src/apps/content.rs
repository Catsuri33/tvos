//! What apps publish for Home (docs/apps/content.md): channels kept per
//! app in `<data>/content/<app id>.json`, whether the app runs or not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tvos_ipc::app::{Channel, ChannelKind, ContentItem};

/// What one app may publish: more is refused, not truncated, so the app
/// finds out.
pub const MAX_CHANNELS: usize = 8;
pub const MAX_ITEMS: usize = 40;
const MAX_TEXT: usize = 500;

#[derive(Debug, Default)]
pub struct Content {
    dir: PathBuf,
    /// Channels by app id, each app's in the order it published them.
    pub by_app: BTreeMap<String, Vec<Channel>>,
}

/// Why a channel was refused, in words for the app's log.
fn check(c: &Channel) -> Result<(), String> {
    let long = |s: &str| s.len() > MAX_TEXT;
    if c.id.is_empty() || long(&c.id) || long(&c.title) {
        return Err("a channel needs an id, and short texts".into());
    }
    if c.items.len() > MAX_ITEMS {
        return Err(format!("{} items: at most {MAX_ITEMS}", c.items.len()));
    }
    check_items(&c.items)?;
    match c.items.iter().find(|i| i.featured.is_none()) {
        Some(i) if c.kind == ChannelKind::Featured => Err(format!(
            "item `{}`: a featured item needs its details",
            i.id
        )),
        _ => Ok(()),
    }
}

/// Why titles an app gives (on Home, to the search) were refused.
pub fn check_items(items: &[ContentItem]) -> Result<(), String> {
    let long = |s: &str| s.len() > MAX_TEXT;
    for i in items {
        if i.id.is_empty()
            || i.uri.is_empty()
            || long(&i.title)
            || long(&i.subtitle)
            || long(&i.uri)
        {
            return Err(format!(
                "item `{}`: it needs an id and a URI, and short texts",
                i.id
            ));
        }
        let pictures = i.image.iter().chain(
            i.featured
                .iter()
                .flat_map(|f| std::iter::once(&f.backdrop).chain(f.logo.iter())),
        );
        if let Some(p) = pictures.into_iter().find(|p| !Path::new(p).is_absolute()) {
            return Err(format!("item `{}`: {p} isn't an absolute path", i.id));
        }
    }
    Ok(())
}

impl Content {
    pub fn dir() -> PathBuf {
        tvos_settings::data_dir().join("content")
    }

    /// Everything kept in `dir`.
    pub fn load(dir: &Path) -> Self {
        let mut by_app = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.filter_map(|e| e.ok()) {
                let path = e.path();
                let Some(id) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|_| path.extension().is_some_and(|x| x == "json"))
                else {
                    continue;
                };
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| {
                        serde_json::from_str::<Vec<Channel>>(&t).map_err(|e| e.to_string())
                    }) {
                    Ok(channels) => {
                        by_app.insert(id.to_string(), channels);
                    }
                    Err(e) => log::warn!("content: {}: {e}", path.display()),
                }
            }
        }
        Self {
            dir: dir.to_path_buf(),
            by_app,
        }
    }

    fn save(&self, app: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{app}.json"));
        match self.by_app.get(app) {
            Some(c) if !c.is_empty() => {
                let tmp = path.with_extension("json.tmp");
                std::fs::write(
                    &tmp,
                    serde_json::to_vec_pretty(c).map_err(std::io::Error::other)?,
                )?;
                std::fs::rename(tmp, path)
            }
            _ => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    }

    /// Keep `channel` for `app`, in place of its channel with the same id.
    /// Whether Home changes.
    pub fn publish(&mut self, app: &str, channel: Channel) -> Result<bool, String> {
        check(&channel)?;
        let list = self.by_app.entry(app.to_string()).or_default();
        match list.iter().position(|c| c.id == channel.id) {
            Some(i) if list[i] == channel => return Ok(false),
            Some(i) => list[i] = channel,
            None if list.len() >= MAX_CHANNELS => {
                return Err(format!("at most {MAX_CHANNELS} channels"))
            }
            None => list.push(channel),
        }
        self.save(app).map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn unpublish(&mut self, app: &str, id: &str) -> Result<bool, String> {
        let Some(list) = self.by_app.get_mut(app) else {
            return Ok(false);
        };
        let before = list.len();
        list.retain(|c| c.id != id);
        if list.len() == before {
            return Ok(false);
        }
        self.save(app).map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn channels(&self, app: &str) -> usize {
        self.by_app.get(app).map_or(0, |c| c.len())
    }

    /// Home's rows, for the apps in `order` (others' channels aren't
    /// shown): Continue watching first, then Up next, Trending, the rest;
    /// in app order within each. Empty channels and featured ones left out.
    pub fn rows<'a>(&'a self, order: &[&str]) -> Vec<(&'a str, &'a Channel)> {
        let rank = |k: ChannelKind| match k {
            ChannelKind::ContinueWatching => 0,
            ChannelKind::UpNext => 1,
            ChannelKind::Trending => 2,
            ChannelKind::Other => 3,
            ChannelKind::Featured => 4,
        };
        let mut rows: Vec<(usize, &str, &Channel)> = order
            .iter()
            .enumerate()
            .filter_map(|(n, id)| Some((n, self.by_app.get_key_value(*id)?)))
            .flat_map(|(n, (id, list))| list.iter().map(move |c| (n, id.as_str(), c)))
            .filter(|(_, _, c)| c.kind != ChannelKind::Featured && !c.items.is_empty())
            .collect();
        rows.sort_by_key(|(n, _, c)| (rank(c.kind), *n));
        rows.into_iter().map(|(_, id, c)| (id, c)).collect()
    }

    /// Featured items of the apps in `order`, in that order.
    pub fn featured<'a>(&'a self, order: &[&str]) -> Vec<(&'a str, &'a ContentItem)> {
        order
            .iter()
            .filter_map(|id| self.by_app.get_key_value(*id))
            .flat_map(|(id, list)| {
                list.iter()
                    .filter(|c| c.kind == ChannelKind::Featured)
                    .flat_map(move |c| c.items.iter().map(move |i| (id.as_str(), i)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tvos_ipc::app::FeaturedDetails;

    fn channel(id: &str, kind: ChannelKind, n: usize) -> Channel {
        Channel {
            id: id.into(),
            kind,
            title: id.into(),
            items: (0..n)
                .map(|i| ContentItem {
                    id: i.to_string(),
                    title: format!("T{i}"),
                    uri: format!("x://{i}"),
                    featured: (kind == ChannelKind::Featured).then(|| FeaturedDetails {
                        backdrop: "/b.webp".into(),
                        kind: "movie".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .collect(),
        }
    }

    #[test]
    fn kept_replaced_ordered_and_removed() {
        let dir = std::env::temp_dir().join(format!("tvos-content-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = Content::load(&dir);
        assert!(c
            .publish("b", channel("trend", ChannelKind::Trending, 2))
            .unwrap());
        assert!(c
            .publish("a", channel("other", ChannelKind::Other, 1))
            .unwrap());
        assert!(c
            .publish("b", channel("cw", ChannelKind::ContinueWatching, 1))
            .unwrap());
        assert!(c
            .publish("a", channel("feat", ChannelKind::Featured, 1))
            .unwrap());
        assert!(
            !c.publish("a", channel("other", ChannelKind::Other, 1))
                .unwrap(),
            "the same again: no change"
        );
        assert!(c
            .publish("a", channel("empty", ChannelKind::Trending, 0))
            .unwrap());
        let rows: Vec<(&str, &str)> = c
            .rows(&["a", "b"])
            .iter()
            .map(|(a, ch)| (*a, ch.id.as_str()))
            .collect();
        assert_eq!(
            rows,
            [("b", "cw"), ("b", "trend"), ("a", "other")],
            "by kind, then app order; empty and featured left out"
        );
        assert_eq!(c.featured(&["a", "b"]).len(), 1);
        assert!(
            c.rows(&["b"]).iter().all(|(a, _)| *a == "b"),
            "apps not listed aren't shown"
        );
        // Kept across restarts.
        let again = Content::load(&dir);
        assert_eq!(again.by_app, c.by_app);
        assert!(c.unpublish("b", "trend").unwrap());
        assert!(!c.unpublish("b", "trend").unwrap());
        assert_eq!(Content::load(&dir).channels("b"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_what_home_cant_show() {
        let mut c = Content::default();
        c.dir = std::env::temp_dir().join(format!("tvos-content-bad-{}", std::process::id()));
        assert!(c
            .publish("a", channel("big", ChannelKind::Other, MAX_ITEMS + 1))
            .is_err());
        let mut rel = channel("rel", ChannelKind::Other, 1);
        rel.items[0].image = Some("poster.png".into());
        assert!(c.publish("a", rel).is_err(), "relative picture");
        let mut feat = channel("f", ChannelKind::Featured, 1);
        feat.items[0].featured = None;
        assert!(c.publish("a", feat).is_err(), "featured without details");
        for i in 0..MAX_CHANNELS {
            c.publish("a", channel(&i.to_string(), ChannelKind::Other, 1))
                .unwrap();
        }
        assert!(c
            .publish("a", channel("one more", ChannelKind::Other, 1))
            .is_err());
        let _ = std::fs::remove_dir_all(&c.dir);
    }
}
