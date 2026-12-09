//! The search (decision 0047): one field for everything the box knows.
//! What the shell has itself (the apps, Settings' pages, what apps publish
//! for Home, live TV) shows as the viewer types; the apps that answer the
//! search (`provides = ["search"]`) are asked once they pause.
//!
//! What is typed is never logged nor kept.

use super::*;
use crate::search::{self, Found, LiveIndex, Results, Target};
use crate::{HomeCard, HomeRow};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tvos_app::search::{fold, matches};
use tvos_ipc::app::ContentItem;
use tvos_live::time;

/// The pictures of what is found: 16:9, at the size of a focused card
/// (320x180 grown 5%; search.slint).
const CARD: (f32, f32) = (336.0, 189.0);
/// The most the field takes.
const MAX_TEXT: usize = 100;
/// The app whose links Settings' pages are.
const SETTINGS_APP: &str = "tvos.settings";

#[derive(Default)]
pub(super) struct SearchView {
    policy: tvos_policy::SearchPolicy,
    text: String,
    pub(super) symbols: bool,
    /// The last key was typed on a real keyboard: Enter goes to the results.
    typed: bool,
    /// The query, as it is compared; empty: too short to look for.
    folded: String,
    /// Bumped by every change of it: an answer to an older one is dropped.
    query: u64,
    /// When the apps are asked.
    due: Option<Instant>,
    /// Apps to ask once another has answered.
    waiting: VecDeque<String>,
    /// Apps that couldn't answer, and why.
    failed: Vec<(String, String)>,
    results: Results,
    /// The rows on screen.
    rows: Vec<search::Row>,
    /// Live TV, read from disk on a thread (`None`: not yet), for this
    /// revision of it.
    live: Option<Arc<LiveIndex>>,
    live_revision: u64,
    live_loading: bool,
    /// Pictures, decoded, by path (`None`: it didn't load, or is loading).
    pictures: HashMap<String, Option<slint::Image>>,
    pictures_loading: usize,
    /// An app was opened before every app had answered: they are asked
    /// again when the viewer comes back.
    interrupted: bool,
    /// The search paused what played: Back plays it on.
    resume: bool,
}

impl SearchView {
    pub(super) fn timeout(&self) -> Duration {
        Duration::from_millis(self.policy.timeout_ms)
    }

    pub(super) fn keys(&self) -> Vec<Vec<keyboard::Cap>> {
        keyboard::search_rows(if self.symbols {
            Page::Symbols
        } else {
            Page::Letters
        })
    }

    pub(super) fn row_lengths(&self) -> Vec<usize> {
        self.rows.iter().map(|r| r.found.len()).collect()
    }

    /// When `search_tick` has something to do.
    pub(super) fn next_tick(&self) -> Option<Instant> {
        self.due
    }

    /// The scale changed: pictures are made again for it.
    pub(super) fn forget_pictures(&mut self) {
        self.pictures.clear();
    }

    /// The query changed: what was asked for the old one doesn't count.
    fn reset_query(&mut self) {
        self.query += 1;
        self.due = None;
        self.waiting.clear();
        self.failed.clear();
    }
}

impl Shell {
    pub(super) fn search_init(&mut self) {
        match tvos_policy::SearchPolicy::load() {
            Ok(p) => self.search.policy = p,
            Err(e) => log::error!("{e}; the search uses its defaults"),
        }
    }

    /// Something of the search is still to come (headless renders then wait
    /// in real time).
    pub fn search_busy(&self) -> bool {
        self.search.due.is_some()
            || self.search.live_loading
            || self.search.pictures_loading > 0
            || !self.search_asked().is_empty()
    }

    // ----------------------------------------------- opening, closing ----

    /// It opened: an empty field, and what plays under it paused.
    pub(super) fn search_opened(&mut self) {
        let v = &mut self.search;
        v.reset_query();
        v.text.clear();
        v.folded.clear();
        v.symbols = false;
        v.typed = false;
        v.resume = false;
        v.interrupted = false;
        v.results.clear();
        v.rows.clear();
        // A channel the box doesn't keep can't be paused: it plays on.
        let pausable = self.live.session.is_none() || self.live_span().is_some();
        if self.nav.player_open() && self.player.state == Some(PlaybackState::Playing) && pausable {
            self.services.player(PlayerCommand::Pause);
            self.search.resume = true;
        }
        self.load_live_index();
        self.show_search_rows();
    }

    /// A title that was still opening when the search came over it is
    /// ready: it waits, paused, for Back. Whether it does.
    pub(super) fn search_holds(&mut self) -> bool {
        let holds = self.nav.screen == Screen::Search && self.live.session.is_none();
        if holds {
            self.search.resume = true;
        }
        holds
    }

    /// Back out of it: what it paused plays on.
    pub(super) fn search_closed(&mut self) {
        if std::mem::take(&mut self.search.resume) && self.nav.screen == Screen::Player {
            self.services.player(PlayerCommand::Play);
            self.show_controls();
        }
    }

    /// Follow the screen: an app opened from the search leaves its rows as
    /// they are, under it; once the search is gone, so is what was typed.
    /// Called on every sync.
    pub(super) fn sync_search_session(&mut self) {
        self.audio_hold(self.nav.screen == Screen::Search);
        if self.nav.screen == Screen::Search {
            if std::mem::take(&mut self.search.interrupted) {
                self.search.due = Some(Instant::now());
            }
            return;
        }
        let asking = self.search.due.take().is_some() | !self.search_asked().is_empty();
        if asking {
            self.search.interrupted = true;
            self.search.reset_query();
            self.providers
                .forget(|k| matches!(k, CallKind::Search { .. }));
        }
        if !self.providers.background.is_empty() {
            self.stop_idle_background();
        }
        if !self.nav.search_open() && (self.search.live.is_some() || !self.search.text.is_empty()) {
            let policy = std::mem::take(&mut self.search.policy);
            self.search = SearchView {
                policy,
                // Answers still on their way are for a search that is gone.
                query: self.search.query + 1,
                live_loading: self.search.live_loading,
                pictures_loading: self.search.pictures_loading,
                ..Default::default()
            };
            self.m_search_rows.set_vec(Vec::new());
        }
    }

    // -------------------------------------------------------- the field ----

    /// A key of the field, on screen or on a real keyboard.
    pub(super) fn search_edit(&mut self, key: Key) {
        self.last_input = Instant::now();
        let v = &mut self.search;
        let before = v.text.clone();
        match key {
            Key::Char(_) | Key::Space if v.text.chars().count() >= MAX_TEXT => {}
            Key::Char(c) => v.text.push(c),
            Key::Space => v.text.push(' '),
            Key::Erase => {
                v.text.pop();
            }
            Key::Reveal => v.text.clear(),
            Key::Page => v.symbols = !v.symbols,
            Key::Shift | Key::Done => {}
        }
        if v.text != before {
            self.nav.search_card = None;
            self.search_changed();
        }
    }

    /// A key event while the search is on screen: whether it was typing.
    pub(super) fn search_typing(&mut self, ev: &tvos_input::InputEvent) -> bool {
        if ev.release {
            return false;
        }
        if ev.erase {
            // Nothing left to erase: Backspace is Back.
            if self.search.text.is_empty() {
                return false;
            }
            self.search.typed = true;
            self.search_edit(Key::Erase);
        } else if ev.submit && self.search.typed {
            self.search.typed = false;
            if !self.search.rows.is_empty() {
                self.nav.search_card = Some((0, 0));
            }
        } else if let Some(c) = ev.text.filter(|_| !ev.repeat) {
            self.search.typed = true;
            self.search_edit(Key::Char(c));
        } else {
            if matches!(
                ev.action,
                Some(Action::Up | Action::Down | Action::Left | Action::Right)
            ) {
                self.search.typed = false;
            }
            return false;
        }
        let c = self.counts();
        self.nav.clamp(&c);
        self.sync();
        true
    }

    /// The text changed: what the shell knows, now; the apps, soon.
    fn search_changed(&mut self) {
        let v = &mut self.search;
        let mut folded = fold(&v.text);
        if folded.chars().count() < v.policy.min_chars {
            folded.clear();
        }
        if folded == v.folded {
            return; // a space after the word
        }
        v.reset_query();
        let typed_on = !v.folded.is_empty() && folded.starts_with(&v.folded);
        v.folded = folded;
        if typed_on {
            v.results.refine(&v.folded);
        } else {
            v.results.clear();
        }
        if !v.folded.is_empty() {
            v.due = Some(Instant::now() + Duration::from_millis(v.policy.debounce_ms));
        }
        self.providers
            .forget(|k| matches!(k, CallKind::Search { .. }));
        if !self.search.folded.is_empty() {
            self.search_here();
        }
        self.show_search_rows();
    }

    // ------------------------------------------------------ the sources ----

    /// The viewer lets the search look in app `id`.
    fn searched(&self, id: &str) -> bool {
        !self.store.get().search_off.iter().any(|a| a == id)
    }

    /// App `id`'s row: its title, and its place among the others (after the
    /// apps, in their order).
    fn search_row(&self, id: &str) -> Option<(String, usize)> {
        let apps = &self.apps.registry.apps;
        let i = apps.iter().position(|a| a.manifest.id == id)?;
        Some((apps[i].manifest.name.clone(), i + 1))
    }

    /// What the shell knows itself.
    fn search_here(&mut self) {
        let query = self.search.folded.clone();
        let max = self.search.policy.max_results;
        let apps: Vec<Found> = self
            .apps
            .registry
            .apps
            .iter()
            .filter_map(|a| {
                let m = &a.manifest;
                Some(Found {
                    app: m.id.clone(),
                    title: m.name.clone(),
                    subtitle: "App".into(),
                    image: Some(m.banner.to_string_lossy().into_owned()),
                    progress: None,
                    target: Target::App(m.id.clone()),
                    rank: Some(matches(&query, &fold(&m.name))?),
                })
            })
            .collect();
        self.search.results.add(search::APPS, "Apps", 0, apps, max);
        // What apps publish for Home.
        let published: Vec<(String, Vec<Found>)> = self
            .apps
            .content
            .by_app
            .iter()
            .filter(|(id, _)| self.searched(id))
            .map(|(id, channels)| {
                let found = channels
                    .iter()
                    .flat_map(|c| &c.items)
                    .map(|i| search::found(id, i, &query))
                    .filter(|f| f.rank.is_some())
                    .collect();
                (id.clone(), found)
            })
            .collect();
        for (id, found) in published {
            if let Some((title, order)) = self.search_row(&id) {
                self.search.results.add(&id, &title, order, found, max);
            }
        }
        self.search_live();
        self.search.results.add(
            search::SETTINGS,
            "Settings",
            usize::MAX,
            search::settings_pages(SETTINGS_APP, &query),
            max,
        );
    }

    /// Live TV, once it is read.
    fn search_live(&mut self) {
        let Some(index) = self.search.live.clone() else {
            return;
        };
        let Some((title, order)) = self.search_row(TV_APP).filter(|_| self.searched(TV_APP)) else {
            return;
        };
        let v = &mut self.search;
        let found = index.search(TV_APP, &v.folded, time::now(), v.policy.max_results);
        v.results
            .add(TV_APP, &title, order, found, v.policy.max_results);
    }

    /// Read live TV's channels and guide, on a thread.
    fn load_live_index(&mut self) {
        let revision = self.live.revision;
        let v = &mut self.search;
        if v.live_loading || (v.live.is_some() && v.live_revision == revision) {
            return;
        }
        v.live = None;
        v.live_loading = true;
        let store = self.live.store.clone();
        let spawned = std::thread::Builder::new()
            .name("search-live".into())
            .spawn(move || {
                let index = Arc::new(LiveIndex::load(&store, time::now()));
                on_ui(move |s| {
                    s.search.live_loading = false;
                    if !s.nav.search_open() {
                        return;
                    }
                    s.search.live = Some(index);
                    s.search.live_revision = revision;
                    if !s.search.folded.is_empty() {
                        s.search_live();
                        s.show_search_rows();
                    }
                });
            });
        if let Err(e) = spawned {
            log::warn!("search: {e}");
            self.search.live_loading = false;
        }
    }

    /// The apps being asked for the query on screen.
    fn search_asked(&self) -> Vec<String> {
        let query = self.search.query;
        self.providers.asked(|k| k == CallKind::Search { query })
    }

    /// The viewer paused: ask the apps. Whether the screen changed.
    pub(super) fn search_tick(&mut self, now: Instant) -> bool {
        if self.search.due.is_none_or(|t| now < t) {
            return false;
        }
        self.search.due = None;
        let apps: VecDeque<String> = self
            .apps
            .registry
            .apps
            .iter()
            .map(|a| &a.manifest)
            .filter(|m| m.search() && self.searched(&m.id))
            .map(|m| m.id.clone())
            .collect();
        self.search.waiting = apps;
        self.search_ask();
        true
    }

    /// Ask the apps that wait, as many at once as the policy says.
    fn search_ask(&mut self) {
        while self.search_asked().len() < self.search.policy.parallel {
            let Some(app) = self.search.waiting.pop_front() else {
                return;
            };
            let query = self.search.text.trim().to_string();
            let limit = self.search.policy.max_results;
            let kind = CallKind::Search {
                query: self.search.query,
            };
            if !self.call_provider(&app, kind, |id| AppEvent::Search { id, query, limit }) {
                self.search.failed.push((app, "can't be started".into()));
            }
        }
    }

    /// App `app` answered query number `query`, or couldn't.
    pub(super) fn search_answered(
        &mut self,
        app: &str,
        query: u64,
        r: Result<Vec<ContentItem>, String>,
    ) {
        if query != self.search.query {
            return;
        }
        let max = self.search.policy.max_results;
        let r = r.and_then(|mut items| {
            items.truncate(max);
            crate::apps::content::check_items(&items)?;
            Ok(items)
        });
        match r {
            Ok(items) => {
                log::info!("search: {app} found {}", items.len());
                let found = items
                    .iter()
                    .map(|i| search::found(app, i, &self.search.folded))
                    .collect();
                if let Some((title, order)) = self.search_row(app) {
                    self.search.results.add(app, &title, order, found, max);
                }
            }
            Err(e) => {
                log::warn!("search: {app}: {e}");
                self.search.failed.push((app.into(), e));
            }
        }
        self.search_ask();
        self.show_search_rows();
    }

    // ------------------------------------------------------ the screen ----

    /// OK on a title.
    pub(super) fn search_pick(&mut self, row: usize, card: usize) {
        let Some(f) = self.search.rows.get(row).and_then(|r| r.found.get(card)) else {
            return;
        };
        match f.target.clone() {
            Target::Uri(uri) => self.open_uri(&uri),
            Target::App(id) => self.launch(&id, None),
            Target::Later(text) => self.flash(text, 1),
        }
    }

    /// What was found changed: its rows, the focus staying on its title.
    fn show_search_rows(&mut self) {
        let focus = self.nav.search_card;
        if focus.is_none() {
            self.search.results.choose_best();
        }
        let rows = self.search.results.rows();
        self.nav.search_card =
            focus.map(|f| search::refocus(&self.search.rows, f, &rows).unwrap_or(f));
        self.search.rows = rows;
        self.search_cards();
    }

    /// The rows' cards, decoding pictures not seen yet (on a thread: the
    /// cards show without them meanwhile).
    fn search_cards(&mut self) {
        let mut missing: Vec<String> = Vec::new();
        let model: Vec<HomeRow> = self
            .search
            .rows
            .iter()
            .map(|r| {
                let cards: Vec<HomeCard> = r
                    .found
                    .iter()
                    .map(|f| {
                        let picture = f.image.as_ref().and_then(|p| {
                            let known = self.search.pictures.get(p);
                            if known.is_none() {
                                missing.push(p.clone());
                            }
                            known.cloned().flatten()
                        });
                        HomeCard {
                            title: f.title.as_str().into(),
                            subtitle: f.subtitle.as_str().into(),
                            has_picture: picture.is_some(),
                            picture: picture.unwrap_or_default(),
                            progress: f.progress.map_or(-1.0, |p| p.clamp(0.0, 1.0)),
                            color: self
                                .apps
                                .registry
                                .get(&f.app)
                                .map_or(slint::Color::from_rgb_u8(0x3A, 0x40, 0x4A), |a| {
                                    data::rgb(a.manifest.color)
                                }),
                        }
                    })
                    .collect();
                HomeRow {
                    title: r.title.as_str().into(),
                    app: "".into(),
                    cards: ModelRc::new(VecModel::from(cards)),
                }
            })
            .collect();
        self.m_search_rows.set_vec(model);
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            return;
        }
        for p in &missing {
            // Decoding: not asked for again meanwhile.
            self.search.pictures.insert(p.clone(), None);
        }
        self.search.pictures_loading += 1;
        let scale = self.picture_scale();
        let spawned = std::thread::Builder::new()
            .name("search-cards".into())
            .spawn(move || {
                let decoded: Vec<_> = missing
                    .into_iter()
                    .map(|p| {
                        let img = fill_picture(&p, CARD, scale);
                        (p, img)
                    })
                    .collect();
                on_ui(move |s| {
                    s.search.pictures_loading = s.search.pictures_loading.saturating_sub(1);
                    if !s.nav.search_open() {
                        return;
                    }
                    for (p, img) in decoded {
                        s.search
                            .pictures
                            .insert(p, img.map(slint::Image::from_rgb8));
                    }
                    s.search_cards();
                });
            });
        if let Err(e) = spawned {
            log::warn!("search: {e}");
            self.search.pictures_loading -= 1;
        }
    }

    fn app_name(&self, id: &str) -> String {
        self.apps
            .registry
            .get(id)
            .map_or_else(|| id.to_string(), |a| a.manifest.name.clone())
    }

    pub(super) fn sync_search(&mut self, ui: &AppWindow) {
        let v = &self.search;
        let (caps, focus) = key_caps(&v.keys(), self.nav.search_key, |key| match key {
            Key::Page => (if v.symbols { "ABC" } else { "?123" }.into(), 1),
            Key::Reveal => ("Clear".into(), 1),
            key => default_cap(key),
        });
        update_model(&self.m_search_keys, caps);
        ui.set_search_key(if self.nav.search_card.is_none() {
            focus
        } else {
            -1
        });
        ui.set_search_text(v.text.as_str().into());
        let (row, card) = self
            .nav
            .search_card
            .map_or((-1, -1), |(r, c)| (r as i32, c as i32));
        ui.set_search_row(row);
        ui.set_search_card(card);

        let mut asked = self.search_asked();
        asked.extend(v.waiting.iter().cloned());
        let busy = v.due.is_some() || v.live_loading || !asked.is_empty();
        let status = if !asked.is_empty() {
            let names: Vec<String> = asked.iter().map(|a| self.app_name(a)).collect();
            format!("Searching {}…", names.join(", "))
        } else {
            let failed: Vec<String> = v
                .failed
                .iter()
                .map(|(a, why)| format!("{}: {why}", self.app_name(a)))
                .collect();
            failed.join("\n")
        };
        ui.set_search_status(status.into());
        ui.set_search_empty(
            if v.folded.is_empty() {
                "Find apps, films, shows, channels and files".to_string()
            } else if !v.rows.is_empty() {
                String::new()
            } else if busy {
                "Searching…".into()
            } else {
                format!("Nothing found for “{}”", v.text.trim())
            }
            .into(),
        );
    }
}
