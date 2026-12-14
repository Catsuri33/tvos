//! The app whose music plays keeps running without a screen (decision
//! 0063): music an app plays itself (`MusicSource::App`), whose sound it
//! makes, and the queue of an app that listens to its news (Jellyfin
//! telling its server what was played).
//!
//! When such an app leaves the stack (Back, Home, another app over the
//! stack), it isn't stopped: it is kept, told it isn't seen, and its
//! frames aren't shown. One at a time. It can still say what is on, make
//! its sound and change its queue; nothing else. Opened again, the same
//! run comes back on screen. Once its music is over (it ended, the viewer
//! stopped it, something else plays), it hears that, then `Stop`.

use super::*;
use crate::apps::process::Running;

impl Shell {
    /// Whether the music that plays keeps run `r` going off screen.
    fn music_keeps(&self, r: &Running) -> bool {
        match &self.music.session {
            Some(MusicSource::App(a)) => a.owner == r.generation,
            Some(MusicSource::Queue(_)) => {
                self.music.queue_owner() == Some(r.id.as_str()) && r.listens_to_music()
            }
            None => false,
        }
    }

    /// Run `r` leaves the stack: kept for its music, or stopped.
    pub(super) fn let_go(&mut self, mut r: Running) {
        if r.stopping || !self.music_keeps(&r) {
            return r.stop(self.apps.stop_timeout);
        }
        log::info!("apps: {} goes on without a screen, for its music", r.id);
        if let Some(mut old) = self.apps.kept.replace(r) {
            old.stop(self.apps.stop_timeout);
        }
    }

    /// The run of app `id` kept for its music, now wanted on screen.
    pub(super) fn take_kept(&mut self, id: &str) -> Option<Running> {
        if self
            .apps
            .kept
            .as_ref()
            .is_some_and(|k| k.id == id && !k.stopping)
        {
            return self.apps.kept.take();
        }
        None
    }

    /// Run `generation` is the one kept for its music.
    pub(super) fn is_kept(&self, generation: u64) -> bool {
        self.apps
            .kept
            .as_ref()
            .is_some_and(|k| k.generation == generation)
    }

    /// The music changed or ended: the run kept for music no longer
    /// playing is stopped (it heard how its music ended first).
    pub(super) fn kept_follow_music(&mut self) {
        let done = self
            .apps
            .kept
            .as_ref()
            .is_some_and(|k| !k.stopping && !self.music_keeps(k));
        if done {
            // Its sound was part of the music: it ends first, while the
            // run is still there to hear it.
            self.audio_follow_top();
            if let Some(mut k) = self.apps.kept.take() {
                log::info!("apps: {}'s music is over: stopped", k.id);
                k.stop(self.apps.stop_timeout);
            }
        }
    }

    /// The run kept for its music ended by itself: if it played its music
    /// itself, the music goes with it.
    pub(super) fn kept_exited(&mut self, generation: u64, ok: bool, how: &str) -> bool {
        if !self.is_kept(generation) {
            return false;
        }
        let r = self.apps.kept.take();
        if !ok {
            log::warn!(
                "apps: {} stopped unexpectedly without a screen ({how})",
                r.map(|r| r.id).unwrap_or_default()
            );
        }
        self.audio_follow_top();
        self.now_playing_follow_top();
        true
    }
}
