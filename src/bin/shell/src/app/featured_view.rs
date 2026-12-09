//! Home's featured titles: loaded once at start (off the UI thread), shown
//! full screen one after the other while Home is on screen.

use super::*;
use crate::featured::{self, Featured};
use crate::FeaturedItem;

/// How long each title stays before the next one fades in.
const EVERY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct FeaturedView {
    pub(super) count: usize,
    pub(super) index: usize,
    /// When the next title comes in.
    pub(super) next_at: Option<Instant>,
    /// The thread loading them, until headless renders wait for it.
    pub(super) loading: Option<std::thread::JoinHandle<()>>,
    /// Bumped on every reload: titles of an earlier one are dropped.
    pub(super) generation: u64,
    /// What Watch opens on each title shown, in their order.
    pub(super) uris: Vec<Option<String>>,
}

impl Shell {
    /// (Re)load every featured title: those apps published (in app
    /// order), then the system's stand-ins.
    pub(super) fn load_featured(&mut self) {
        self.featured.generation += 1;
        let generation = self.featured.generation;
        self.m_featured.set_vec(Vec::new());
        self.featured.count = 0;
        self.featured.uris.clear();
        self.featured.index = 0;
        self.featured.next_at = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.set_featured_index(0);
        }
        let order = self.app_order();
        let from_apps: Vec<featured::Item> = self
            .apps
            .content
            .featured(&order.iter().map(String::as_str).collect::<Vec<_>>())
            .into_iter()
            .filter_map(|(_, i)| Some(featured::from_app(&i.title, &i.uri, i.featured.as_ref()?)))
            .collect();
        let dir = featured::dir();
        let scale = self.picture_scale();
        let show = move |f: Featured| {
            on_ui(move |s| {
                if s.featured.generation == generation {
                    s.featured_loaded(f)
                }
            })
        };
        self.featured.loading = std::thread::Builder::new()
            .name("featured".into())
            .spawn(move || {
                // Each title goes up as soon as it is decoded: Home shows
                // the first while the others are still decoding.
                let apps = from_apps.len();
                for item in from_apps {
                    if let Some(f) = featured::prepare(item, std::path::Path::new("/"), scale) {
                        show(f);
                    }
                }
                let n = featured::load_each(&dir, scale, show);
                log::info!("featured: {apps} from apps, {n} from {}", dir.display());
            })
            .ok();
    }

    /// The loading thread, for headless renders to wait on.
    pub fn featured_loading(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.featured.loading.take()
    }

    /// Go to the next title now (headless renders).
    pub fn featured_next(&mut self) {
        let f = &mut self.featured;
        f.next_at = Some(Instant::now());
        self.featured_tick(Instant::now());
    }

    /// Left (-1) or Right (1) on Watch: the title before or after, round
    /// the end. Its full time on screen starts again.
    pub(super) fn featured_step(&mut self, d: i32) {
        let f = &mut self.featured;
        if f.count < 2 {
            return;
        }
        f.index = (f.index as i64 + d as i64).rem_euclid(f.count as i64) as usize;
        f.next_at = None;
        if let Some(ui) = self.ui.upgrade() {
            ui.set_featured_index(f.index as i32);
        }
    }

    /// OK on Watch: the title shown, with the app that has it.
    pub(super) fn featured_watch(&mut self) {
        let f = &self.featured;
        match f.uris.get(f.index).cloned().flatten() {
            Some(uri) => self.open_uri(&uri),
            None => self.flash("No app has this title yet", 1),
        }
    }

    /// One more title, after those already shown.
    fn featured_loaded(&mut self, f: Featured) {
        self.featured.uris.push(f.item.uri.clone());
        let row = FeaturedItem {
            title: f.item.title.as_str().into(),
            has_logo: f.logo.is_some(),
            logo: f.logo.map(matte_picture::rgba_image).unwrap_or_default(),
            details: featured::details(&f.item).into(),
            overview: f.item.overview.as_str().into(),
            backdrop: slint::Image::from_rgb8(f.backdrop),
        };
        self.m_featured.push(row);
        self.featured.count = self.m_featured.row_count();
        if self.featured.count == 1 {
            self.featured.index = 0;
            self.featured.next_at = Some(Instant::now() + EVERY);
        }
    }

    /// Next title when its time is up, only while Home is what's on
    /// screen (not under Quick settings or a dialog, not asleep): coming
    /// back, the same one is still there.
    pub(super) fn featured_tick(&mut self, now: Instant) {
        let f = &mut self.featured;
        // Not while Watch has the focus: OK must open the title the viewer
        // is looking at, not one that just faded in.
        let shown = self.nav.screen == Screen::Home
            && self.nav.home_zone != HomeZone::Featured
            && !self.nav.quick_open
            && self.nav.dialog.is_none()
            && !self.asleep;
        if f.count < 2 || !shown {
            f.next_at = None;
            return;
        }
        match f.next_at {
            None => f.next_at = Some(now + EVERY),
            Some(t) if now >= t => {
                f.index = (f.index + 1) % f.count;
                f.next_at = Some(now + EVERY);
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_featured_index(f.index as i32);
                }
            }
            Some(_) => {}
        }
    }
}
