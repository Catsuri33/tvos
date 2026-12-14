//! Music an app plays itself, on the system's music screens (decision
//! 0062): `MusicSource::App`.
//!
//! The app plays it (its audio stream, decision 0041) and says what is on
//! (`NowPlayingRequest::Set`); the shell shows it on the player's screen,
//! Home's pill and Quick settings' card as it shows its own queue, moves
//! the position on by itself between two `Set`s, and sends the viewer's
//! buttons and media keys back (`AppEvent::NowPlaying`). The player isn't
//! asked anything for it: `player.now`, `player.state` and
//! `player.position_ms` say what the screens show.
//!
//! It is the app on top's, and goes with it (`now_playing_follow_top`).
//! Anything else that plays ends it, and the app hears `Stop`.

use super::*;
use matte_ipc::app::{
    MusicItem, MusicRepeat, NowPlayingCommand, NowPlayingRequest, NowPlayingState,
    MAX_NOW_PLAYING_QUEUE,
};

/// How often the position moves on the screens that show it.
const TICK: Duration = Duration::from_millis(250);

/// The app run told `stop`. A `Set` it sent before it heard it may come
/// after: it is ignored until the viewer acts in the app or the app clears
/// its music, so it shows nothing again and ends nothing that plays since.
#[derive(Debug, Default)]
pub(super) struct Stopped(Option<u64>);

impl Stopped {
    fn told(&mut self, owner: u64) {
        self.0 = Some(owner);
    }

    /// What `owner` says next is meant.
    pub(super) fn heard(&mut self, owner: u64) {
        if self.0 == Some(owner) {
            self.0 = None;
        }
    }

    fn ignores(&self, owner: u64) -> bool {
        self.0 == Some(owner)
    }
}

/// Music an app plays itself.
#[derive(Debug)]
pub(super) struct AppSession {
    /// The run of the app.
    pub(super) owner: u64,
    pub(super) state: NowPlayingState,
    /// When `state.position_ms` was where the piece was.
    since: Instant,
}

impl AppSession {
    fn new(owner: u64, state: NowPlayingState) -> Self {
        Self {
            owner,
            state,
            since: Instant::now(),
        }
    }

    /// Where the piece is now: where it was, moved on while it plays (not
    /// past its end).
    pub(super) fn position_ms(&self) -> u64 {
        let s = &self.state;
        let at = if s.paused {
            s.position_ms
        } else {
            s.position_ms
                .saturating_add(self.since.elapsed().as_millis() as u64)
        };
        match s.item.duration_ms {
            0 => at,
            d => at.min(d),
        }
    }

    /// Hold the position where it is now, and go on from it (or not).
    fn anchor(&mut self, position_ms: u64, paused: bool) {
        self.state.position_ms = position_ms;
        self.state.paused = paused;
        self.since = Instant::now();
    }

    /// The pieces in the order they play, and which is on: the piece on
    /// alone when the app gave no queue.
    pub(super) fn in_order(&self) -> Vec<(&MusicItem, bool)> {
        if self.state.queue.is_empty() {
            return vec![(&self.state.item, true)];
        }
        self.state
            .queue
            .iter()
            .enumerate()
            .map(|(i, item)| (item, i == self.state.index))
            .collect()
    }

    pub(super) fn repeat(&self) -> Repeat {
        match self.state.repeat {
            MusicRepeat::Off => Repeat::Off,
            MusicRepeat::All => Repeat::All,
            MusicRepeat::One => Repeat::One,
        }
    }
}

impl MusicView {
    /// The music an app plays itself, when it is what plays.
    pub(super) fn app(&self) -> Option<&AppSession> {
        match &self.session {
            Some(MusicSource::App(a)) => Some(a),
            _ => None,
        }
    }

    fn app_mut(&mut self) -> Option<&mut AppSession> {
        match &mut self.session {
            Some(MusicSource::App(a)) => Some(a),
            _ => None,
        }
    }
}

impl Shell {
    /// What an app asks of the music it plays itself.
    pub(super) fn now_playing_request(&mut self, owner: u64, top: bool, req: NowPlayingRequest) {
        let mine = self.music.app().is_some_and(|a| a.owner == owner);
        match req {
            NowPlayingRequest::Set(_) | NowPlayingRequest::Open if !top => {
                log::info!("music: app run {owner} isn't on screen: its music ignored");
            }
            NowPlayingRequest::Set(_) if self.music.stopped.ignores(owner) => {
                log::info!("music: app run {owner} was told stop: its music ignored");
            }
            NowPlayingRequest::Set(state) => self.now_playing_set(owner, state),
            NowPlayingRequest::Open if mine => {
                self.nav.open_player();
                self.show_controls();
            }
            NowPlayingRequest::Open => {}
            NowPlayingRequest::Clear => {
                self.music.stopped.heard(owner);
                if mine {
                    self.now_playing_end(false);
                }
            }
        }
    }

    /// What is on, from the app on top.
    fn now_playing_set(&mut self, owner: u64, mut state: NowPlayingState) {
        if !self.music.app().is_some_and(|a| a.owner == owner) {
            // One player, one music: what plays gives way (the app's own
            // stream stays: it is this music's sound).
            if self.player.state.is_some() || self.music_on() {
                self.stop_playback();
            }
            log::info!("music: app run {owner} shows the music it plays");
        }
        state.queue.truncate(MAX_NOW_PLAYING_QUEUE);
        if !state.queue.is_empty() {
            state.index = state.index.min(state.queue.len() - 1);
        }
        let tags = state.item.tags.clone();
        let cover = state.item.cover.clone();
        let session = AppSession::new(owner, state);
        let (position, paused) = (session.position_ms(), session.state.paused);
        self.music.session = Some(MusicSource::App(session));
        let title = name(&tags, "");
        self.player.now = Some(NowPlaying {
            subtitle: byline(&tags),
            about: Some(about(&tags, &title)),
            title,
            ..Default::default()
        });
        self.player.state = Some(if paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        });
        self.player.position_ms = position;
        self.player.seeking.reset();
        self.music_tags(tags);
        self.music_art(cover);
    }

    /// The app's music ends: its screens go, and the app hears it unless
    /// it said so itself (`tell`).
    pub(super) fn now_playing_end(&mut self, tell: bool) {
        let Some(owner) = self.music.app().map(|a| a.owner) else {
            return;
        };
        log::info!("music: app run {owner}'s music is over");
        self.music.session = None;
        self.music_art(None);
        self.music_tags(MusicTags::default());
        self.player.now = None;
        self.player.state = None;
        self.player.position_ms = 0;
        self.player.seeking.reset();
        if self.nav.screen == Screen::Player {
            self.nav.leave_player();
        }
        if tell {
            self.music.stopped.told(owner);
            self.now_playing_tell(owner, NowPlayingCommand::Stop);
        }
    }

    fn now_playing_tell(&self, owner: u64, command: NowPlayingCommand) {
        if let Some(r) = self.running(owner) {
            r.send(&AppEvent::NowPlaying(command));
        }
    }

    /// What the viewer asks of the app's music: to the app, shown at once
    /// (the app's next `Set` says how it really is). What it can't do is
    /// nothing.
    pub(super) fn now_playing_control(&mut self, c: MusicControl) {
        let Some(a) = self.music.app() else { return };
        let (owner, can, at) = (a.owner, a.state.can, a.position_ms());
        let (paused, shuffle, repeat) = (a.state.paused, a.state.shuffle, a.state.repeat);
        let duration = a.state.item.duration_ms;
        let command = match c {
            MusicControl::Stop => return self.now_playing_end(true),
            MusicControl::PlayPause if paused => NowPlayingCommand::Play,
            MusicControl::PlayPause => NowPlayingCommand::Pause,
            MusicControl::Play => NowPlayingCommand::Play,
            MusicControl::Pause => NowPlayingCommand::Pause,
            MusicControl::Skip(d) if d > 0 && can.next => NowPlayingCommand::Next,
            MusicControl::Skip(d) if d < 0 && can.previous => NowPlayingCommand::Previous,
            MusicControl::Jump(index) if can.jump => NowPlayingCommand::Jump { index },
            MusicControl::Seek(to) if can.seek => NowPlayingCommand::Seek {
                position_ms: if duration > 0 { to.min(duration) } else { to },
            },
            MusicControl::Shuffle if can.shuffle => NowPlayingCommand::Shuffle { on: !shuffle },
            MusicControl::Repeat if can.repeat => NowPlayingCommand::Repeat {
                mode: match repeat {
                    MusicRepeat::Off => MusicRepeat::All,
                    MusicRepeat::All => MusicRepeat::One,
                    MusicRepeat::One => MusicRepeat::Off,
                },
            },
            MusicControl::Skip(_)
            | MusicControl::Jump(_)
            | MusicControl::Seek(_)
            | MusicControl::Shuffle
            | MusicControl::Repeat => return,
        };
        if let Some(a) = self.music.app_mut() {
            match &command {
                NowPlayingCommand::Play => a.anchor(at, false),
                NowPlayingCommand::Pause => a.anchor(at, true),
                NowPlayingCommand::Seek { position_ms } => a.anchor(*position_ms, paused),
                NowPlayingCommand::Shuffle { on } => a.state.shuffle = *on,
                NowPlayingCommand::Repeat { mode } => a.state.repeat = *mode,
                _ => {}
            }
            let (position, paused) = (a.position_ms(), a.state.paused);
            self.player.position_ms = position;
            self.player.state = Some(if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            });
        }
        self.now_playing_tell(owner, command);
    }

    /// The apps on screen changed: the music of an app no longer on top
    /// goes with it.
    pub(super) fn now_playing_follow_top(&mut self) {
        let top = self.apps.running.last().map(|r| r.generation);
        if self.music.app().is_some_and(|a| Some(a.owner) != top) {
            self.now_playing_end(true);
        }
    }

    /// The length of what plays, for the progress bar: the app's piece's,
    /// or the title's (None: no title).
    pub(super) fn title_duration_ms(&self) -> Option<u64> {
        match self.music.app() {
            Some(a) => Some(a.state.item.duration_ms),
            None => self.player.info.as_ref().map(|i| i.duration_ms),
        }
    }

    /// The position moves on, on the screens that show it.
    pub(super) fn now_playing_tick(&mut self) {
        let Some(a) = self.music.app().filter(|a| !a.state.paused) else {
            return;
        };
        self.player.position_ms = a.position_ms();
        if self.now_playing_shown() {
            self.sync_player_light();
        }
    }

    /// When the position next moves on screen.
    pub(super) fn now_playing_next(&self) -> Option<Instant> {
        self.music
            .app()
            .filter(|a| !a.state.paused && self.now_playing_shown())
            .map(|_| Instant::now() + TICK)
    }

    fn now_playing_shown(&self) -> bool {
        !self.asleep && (self.nav.screen == Screen::Player || self.nav.quick_open)
    }

    /// An app's own music playing, its screen up (headless renders): the
    /// second piece of a playlist, with `cover`.
    pub fn now_playing_demo(&mut self, cover: Option<String>) {
        let piece = |title: &str, artist: &str, secs: u64| MusicItem {
            tags: MusicTags {
                title: title.into(),
                artists: vec![artist.into()],
                album: "Night Drive".into(),
                ..Default::default()
            },
            duration_ms: secs * 1000,
            ..Default::default()
        };
        let queue = vec![
            piece("Harbour Lights", "Mara Quist", 214),
            piece("Neon Tide", "The Breakwaters", 247),
            piece("Slack Water", "Mara Quist", 302),
        ];
        let mut item = queue[1].clone();
        item.cover = cover;
        let state = NowPlayingState {
            item,
            queue,
            index: 1,
            position_ms: 61_000,
            paused: false,
            shuffle: true,
            repeat: MusicRepeat::Off,
            can: matte_ipc::app::MusicCan {
                previous: true,
                next: true,
                seek: true,
                shuffle: true,
                repeat: true,
                jump: true,
            },
        };
        self.now_playing_set(0, state);
        self.nav.open_player();
        self.sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> NowPlayingState {
        NowPlayingState {
            item: MusicItem {
                duration_ms: 10_000,
                ..Default::default()
            },
            position_ms: 4_000,
            ..Default::default()
        }
    }

    #[test]
    fn the_position_moves_on_while_it_plays_up_to_the_end() {
        let mut a = AppSession::new(1, state());
        a.since -= Duration::from_secs(3);
        assert!((7_000..7_100).contains(&a.position_ms()));
        a.since -= Duration::from_secs(60);
        assert_eq!(a.position_ms(), 10_000);
        a.anchor(2_000, true);
        a.since -= Duration::from_secs(3);
        assert_eq!(a.position_ms(), 2_000, "paused");
    }

    #[test]
    fn a_run_told_stop_is_heard_again_once_the_viewer_acts() {
        let mut s = Stopped::default();
        assert!(!s.ignores(1));
        s.told(1);
        assert!(s.ignores(1));
        assert!(!s.ignores(2), "another run");
        s.heard(2);
        assert!(s.ignores(1), "another run's input");
        s.heard(1);
        assert!(!s.ignores(1));
    }

    #[test]
    fn without_a_queue_the_piece_on_is_one() {
        let mut a = AppSession::new(1, state());
        assert_eq!(a.in_order().len(), 1);
        a.state.queue = vec![MusicItem::default(); 3];
        a.state.index = 1;
        let on: Vec<bool> = a.in_order().iter().map(|(_, on)| *on).collect();
        assert_eq!(on, [false, true, false]);
    }
}
