//! What the search found (decision 0047): rows of titles by where they
//! come from, filled in as the sources answer. Pure, and tested here;
//! `app/search_view.rs` asks the sources and draws the rows.

use tvos_app::search::{fold, matches, Match};
use tvos_ipc::app::{ContentItem, LiveChannel, Programme};
use tvos_live::time;

/// The row of apps, and the row of Settings' pages (the others are an
/// app's, by its id).
pub const APPS: &str = "apps";
pub const SETTINGS: &str = "settings";
const BEST: &str = "best";
/// Titles in the first row.
const BEST_MAX: usize = 8;

/// What OK on a title does.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Uri(String),
    /// Open this app, at its start.
    App(String),
    /// Nothing to open yet (a programme that hasn't started): say this.
    Later(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The app it comes from: its colour, behind a title without a picture.
    pub app: String,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
    pub progress: Option<f32>,
    pub target: Target,
    /// `None`: the app found it by something else than its title.
    pub rank: Option<Match>,
}

impl Found {
    fn order(&self) -> (bool, Option<Match>) {
        (self.rank.is_none(), self.rank)
    }

    /// The same title, found twice. A channel and the programme on it open
    /// the same link, and are two.
    fn same(&self, other: &Found) -> bool {
        let live = matches!(&self.target, Target::Uri(u) if tvos_live::parse_uri(u).is_some());
        self.target == other.target && (!live || self.title == other.title)
    }
}

/// How `item` of app `app` answers `query` (folded).
pub fn found(app: &str, item: &ContentItem, query: &str) -> Found {
    let rank = matches(query, &fold(&item.title)).or_else(|| {
        // Its title and its line together ("Show" "S2 · E4 · The Title").
        matches(query, &fold(&format!("{} {}", item.title, item.subtitle))).map(|_| Match::Inside)
    });
    Found {
        app: app.into(),
        title: item.title.clone(),
        subtitle: item.subtitle.clone(),
        image: item.image.clone(),
        progress: item.progress,
        target: Target::Uri(item.uri.clone()),
        rank,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `APPS`, `SETTINGS`, or the app's id.
    pub key: String,
    pub title: String,
    /// Where it goes among the others.
    order: usize,
    pub found: Vec<Found>,
}

#[derive(Debug, Default)]
pub struct Results {
    groups: Vec<Row>,
    best: Vec<Found>,
}

impl Results {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The viewer typed on: what still answers stays while the sources are
    /// asked again.
    pub fn refine(&mut self, query: &str) {
        for g in &mut self.groups {
            g.found.retain_mut(|f| {
                f.rank = matches(query, &fold(&f.title));
                f.rank.is_some()
            });
        }
        self.groups.retain(|g| !g.found.is_empty());
        self.best.clear();
    }

    /// Titles for row `key`, after those it has (so nothing moves under the
    /// viewer's eyes), the best first; `max` in the row at most.
    pub fn add(&mut self, key: &str, title: &str, order: usize, mut found: Vec<Found>, max: usize) {
        found.sort_by_key(Found::order);
        let at = match self.groups.iter().position(|g| g.key == key) {
            Some(i) => i,
            None => {
                let i = self.groups.partition_point(|g| g.order <= order);
                self.groups.insert(
                    i,
                    Row {
                        key: key.into(),
                        title: title.into(),
                        order,
                        found: Vec::new(),
                    },
                );
                i
            }
        };
        let row = &mut self.groups[at].found;
        for f in found {
            if row.len() >= max {
                break;
            }
            if !row.iter().any(|x| x.same(&f)) {
                row.push(f);
            }
        }
        if row.is_empty() {
            self.groups.remove(at);
        }
    }

    /// Choose the first row again: the titles that answer best, from
    /// everywhere. Not while the viewer is among the results.
    pub fn choose_best(&mut self) {
        let mut v: Vec<&Found> = self
            .groups
            .iter()
            .flat_map(|g| &g.found)
            .filter(|f| f.rank.is_some_and(|r| r <= Match::Word))
            .collect();
        v.sort_by_key(|f| f.order());
        let mut best: Vec<Found> = Vec::new();
        for f in v {
            if best.len() < BEST_MAX && !best.iter().any(|b| b.same(f)) {
                best.push(f.clone());
            }
        }
        self.best = best;
    }

    /// The rows on screen. The best ones have a row of their own only when
    /// there are several others to choose them from.
    pub fn rows(&self) -> Vec<Row> {
        let mut v = Vec::new();
        if self.groups.len() > 1 && !self.best.is_empty() {
            v.push(Row {
                key: BEST.into(),
                title: "Best matches".into(),
                order: 0,
                found: self.best.clone(),
            });
        }
        v.extend(self.groups.iter().cloned());
        v
    }
}

/// Where the title focused in `before` is in `after`.
pub fn refocus(before: &[Row], (r, c): (usize, usize), after: &[Row]) -> Option<(usize, usize)> {
    let row = before.get(r)?;
    let focused = row.found.get(c)?;
    let r = after.iter().position(|x| x.key == row.key)?;
    let c = after[r].found.iter().position(|f| f.same(focused))?;
    Some((r, c))
}

/// Settings' pages, by what the viewer may call them.
pub fn settings_pages(app: &str, query: &str) -> Vec<Found> {
    const PAGES: [(&str, &str, &str); 8] = [
        ("network", "Network & internet", "Wi-Fi Ethernet VPN"),
        ("display", "Display", "Picture Resolution Refresh rate HDR"),
        ("sound", "Sound", "Audio output Volume Surround Passthrough"),
        (
            "devices",
            "Remotes & devices",
            "Bluetooth Keyboard Controller Gamepad Pairing",
        ),
        ("accessibility", "Accessibility", "Reduce motion"),
        ("apps", "Apps", "Storage Cache"),
        ("system", "System", "Screen saver Power Restart Version"),
        ("diagnostics", "Diagnostics", "Services"),
    ];
    PAGES
        .iter()
        .filter_map(|(id, title, words)| {
            let rank = matches(query, &fold(title)).or_else(|| {
                matches(query, &fold(words))
                    .filter(|m| *m != Match::Inside)
                    .map(|_| Match::Words)
            })?;
            Some(Found {
                app: app.into(),
                title: title.to_string(),
                subtitle: "Settings".into(),
                image: None,
                progress: None,
                target: Target::Uri(format!("settings:{id}")),
                rank: Some(rank),
            })
        })
        .collect()
}

/// Programmes starting later than this aren't looked through.
const LIVE_AHEAD: i64 = 24 * 3600;

/// Live TV's channels and what is on them, ready to be looked through (a
/// lineup is thousands of files on disk).
#[derive(Debug, Default)]
pub struct LiveIndex {
    entries: Vec<LiveEntry>,
}

#[derive(Debug)]
struct LiveEntry {
    folded: String,
    title: String,
    channel: String,
    uri: String,
    image: Option<String>,
    /// Of a programme; a channel has none.
    at: Option<(i64, i64)>,
}

impl LiveIndex {
    /// Every channel kept, and its programmes from `now`.
    pub fn load(store: &tvos_live::Store, now: i64) -> Self {
        let mut index = Self::default();
        for provider in store.providers() {
            for c in store.lineup(&provider).unwrap_or_default().channels {
                let r = tvos_ipc::app::ChannelRef {
                    provider: provider.clone(),
                    channel: c.id.clone(),
                };
                index.add(&tvos_live::uri(&r), &c, store.guide(&r), now);
            }
        }
        index
    }

    fn add(&mut self, uri: &str, c: &LiveChannel, guide: Vec<Programme>, now: i64) {
        self.entries.push(LiveEntry {
            folded: fold(&c.name),
            title: c.name.clone(),
            channel: c.name.clone(),
            uri: uri.into(),
            image: None,
            at: None,
        });
        for p in guide {
            if p.end > now && p.start < now + LIVE_AHEAD {
                self.entries.push(LiveEntry {
                    folded: fold(&p.title),
                    title: p.title,
                    channel: c.name.clone(),
                    uri: uri.into(),
                    image: p.image,
                    at: Some((p.start, p.end)),
                });
            }
        }
    }

    /// The channels and programmes that answer `query` at `now`, those on
    /// before those to come, `max` at most.
    pub fn search(&self, app: &str, query: &str, now: i64, max: usize) -> Vec<Found> {
        let mut v: Vec<(Match, i64, &LiveEntry)> = self
            .entries
            .iter()
            .filter(|e| e.at.is_none_or(|(_, end)| end > now))
            .filter_map(|e| {
                let start = e.at.map_or(now, |(s, _)| s.max(now));
                Some((matches(query, &e.folded)?, start, e))
            })
            .collect();
        v.sort_by_key(|(m, start, _)| (*m, *start));
        v.truncate(max);
        v.into_iter()
            .map(|(m, _, e)| {
                let (subtitle, progress, target) = match e.at {
                    None => ("Channel".into(), None, Target::Uri(e.uri.clone())),
                    Some((start, end)) if start <= now => (
                        format!("On now · {}", e.channel),
                        Some((now - start) as f32 / (end - start).max(1) as f32),
                        Target::Uri(e.uri.clone()),
                    ),
                    Some((start, _)) => {
                        let when = format!("{} {}", time::day(start, now), time::hm(start));
                        (
                            format!("{when} · {}", e.channel),
                            None,
                            Target::Later(format!("{}: {when}, on {}", e.title, e.channel)),
                        )
                    }
                };
                Found {
                    app: app.into(),
                    title: e.title.clone(),
                    subtitle,
                    image: e.image.clone(),
                    progress,
                    target,
                    rank: Some(m),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str) -> ContentItem {
        ContentItem {
            id: title.into(),
            title: title.into(),
            uri: format!("x://{title}"),
            ..Default::default()
        }
    }

    fn some(app: &str, query: &str, titles: &[&str]) -> Vec<Found> {
        titles.iter().map(|t| found(app, &item(t), query)).collect()
    }

    fn titles(rows: &[Row]) -> Vec<(String, Vec<String>)> {
        rows.iter()
            .map(|r| {
                (
                    r.key.clone(),
                    r.found.iter().map(|f| f.title.clone()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn rows_keep_their_order_whoever_answers_first() {
        let mut r = Results::default();
        r.add("b", "B", 2, some("b", "alien", &["My Alien", "Alien"]), 20);
        r.add("a", "A", 1, some("a", "alien", &["Aliens"]), 20);
        // An app that found nothing has no row.
        r.add("c", "C", 0, vec![], 20);
        r.choose_best();
        assert_eq!(
            titles(&r.rows()),
            [
                (
                    "best".to_string(),
                    vec!["Alien".to_string(), "Aliens".into(), "My Alien".into()]
                ),
                ("a".into(), vec!["Aliens".into()]),
                ("b".into(), vec!["Alien".into(), "My Alien".into()]),
            ]
        );
    }

    #[test]
    fn one_row_needs_no_best() {
        let mut r = Results::default();
        r.add("a", "A", 1, some("a", "alien", &["Alien"]), 20);
        r.choose_best();
        assert_eq!(titles(&r.rows()), [("a".into(), vec!["Alien".to_string()])]);
    }

    #[test]
    fn answers_go_after_what_is_there_once_each() {
        let mut r = Results::default();
        r.add("a", "A", 1, some("a", "al", &["Alphaville"]), 3);
        r.add(
            "a",
            "A",
            1,
            some("a", "al", &["Al", "Alphaville", "Alien", "Ali"]),
            3,
        );
        assert_eq!(
            titles(&r.rows()),
            [(
                "a".into(),
                vec!["Alphaville".to_string(), "Al".into(), "Alien".into()]
            )]
        );
    }

    #[test]
    fn typing_on_keeps_what_still_answers() {
        let mut r = Results::default();
        r.add("a", "A", 1, some("a", "al", &["Alien", "Alphaville"]), 20);
        r.add("b", "B", 2, some("b", "al", &["Ali"]), 20);
        r.refine("alie");
        assert_eq!(titles(&r.rows()), [("a".into(), vec!["Alien".to_string()])]);
    }

    #[test]
    fn focus_follows_its_title() {
        let mut r = Results::default();
        r.add("b", "B", 2, some("b", "al", &["Alien", "Ali"]), 20);
        let before = r.rows();
        r.add("a", "A", 1, some("a", "al", &["Alphaville"]), 20);
        assert_eq!(refocus(&before, (0, 1), &r.rows()), Some((1, 1)));
        r.refine("alien");
        assert_eq!(refocus(&before, (0, 1), &r.rows()), None, "gone");
    }

    #[test]
    fn settings_are_found_by_what_they_hold() {
        let uri = |q: &str| {
            settings_pages("s", &fold(q))
                .into_iter()
                .map(|f| f.target)
                .collect::<Vec<_>>()
        };
        assert_eq!(uri("bluetooth"), [Target::Uri("settings:devices".into())]);
        assert_eq!(uri("wi-fi"), [Target::Uri("settings:network".into())]);
        assert!(uri("alien").is_empty());
    }

    #[test]
    fn channels_and_programmes() {
        let now = 1_765_000_000;
        let p = |title: &str, start: i64, end: i64| Programme {
            title: title.into(),
            start: now + start,
            end: now + end,
            ..Default::default()
        };
        let mut i = LiveIndex::default();
        i.add(
            "tv://channel/p/1",
            &LiveChannel {
                id: "1".into(),
                name: "Ciné News".into(),
                ..Default::default()
            },
            vec![
                p("News at noon", -7200, -3600),
                p("News", -1800, 1800),
                p("News", 3600, 5400),
                p("News", 3 * 86400, 3 * 86400 + 60),
            ],
            now,
        );
        let f = i.search("tvos.tv", "news", now, 20);
        assert_eq!(f.len(), 3, "ended and far programmes are left out: {f:?}");
        assert_eq!(f[0].subtitle, "On now · Ciné News");
        assert_eq!(f[0].progress, Some(0.5));
        assert_eq!(f[0].target, Target::Uri("tv://channel/p/1".into()));
        assert!(matches!(f[1].target, Target::Later(_)), "{:?}", f[1]);
        assert_eq!(f[2].subtitle, "Channel");
        // The channel and what is on it are two titles, with one link.
        let mut r = Results::default();
        r.add("tvos.tv", "Live TV", 1, f.clone(), 20);
        r.add("tvos.tv", "Live TV", 1, f.clone(), 20);
        assert_eq!(r.rows()[0].found.len(), 3);
        // An hour later, the first one has ended.
        assert_eq!(i.search("tvos.tv", "news", now + 2000, 20).len(), 2);
        assert_eq!(i.search("tvos.tv", "news", now, 1).len(), 1);
    }
}
