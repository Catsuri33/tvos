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
}

impl Shell {
    pub(super) fn load_featured(&mut self) {
        let dir = featured::dir();
        self.featured.loading = std::thread::Builder::new()
            .name("featured".into())
            .spawn(move || {
                // Each title goes up as soon as it is decoded: Home shows
                // the first while the others are still decoding.
                let n = featured::load_each(&dir, |f| on_ui(move |s| s.featured_loaded(f)));
                log::info!("featured: {n} titles from {}", dir.display());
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

    /// One more title, after those already shown.
    fn featured_loaded(&mut self, f: Featured) {
        let row = FeaturedItem {
            title: f.item.title.as_str().into(),
            has_logo: f.logo.is_some(),
            logo: f.logo.map(slint::Image::from_rgba8).unwrap_or_default(),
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
        let shown = self.nav.screen == Screen::Home && !self.nav.quick_open && self.nav.dialog.is_none() && !self.asleep;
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
