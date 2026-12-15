//! Music (decision 0061): a queue the shell keeps and plays with the one
//! player, on the player's screen or behind any other.
//!
//! An app asks with `PlayMusic` and is told how it goes while it runs; the
//! queue is the shell's, so the music goes on when the viewer leaves the
//! screen or the app. It ends when the queue does, when the viewer stops
//! it, or when anything else plays.
//!
//! The shell never opens a music file: tags and cover art come from the
//! player (`MediaInfo`, `PlayerEvent::Probed`).

use super::*;
use matte_ipc::app::{
    MusicCall, MusicChange, MusicEvent, MusicItem, MusicLook, MusicRepeat, MusicRequest,
    NowPlayingCommand, PlayAbout, MAX_MUSIC_ITEMS,
};

/// Previous goes back to the start of the piece once it played this long.
const PREVIOUS_RESTARTS_MS: u64 = 3000;
/// The music stops after this many pieces in a row that can't be played (a
/// drive that went).
const MAX_FAILURES: usize = 3;

/// The cover art's sizes on the stage: the player's, its About panel's, and
/// Quick settings'.
pub(super) const COVER: f32 = 560.0;
const COVER_ABOUT: f32 = 208.0;
const COVER_QUICK: f32 = 88.0;
const COVER_HOME: f32 = 48.0;
/// The music's card in Quick settings (ui/quick.slint).
const CARD_QUICK: (f32, f32) = (528.0, 196.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Repeat {
    #[default]
    Off,
    All,
    One,
}

pub(super) fn repeat_of(r: MusicRepeat) -> Repeat {
    match r {
        MusicRepeat::Off => Repeat::Off,
        MusicRepeat::All => Repeat::All,
        MusicRepeat::One => Repeat::One,
    }
}

pub(super) fn music_repeat(r: Repeat) -> MusicRepeat {
    match r {
        Repeat::Off => MusicRepeat::Off,
        Repeat::All => MusicRepeat::All,
        Repeat::One => MusicRepeat::One,
    }
}

/// The pieces and the order they play in.
#[derive(Debug, Clone, Default)]
pub(super) struct Queue {
    pub(super) items: Vec<MusicItem>,
    /// Places in `items`, in the order they play.
    order: Vec<usize>,
    /// The order without shuffle: the items', with those added next where
    /// they went.
    base: Vec<usize>,
    /// The one on: its place in `order`.
    at: usize,
    pub(super) shuffle: bool,
    pub(super) repeat: Repeat,
}

impl Queue {
    pub(super) fn new(items: Vec<MusicItem>, start: usize) -> Self {
        Self {
            order: (0..items.len()).collect(),
            base: (0..items.len()).collect(),
            at: start.min(items.len().saturating_sub(1)),
            items,
            ..Default::default()
        }
    }

    /// The piece on: its place in the request.
    pub(super) fn index(&self) -> usize {
        self.order.get(self.at).copied().unwrap_or(0)
    }

    pub(super) fn item(&self) -> Option<&MusicItem> {
        self.items.get(self.index())
    }

    /// The pieces in the order they play, and which one is on.
    pub(super) fn in_order(&self) -> impl Iterator<Item = (&MusicItem, bool)> {
        self.order
            .iter()
            .enumerate()
            .map(|(n, &i)| (&self.items[i], n == self.at))
    }

    /// The place in the order of the `index`th item.
    pub(super) fn place(&self, index: usize) -> Option<usize> {
        self.order.iter().position(|&i| i == index)
    }

    /// The piece on is the last to play.
    pub(super) fn at_end(&self) -> bool {
        self.repeat == Repeat::Off && self.at + 1 >= self.order.len()
    }

    /// Go to the `n`th of the order.
    pub(super) fn jump(&mut self, n: usize) -> bool {
        let ok = n < self.order.len();
        if ok {
            self.at = n;
        }
        ok
    }

    /// Go to the next piece; false at the end of the queue.
    pub(super) fn next(&mut self) -> bool {
        if self.at + 1 < self.order.len() {
            self.at += 1;
        } else if self.repeat != Repeat::Off && !self.order.is_empty() {
            self.at = 0;
        } else {
            return false;
        }
        true
    }

    /// The piece ended: what plays after it; false when nothing does.
    pub(super) fn ended(&mut self) -> bool {
        self.repeat == Repeat::One || self.next()
    }

    /// Go to the piece before; false at the first.
    pub(super) fn previous(&mut self) -> bool {
        if self.at > 0 {
            self.at -= 1;
        } else if self.repeat != Repeat::Off && !self.order.is_empty() {
            self.at = self.order.len() - 1;
        } else {
            return false;
        }
        true
    }

    /// More pieces: right after the one on (`next`, in shuffle too), or at
    /// the end. Their places in `items` follow the last one's.
    pub(super) fn add(&mut self, items: Vec<MusicItem>, next: bool) {
        let first = self.items.len();
        let new = first..first + items.len();
        self.items.extend(items);
        if !next || self.order.is_empty() {
            self.order.extend(new.clone());
            self.base.extend(new);
            return;
        }
        let now = self.index();
        self.order.splice(self.at + 1..self.at + 1, new.clone());
        let b = self
            .base
            .iter()
            .position(|&i| i == now)
            .map_or(0, |b| b + 1);
        self.base.splice(b..b, new);
    }

    /// In a random order (the piece on stays on, the others after it), or
    /// in their own again.
    pub(super) fn set_shuffle(&mut self, on: bool, mut seed: u64) {
        let now = self.index();
        self.shuffle = on;
        self.order = self.base.clone();
        self.at = self.place(now).unwrap_or(0);
        if !on || self.order.is_empty() {
            return;
        }
        self.order.swap(0, self.at);
        self.at = 0;
        seed |= 1;
        for i in (2..self.order.len()).rev() {
            // xorshift64: which piece comes next needs no better.
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            self.order.swap(i, 1 + (seed % i as u64) as usize);
        }
    }
}

/// `app`'s fields, those it leaves out from `file`.
pub(super) fn merged(app: &MusicTags, file: &MusicTags) -> MusicTags {
    let s = |a: &String, f: &String| if a.is_empty() { f } else { a }.clone();
    let l = |a: &Vec<String>, f: &Vec<String>| if a.is_empty() { f } else { a }.clone();
    let mut other = app.other.clone();
    other.extend(
        file.other
            .iter()
            .filter(|o| !app.other.contains(o))
            .cloned(),
    );
    MusicTags {
        title: s(&app.title, &file.title),
        artists: l(&app.artists, &file.artists),
        album: s(&app.album, &file.album),
        album_artist: s(&app.album_artist, &file.album_artist),
        track: app.track.or(file.track),
        track_total: app.track_total.or(file.track_total),
        disc: app.disc.or(file.disc),
        disc_total: app.disc_total.or(file.disc_total),
        date: s(&app.date, &file.date),
        genres: l(&app.genres, &file.genres),
        composer: s(&app.composer, &file.composer),
        label: s(&app.label, &file.label),
        isrc: s(&app.isrc, &file.isrc),
        comment: s(&app.comment, &file.comment),
        lyrics: s(&app.lyrics, &file.lyrics),
        track_gain: s(&app.track_gain, &file.track_gain),
        album_gain: s(&app.album_gain, &file.album_gain),
        other,
    }
}

/// A piece's name: its title, else its file's.
pub(super) fn name(tags: &MusicTags, url: &str) -> String {
    if !tags.title.is_empty() {
        return tags.title.clone();
    }
    matte_app::uri::file_path(url)
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| match tags.track {
            Some(n) => format!("Track {n}"),
            None => "Untitled".into(),
        })
}

/// "Pink Floyd · The Dark Side of the Moon · 1973".
pub(super) fn byline(t: &MusicTags) -> String {
    let artists = if t.artists.is_empty() {
        t.album_artist.clone()
    } else {
        t.artists.join(", ")
    };
    [artists.as_str(), &t.album, t.year().unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Everything the tags say, for the About panel: the usual ones first, the
/// others under the file's own names. The lyrics have their own panel.
pub(super) fn about(t: &MusicTags, title: &str) -> PlayAbout {
    let of = |n: Option<u32>, total: Option<u32>| match (n, total) {
        (Some(n), Some(t)) => format!("{n} of {t}"),
        (Some(n), None) => n.to_string(),
        _ => String::new(),
    };
    let mut rows: Vec<(String, String)> = [
        (
            if t.artists.len() > 1 {
                "Artists"
            } else {
                "Artist"
            },
            t.artists.join(", "),
        ),
        ("Album", t.album.clone()),
        ("Album artist", t.album_artist.clone()),
        ("Track", of(t.track, t.track_total)),
        ("Disc", of(t.disc, t.disc_total)),
        ("Date", t.date.clone()),
        ("Genre", t.genres.join(", ")),
        ("Composer", t.composer.clone()),
        ("Label", t.label.clone()),
        ("ISRC", t.isrc.clone()),
        ("Track gain", t.track_gain.clone()),
        ("Album gain", t.album_gain.clone()),
        ("Comment", t.comment.clone()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    rows.extend(t.other.iter().cloned());
    rows.retain(|r| !r.1.is_empty());
    PlayAbout {
        title: title.into(),
        credits: rows,
        ..Default::default()
    }
}

/// How the file has the sound: "FLAC", "LOSSLESS", "24-BIT / 96 KHZ".
pub(super) fn badges(info: &MediaInfo, codec: &str, channels: Option<u32>) -> Vec<String> {
    let mut out = vec![codec_name(codec).to_uppercase()];
    let khz = info.sample_rate as f64 / 1000.0;
    if info.sample_bits > 0 {
        out.push("LOSSLESS".into());
        if khz > 0.0 {
            out.push(format!("{}-BIT / {khz} KHZ", info.sample_bits));
        }
    }
    match channels {
        Some(1) => out.push("MONO".into()),
        Some(6) => out.push("5.1".into()),
        Some(8) => out.push("7.1".into()),
        _ => {}
    }
    out
}

/// The cover art at each of its sizes.
#[derive(Clone)]
pub(super) struct Art {
    pub(super) cover: slint::Image,
    pub(super) about: slint::Image,
    pub(super) quick: slint::Image,
    pub(super) home: slint::Image,
    /// The cover blurred and darkened, the whole stage.
    pub(super) backdrop: slint::Image,
    /// The cover blurred, behind the music's card in Quick settings.
    pub(super) card: slint::Image,
}

type Pixels = slint::SharedPixelBuffer<slint::Rgb8Pixel>;

/// The cover at `path` blurred and darkened over the ground, at `size`:
/// blurred small (a few dozen pixels say all a blur keeps), then brought
/// to its size. `keep` is how much of the picture stays, in percent.
fn blurred(img: &image::RgbImage, small: (u32, u32), keep: u32, size: (u32, u32)) -> Pixels {
    let mut small = image::imageops::blur(&matte_picture::cover_rgb(img, small), 5.0);
    for p in small.pixels_mut() {
        for (c, ground) in p.0.iter_mut().zip([0x0B_u32, 0x0D, 0x10]) {
            *c = ((*c as u32 * keep + ground * (100 - keep)) / 100) as u8;
        }
    }
    matte_picture::rgb_buffer(&matte_picture::resize_rgb(&small, size))
}

/// The cover at `path` for each place (cover, About, Quick settings, Home,
/// backdrop, the card in Quick settings), off the UI thread.
fn make_art(path: &str, scale: f32) -> Result<[Pixels; 6], String> {
    let img = matte_picture::open(std::path::Path::new(path))?.into_rgb8();
    let square = |side: f32| {
        matte_picture::rgb_buffer(&matte_picture::cover_rgb(
            &img,
            matte_picture::px((side, side), scale),
        ))
    };
    Ok([
        square(COVER),
        square(COVER_ABOUT),
        square(COVER_QUICK),
        square(COVER_HOME),
        // Dark enough for white text wherever it is.
        blurred(&img, (64, 36), 30, matte_picture::px((1920.0, 1080.0), scale)),
        // Small, the card keeps more of the colours: its text is on the
        // left, where a blur is even.
        blurred(&img, (64, 24), 45, matte_picture::px(CARD_QUICK, scale)),
    ])
}

/// Where the music that plays comes from. Its screens (the player's, Home's
/// pill, Quick settings' card) and the media keys are the same for each:
/// they read a `NowPlayingView` and send a `MusicControl`.
#[derive(Debug)]
pub(super) enum MusicSource {
    /// The shell's queue of URLs, played by the player (`PlayMusic`).
    Queue(QueueSession),
    /// Music an app plays itself (`NowPlaying`, decision 0062).
    App(AppSession),
}

/// The shell's queue.
#[derive(Debug)]
pub(super) struct QueueSession {
    /// The app that asked: told how it goes while it runs (a run of it),
    /// and the one whose `MusicCall`s it takes.
    owner: String,
    /// What it is played from, above the title.
    pub(super) from: String,
    /// How its screen looks, as its app asked.
    look: MusicLook,
    /// The piece `NearEnd` was told for.
    near_end: Option<usize>,
    pub(super) queue: Queue,
    /// Pieces in a row that couldn't be played.
    failures: usize,
    /// The id of the last `Probe`, and the place of the piece it is for.
    probing: Option<(u64, usize)>,
}

/// What the viewer can ask of the music that plays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Can {
    pub(super) previous: bool,
    pub(super) next: bool,
    pub(super) shuffle: bool,
    pub(super) repeat: bool,
    /// To another piece of the queue.
    pub(super) jump: bool,
    pub(super) seek: bool,
}

/// The music that plays as its screens show it, whatever plays it.
pub(super) struct NowPlayingView<'a> {
    /// The pieces in the order they play, and whether each is the one on.
    pub(super) queue: Vec<(&'a MusicItem, bool)>,
    pub(super) shuffle: bool,
    pub(super) repeat: Repeat,
    pub(super) can: Can,
    /// What it is played from, and the app's line for the viewer.
    pub(super) from: &'a str,
    pub(super) note: &'a str,
    /// It is loading.
    pub(super) buffering: bool,
    /// How its screen looks, as its app asked (decision 0064).
    pub(super) look: MusicLook,
    /// The piece on: its heart (none: no heart), and whether it is
    /// explicit.
    pub(super) liked: Option<bool>,
    pub(super) explicit: bool,
}

/// What the viewer asks of the music, from its buttons or the media keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MusicControl {
    PlayPause,
    Play,
    Pause,
    /// Next (1) or Previous (-1).
    Skip(i32),
    /// To the queue's `n`th piece, in the order they play.
    Jump(usize),
    Seek(u64),
    Shuffle,
    Repeat,
    Stop,
    /// The heart of the piece on.
    Like,
}

#[derive(Default)]
pub(super) struct MusicView {
    pub(super) session: Option<MusicSource>,
    /// What is on, as shown: the app's word and the file's.
    pub(super) tags: MusicTags,
    pub(super) art: Option<Art>,
    /// The picture `art` is of, or is being made of.
    art_path: Option<String>,
    probes: u64,
    /// The title the player was told to follow on with, without a gap.
    preload: Option<u64>,
    /// The lyrics of the piece on, line by line.
    pub(super) lyrics: Vec<matte_media::lyrics::Line>,
    /// They are shown in place of the cover, for each piece that has some.
    lyrics_shown: bool,
    /// The line the viewer is on in them, and since when: after a moment
    /// they follow the music again.
    lyrics_moved: Option<(usize, Instant)>,
}

/// The lyrics follow the music again this long after the viewer moved in
/// them.
const LYRICS_FOLLOW: Duration = Duration::from_secs(5);
/// About what fits on a line of the stage, in narrow letters.
const LYRICS_WIDTH: usize = 56;
/// A row of lyrics, and the room between two lines, on the stage.
const LYRICS_ROW: f32 = 68.0;
const LYRICS_GAP: f32 = 22.0;
/// Their place on the stage is this high, and the line sung this far down.
const LYRICS_HEIGHT: f32 = 660.0;
const LYRICS_SUNG: f32 = 230.0;
/// The position is told four times a second: a line lights up a little
/// early rather than late.
const LYRICS_EARLY_MS: u64 = 200;

/// The lyrics as the screen shows them: its rows, and how far down they
/// are scrolled.
pub(super) struct LyricsView {
    pub(super) rows: Vec<crate::LyricsRow>,
    pub(super) scroll: f32,
}

/// `text` in lines of `LYRICS_WIDTH` at most, cut between words (Chinese,
/// Japanese and Korean letters are twice as wide, cut anywhere).
pub(super) fn wrapped(text: &str) -> Vec<String> {
    let width = |c: char| if c >= '\u{1100}' { 2 } else { 1 };
    let mut out = vec![String::new()];
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let w: usize = word.trim_end().chars().map(width).sum();
        if used > 0 && used + w > LYRICS_WIDTH {
            out.push(String::new());
            used = 0;
        }
        for c in word.chars() {
            if used + width(c) > LYRICS_WIDTH && c != ' ' {
                out.push(String::new());
                used = 0;
            }
            out.last_mut().unwrap().push(c);
            used += width(c);
        }
    }
    out.iter_mut().for_each(|l| *l = l.trim_end().to_string());
    out
}

impl MusicView {
    /// The shell's queue, when it is what plays.
    pub(super) fn queue(&self) -> Option<&QueueSession> {
        match &self.session {
            Some(MusicSource::Queue(q)) => Some(q),
            _ => None,
        }
    }

    /// The app whose queue plays.
    pub(super) fn queue_owner(&self) -> Option<&str> {
        self.queue().map(|s| s.owner.as_str())
    }

    pub(super) fn queue_mut(&mut self) -> Option<&mut QueueSession> {
        match &mut self.session {
            Some(MusicSource::Queue(q)) => Some(q),
            _ => None,
        }
    }

    /// The music that plays, as its screens show it.
    pub(super) fn now_playing(&self) -> Option<NowPlayingView<'_>> {
        match self.session.as_ref()? {
            MusicSource::Queue(s) => {
                let many = s.queue.items.len() > 1;
                let on = s.queue.item();
                Some(NowPlayingView {
                    from: &s.from,
                    note: "",
                    buffering: false,
                    look: s.look,
                    liked: on.and_then(|i| i.liked),
                    explicit: on.is_some_and(|i| i.explicit),
                    queue: s.queue.in_order().collect(),
                    shuffle: s.queue.shuffle,
                    repeat: s.queue.repeat,
                    can: Can {
                        previous: many,
                        next: many,
                        shuffle: many,
                        repeat: true,
                        jump: many,
                        seek: true,
                    },
                })
            }
            MusicSource::App(a) => {
                let c = a.state.can;
                Some(NowPlayingView {
                    from: &a.state.from,
                    note: &a.state.note,
                    buffering: a.state.buffering,
                    look: a.state.look,
                    liked: a.state.item.liked,
                    explicit: a.state.item.explicit,
                    queue: a.in_order(),
                    shuffle: a.state.shuffle,
                    repeat: a.repeat(),
                    can: Can {
                        previous: c.previous,
                        next: c.next,
                        shuffle: c.shuffle,
                        repeat: c.repeat,
                        jump: c.jump,
                        seek: c.seek,
                    },
                })
            }
        }
    }
}

impl Shell {
    /// Music plays, on the player's screen or behind another.
    pub(super) fn music_on(&self) -> bool {
        self.music.session.is_some()
    }

    /// The player's screen shows music: the queue's, or a title without
    /// pictures an app asked `play` for.
    pub(super) fn music_look(&self) -> bool {
        self.music_on()
            || (self.live.session.is_none()
                && self
                    .player
                    .info
                    .as_ref()
                    .is_some_and(|i| i.width == 0 && !i.audio_tracks.is_empty()))
    }

    /// What the player opens or plays is for someone: its screen is up, or
    /// it is music, which needs none.
    pub(super) fn title_wanted(&self) -> bool {
        self.nav.screen == Screen::Player || self.music_on()
    }

    /// `PlayMusic` from the app on top (run `run`).
    pub(super) fn play_music(&mut self, run: u64, mut req: MusicRequest) {
        let owner = self.running(run).map(|r| r.id.clone()).unwrap_or_default();
        if self.player.state.is_some() {
            self.stop_playback();
        }
        if req.items.len() > MAX_MUSIC_ITEMS {
            log::warn!(
                "music: {} pieces asked for, {MAX_MUSIC_ITEMS} kept",
                req.items.len()
            );
            req.items.truncate(MAX_MUSIC_ITEMS);
        }
        if req.items.is_empty() {
            return self.music_news(&owner, ended(Some("Nothing to play".into())));
        }
        log::info!("music: {} pieces, from {}", req.items.len(), req.start);
        let mut queue = Queue::new(req.items, req.start);
        queue.repeat = repeat_of(req.repeat);
        if req.shuffle {
            queue.set_shuffle(true, matte_media::video::mono_ns().unsigned_abs());
        }
        self.music.session = Some(MusicSource::Queue(QueueSession {
            owner,
            from: req.from,
            look: req.look,
            near_end: None,
            queue,
            failures: 0,
            probing: None,
        }));
        if self.music_open(req.start_ms) {
            self.nav.open_player();
            self.music_probe();
        }
    }

    /// Open the queue's piece. Whether it could.
    fn music_open(&mut self, start_ms: u64) -> bool {
        let Some(item) = self.music.queue().and_then(|s| s.queue.item()).cloned() else {
            return false;
        };
        let url = player_url(&item.url);
        if !self.begin_title(
            PlayerInput::container(url, item.headers),
            start_ms,
            NowPlaying::default(),
        ) {
            self.music_over(Some("The player service isn't running".into()));
            return false;
        }
        self.music_show(&MusicTags::default());
        // The app's picture now; the file's own once it has opened. The
        // last piece's stays until then: an album has one.
        if item.cover.is_some() {
            self.music_art(item.cover);
        }
        self.music_near_end();
        true
    }

    /// The last piece started: its app may add more.
    fn music_near_end(&mut self) {
        let Some(MusicSource::Queue(s)) = &mut self.music.session else {
            return;
        };
        let index = s.queue.index();
        if !s.queue.at_end() || s.near_end == Some(index) {
            return;
        }
        s.near_end = Some(index);
        let id = s.queue.item().map(|i| i.id.clone()).unwrap_or_default();
        let owner = s.owner.clone();
        self.music_news(&owner, MusicEvent::NearEnd { index, id });
    }

    /// Say what is on: the app's word, and the file's (`file`).
    fn music_show(&mut self, file: &MusicTags) {
        let Some(item) = self.music.queue().and_then(|s| s.queue.item()) else {
            return;
        };
        self.music_tags(merged(&item.tags, file));
        self.music_words();
    }

    /// The piece on is this.
    pub(super) fn music_tags(&mut self, tags: MusicTags) {
        if tags.lyrics != self.music.tags.lyrics {
            self.music.lyrics = matte_media::lyrics::parse(&tags.lyrics);
            self.music.lyrics_moved = None;
        }
        self.music.tags = tags;
    }

    /// Put what the queue's piece is into words.
    fn music_words(&mut self) {
        let Some(item) = self.music.queue().and_then(|s| s.queue.item()) else {
            return;
        };
        let tags = &self.music.tags;
        let title = name(tags, &item.url);
        self.player.now = Some(NowPlaying {
            subtitle: byline(tags),
            about: Some(about(tags, &title)),
            title,
            ..Default::default()
        });
    }

    /// Have what isn't known of the piece looked up, as far as the viewer's
    /// settings let (the player reads them).
    fn music_look_up(&mut self, info: &MediaInfo) {
        self.services.player(PlayerCommand::LookUp {
            id: self.player.title,
            uri: info.uri.clone(),
            tags: self.music.tags.clone(),
            has_cover: self.music.art_path.is_some(),
            duration_ms: info.duration_ms,
        });
    }

    /// Look again for what isn't known of the piece on: the viewer just let
    /// it be looked up, or plays it again.
    pub(super) fn music_look_again(&mut self) {
        if !self.music_look() {
            return;
        }
        if let Some(info) = self.player.info.clone() {
            self.music_look_up(&info);
        }
    }

    /// Something was found of title `id`: it fills in what wasn't known.
    pub(super) fn music_looked_up(&mut self, id: u64, found: MusicTags, cover: Option<String>) {
        if id != self.player.title || !self.music_look() {
            return;
        }
        self.music_tags(merged(&self.music.tags, &found));
        if let Some(MusicSource::Queue(s)) = &mut self.music.session {
            let i = s.queue.index();
            if let Some(item) = s.queue.items.get_mut(i) {
                // For the queue's list, and when it plays again.
                item.tags = MusicTags {
                    lyrics: std::mem::take(&mut item.tags.lyrics),
                    ..self.music.tags.clone()
                };
                item.cover = item.cover.take().or_else(|| cover.clone());
            }
            self.music_words();
        } else if let Some(now) = self.player.now.as_mut() {
            let a = about(&self.music.tags, &now.title);
            // Unless the app said what it is.
            if now
                .about
                .as_ref()
                .is_none_or(|o| o.poster.is_none() && o.overview.is_empty())
                && !a.credits.is_empty()
            {
                now.about = Some(a);
            }
        }
        if cover.is_some() && self.music.art_path.is_none() {
            self.music_art(cover);
        }
    }

    /// The line sung now, when the lyrics say.
    fn lyrics_at(&self) -> Option<usize> {
        matte_media::lyrics::at(
            &self.music.lyrics,
            self.player.position_ms + LYRICS_EARLY_MS,
        )
    }

    fn lyrics_timed(&self) -> bool {
        self.music.lyrics.iter().any(|l| l.at_ms.is_some())
    }

    /// The lines on screen (0: the cover is).
    pub(super) fn lyrics_lines(&self) -> usize {
        if self.music.lyrics_shown && self.music_look() {
            self.music.lyrics.len()
        } else {
            0
        }
    }

    /// The Lyrics button: them, or the cover.
    pub(super) fn lyrics_toggle(&mut self) {
        self.music.lyrics_shown = !self.music.lyrics_shown;
        self.nav.player_lyrics = None;
    }

    /// Up from the buttons: on the line sung.
    pub(super) fn lyrics_focus(&mut self) {
        self.nav.player_lyrics = Some(self.lyrics_at().unwrap_or(0));
    }

    /// Left alone for a moment, timed lyrics follow the music again and the
    /// focus goes back to the buttons.
    pub(super) fn lyrics_follow(&mut self) {
        let Some(line) = self.nav.player_lyrics.filter(|_| self.lyrics_timed()) else {
            self.music.lyrics_moved = None;
            return;
        };
        match self.music.lyrics_moved {
            Some((l, since)) if l == line => {
                if since.elapsed() >= LYRICS_FOLLOW {
                    self.nav.player_lyrics = None;
                    self.music.lyrics_moved = None;
                }
            }
            _ => self.music.lyrics_moved = Some((line, Instant::now())),
        }
    }

    /// The lyrics in place of the cover; None: the cover.
    pub(super) fn lyrics_view(&self) -> Option<LyricsView> {
        if self.lyrics_lines() == 0 {
            return None;
        }
        let (timed, on, focus) = (
            self.lyrics_timed(),
            self.lyrics_at(),
            self.nav.player_lyrics,
        );
        let look = focus.or(on);
        let (mut rows, mut y, mut at) = (Vec::new(), 0.0, 0.0);
        for (i, l) in self.music.lyrics.iter().enumerate() {
            if look == Some(i) {
                at = y;
            }
            // Nothing sung for a while.
            let text = if l.text.is_empty() && timed {
                "• • •"
            } else {
                &l.text
            };
            for text in wrapped(text) {
                rows.push(crate::LyricsRow {
                    text: text.into(),
                    y,
                    // 0 sung, 1 sung now, 2 to come, 3 nobody knows.
                    state: match on {
                        _ if !timed => 3,
                        Some(o) if i < o => 0,
                        Some(o) if i == o => 1,
                        _ => 2,
                    },
                    focused: focus == Some(i),
                });
                y += LYRICS_ROW;
            }
            y += LYRICS_GAP;
        }
        let scroll = if timed {
            at - LYRICS_SUNG
        } else {
            (at - LYRICS_SUNG).clamp(0.0, (y - LYRICS_HEIGHT).max(0.0))
        };
        Some(LyricsView { rows, scroll })
    }

    /// OK on a line of the lyrics: the music goes there.
    pub(super) fn lyrics_pick(&mut self, row: usize) {
        if let Some(at) = self.music.lyrics.get(row).and_then(|l| l.at_ms) {
            self.nav.player_lyrics = None;
            self.seek_to(at);
        }
    }

    /// A title opened: whether it is kept. Music's tags and cover come
    /// with it.
    pub(super) fn music_opened(&mut self, info: &MediaInfo) -> bool {
        if !self.music_on() {
            // An app's `play` of a file without pictures: its words, the
            // file's where it gave none.
            if info.width == 0 && self.live.session.is_none() {
                if let Some(now) = self.player.now.as_mut() {
                    let a = about(&info.tags, &now.title);
                    if now.about.is_none() && !a.credits.is_empty() {
                        now.about = Some(a);
                    }
                }
                if self.player.now.is_some() {
                    self.music_tags(info.tags.clone());
                    self.music_art(info.cover.clone());
                    self.music_look_up(info);
                }
            }
            return true;
        }
        if info.width > 0 {
            self.music_failed("This isn't music".into());
            return false;
        }
        if let Some(s) = self.music.queue_mut() {
            s.failures = 0;
            let i = s.queue.index();
            if let Some(item) = s.queue.items.get_mut(i) {
                item.duration_ms = info.duration_ms;
            }
        }
        self.music_show(&info.tags);
        let own = self
            .music
            .queue()
            .and_then(|s| s.queue.item())
            .and_then(|i| i.cover.clone());
        self.music_art(own.or_else(|| info.cover.clone()));
        self.music_look_up(info);
        true
    }

    /// Tell the player what follows the piece on, for no gap between them.
    pub(super) fn music_preload(&mut self) {
        let Some(s) = &self.music.queue() else { return };
        let mut after = s.queue.clone();
        let input = after
            .ended()
            .then(|| after.item())
            .flatten()
            .map(|i| PlayerInput::container(player_url(&i.url), i.headers.clone()));
        let title = self.player.title.wrapping_add(1).max(1);
        self.music.preload = input.is_some().then_some(title);
        self.services
            .player(PlayerCommand::Preload { input, title });
    }

    /// A title is being opened: nothing follows the one before.
    pub(super) fn music_no_preload(&mut self) {
        self.music.preload = None;
    }

    /// What followed without a gap is heard now.
    pub(super) fn music_followed(&mut self, info: MediaInfo, title: u64) {
        // Of a piece already left: another was asked for since.
        if self.music.preload != Some(title) || !self.music_on() {
            return;
        }
        self.player.title = title;
        self.player.position_ms = 0;
        self.player.seeking.reset();
        if let Some(s) = self.music.queue_mut() {
            s.queue.ended();
        }
        self.music_opened(&info);
        self.player.info = Some(info);
        self.music_preload();
    }

    /// Show the cover at `path` (None: there is none).
    pub(super) fn music_art(&mut self, path: Option<String>) {
        if path.is_some() && path == self.music.art_path {
            return;
        }
        self.music.art_path = path;
        self.music_art_load();
    }

    /// Make the cover's pictures on a thread; the last one's stay until
    /// they are in.
    pub(super) fn music_art_load(&mut self) {
        let Some(path) = self.music.art_path.clone() else {
            self.music.art = None;
            return;
        };
        let scale = self.picture_scale();
        std::thread::Builder::new()
            .name("cover".into())
            .spawn(move || {
                let made = make_art(&path, scale);
                on_ui(move |s| {
                    if s.music.art_path.as_ref() != Some(&path) {
                        return; // another piece since
                    }
                    s.music.art = match made {
                        Ok([cover, about, quick, home, backdrop, card]) => Some(Art {
                            cover: slint::Image::from_rgb8(cover),
                            about: slint::Image::from_rgb8(about),
                            quick: slint::Image::from_rgb8(quick),
                            home: slint::Image::from_rgb8(home),
                            backdrop: slint::Image::from_rgb8(backdrop),
                            card: slint::Image::from_rgb8(card),
                        }),
                        Err(e) => {
                            log::warn!("cover art: {path}: {e}");
                            None
                        }
                    };
                    s.sync();
                });
            })
            .ok();
    }

    /// An album playing, its screen up (headless renders): its third piece,
    /// with `cover`.
    pub fn music_demo(&mut self, cover: Option<String>) {
        let album = [
            ("Harbour Lights", 214),
            ("Salt and Wire", 187),
            ("The Long Way to Copper Coast", 341),
            ("Undertow", 256),
            ("Slack Water", 302),
        ];
        let items = album
            .iter()
            .enumerate()
            .map(|(i, (title, secs))| MusicItem {
                url: format!("file:///run/media/sda1/Copper%20Coast/{}.flac", i + 1),
                tags: MusicTags {
                    title: title.to_string(),
                    artists: vec!["Mara Quist".into(), "The Breakwaters".into()],
                    ..Default::default()
                },
                cover: cover.clone(),
                duration_ms: secs * 1000,
                ..Default::default()
            })
            .collect();
        self.music.session = Some(MusicSource::Queue(QueueSession {
            owner: String::new(),
            from: String::new(),
            look: MusicLook::default(),
            near_end: None,
            queue: Queue::new(items, 2),
            failures: 0,
            probing: None,
        }));
        let info = MediaInfo {
            uri: "file:///run/media/sda1/Copper Coast/3.flac".into(),
            title: String::new(),
            duration_ms: 341_000,
            width: 0,
            height: 0,
            frame_rate_num: 0,
            frame_rate_den: 1,
            dynamic_range: DynamicRange::Sdr,
            mastering: None,
            audio_tracks: vec![Track {
                index: 0,
                codec: "flac".into(),
                language: None,
                channels: Some(2),
                title: None,
                default: true,
                forced: false,
                hearing_impaired: false,
                bitmap: false,
            }],
            subtitle_tracks: vec![],
            decoder: String::new(),
            tags: MusicTags {
                album: "Copper Coast".into(),
                album_artist: "Mara Quist".into(),
                track: Some(3),
                track_total: Some(5),
                date: "2024-09-13".into(),
                genres: vec!["Folk".into(), "Ambient".into()],
                composer: "M. Quist".into(),
                label: "Tideline Records".into(),
                isrc: "SEX012400003".into(),
                track_gain: "-6.21 dB".into(),
                lyrics: "[00:71.00] We left before the harbour lights\n[01:19.50] The radio was on, the windows down\n[01:28.00] And every mile of wire along the water was humming like a string we hadn't learned to play\n[01:35.20] It's the long way to Copper Coast\n[01:43.00] The long way, the long way round\n[01:51.00] And I'd take it again".into(),
                other: vec![("ENCODER".into(), "reference libFLAC 1.4.3".into())],
                ..Default::default()
            },
            cover: None,
            sample_rate: 96_000,
            sample_bits: 24,
        };
        self.music_opened(&info);
        self.player.info = Some(info);
        self.player.tracks = (Some(0), None);
        self.player.state = Some(PlaybackState::Playing);
        self.player.position_ms = 97_000;
        self.player.stats = Some(PlaybackStats {
            container: "raw FLAC".into(),
            bitrate_kbps: Some(2874),
            clock: "sound".into(),
            audio: Some(AudioStats {
                codec: "flac".into(),
                channels: 2,
                layout: "stereo".into(),
                sample_rate: 96_000,
                output_channels: 2,
                output_rate: 96_000,
                output_format: "S32".into(),
                device: Some("hw:0,3".into()),
                device_delay_ms: 170,
                ..Default::default()
            }),
            ..Default::default()
        });
        self.nav.open_player();
        self.sync();
    }

    /// The cover is in (headless renders wait for it).
    pub fn music_art_ready(&self) -> bool {
        self.music.art.is_some()
    }

    /// Ask for the tags of the next piece of the queue that has no title
    /// yet, one at a time: the queue's list fills in.
    fn music_probe(&mut self) {
        let Some(MusicSource::Queue(s)) = &mut self.music.session else {
            return;
        };
        let from = s.probing.take().map_or(0, |(_, i)| i + 1);
        let next = (from..s.queue.items.len()).find(|&i| {
            let item = &s.queue.items[i];
            item.tags.title.is_empty() && matte_app::uri::file_path(&item.url).is_some()
        });
        let Some(i) = next else { return };
        self.music.probes += 1;
        let id = self.music.probes;
        s.probing = Some((id, i));
        let uri = player_url(&s.queue.items[i].url);
        self.services.player(PlayerCommand::Probe { id, uri });
    }

    /// The answer to `music_probe`.
    pub(super) fn music_probed(&mut self, id: u64, tags: MusicTags, duration_ms: u64) {
        let Some(s) = self.music.queue_mut() else {
            return;
        };
        let Some((_, i)) = s.probing.filter(|p| p.0 == id) else {
            return;
        };
        if let Some(item) = s.queue.items.get_mut(i) {
            item.tags = merged(&item.tags, &tags);
            // Lyrics come again when it plays: 2000 pieces' aren't kept.
            item.tags.lyrics = String::new();
            if duration_ms > 0 {
                item.duration_ms = duration_ms;
            }
        }
        self.music_probe();
    }

    /// The piece played to its end.
    pub(super) fn music_ended(&mut self) {
        let more = self.music.queue_mut().is_some_and(|s| s.queue.ended());
        if more {
            self.music_open(0);
        } else {
            self.stop_playback();
        }
    }

    /// The piece can't be played: the next one, unless none can.
    pub(super) fn music_failed(&mut self, message: String) {
        let Some(s) = self.music.queue_mut() else {
            return;
        };
        s.failures += 1;
        let on = s.failures < MAX_FAILURES.min(s.queue.items.len()) && s.queue.next();
        self.toast(message.clone(), 2);
        if on {
            self.music_open(0);
        } else {
            self.player.error = Some(message);
            self.stop_playback();
        }
    }

    /// What the viewer asks of the music, from its buttons or the media
    /// keys: whether its source took it. What it doesn't take (play, pause,
    /// seek and stop of the queue) is the player's, as for any title.
    pub(super) fn music_control(&mut self, c: MusicControl) -> bool {
        match (&self.music.session, c) {
            (None, _) => false,
            (Some(MusicSource::App(_)), c) => {
                self.now_playing_control(c);
                true
            }
            (Some(MusicSource::Queue(_)), c) => match c {
                MusicControl::Skip(d) => {
                    self.music_skip(d);
                    true
                }
                MusicControl::Jump(n) => {
                    self.music_jump(n);
                    true
                }
                MusicControl::Shuffle => {
                    self.music_shuffle();
                    true
                }
                MusicControl::Repeat => {
                    self.music_repeat();
                    true
                }
                MusicControl::Like => {
                    self.music_like();
                    true
                }
                MusicControl::PlayPause
                | MusicControl::Play
                | MusicControl::Pause
                | MusicControl::Seek(_)
                | MusicControl::Stop => false,
            },
        }
    }

    /// Next (1) or Previous (-1).
    fn music_skip(&mut self, d: i32) {
        let restart = d < 0 && self.player.position_ms > PREVIOUS_RESTARTS_MS;
        let Some(s) = self.music.queue_mut() else {
            return;
        };
        let moved = if d > 0 {
            s.queue.next()
        } else {
            !restart && s.queue.previous()
        };
        if moved {
            self.music_open(0);
        } else if d < 0 {
            self.seek_to(0);
        }
    }

    /// OK on the queue's `n`th row.
    fn music_jump(&mut self, n: usize) {
        if self.music.queue_mut().is_some_and(|s| s.queue.jump(n)) {
            self.music_open(0);
        }
    }

    fn music_shuffle(&mut self) {
        if let Some(s) = self.music.queue_mut() {
            let on = !s.queue.shuffle;
            s.queue
                .set_shuffle(on, matte_media::video::mono_ns().unsigned_abs());
            self.music_preload();
        }
    }

    fn music_repeat(&mut self) {
        if let Some(s) = self.music.queue_mut() {
            s.queue.repeat = match s.queue.repeat {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            };
            self.music_preload();
        }
    }

    /// The music is over: its app hears it.
    pub(super) fn music_over(&mut self, error: Option<String>) {
        if self.music.app().is_some() {
            return self.now_playing_end(true);
        }
        self.music.art_path = None;
        self.music.art = None;
        match self.music.session.take() {
            Some(MusicSource::Queue(s)) => {
                log::info!("music: over");
                self.music_news(&s.owner, ended(error));
            }
            Some(MusicSource::App(_)) | None => {}
        }
        self.kept_follow_music();
    }

    /// Where the piece on is, for the app that asked.
    pub(super) fn music_progress(&mut self, position_ms: u64, duration_ms: u64, paused: bool) {
        if let Some(s) = &self.music.queue() {
            let index = s.queue.index();
            let news = MusicEvent::Progress {
                index,
                id: s.queue.item().map(|i| i.id.clone()).unwrap_or_default(),
                position_ms,
                duration_ms,
                paused,
                shuffle: s.queue.shuffle,
                repeat: music_repeat(s.queue.repeat),
            };
            self.music_news(&s.owner, news);
        }
    }

    /// The app whose queue plays came on screen: where it is, so that it
    /// knows from its start.
    pub(super) fn music_tell_where(&mut self, id: &str) {
        if self.music.queue().is_some_and(|s| s.owner == id) {
            let duration = self.title_duration_ms().unwrap_or(0);
            let paused = self.player.state != Some(PlaybackState::Playing);
            self.music_progress(self.player.position_ms, duration, paused);
        }
    }

    /// News of its queue, to the app that played it if it runs.
    fn music_news(&self, owner: &str, news: MusicEvent) {
        if let Some(r) = self.music_run(owner) {
            r.send(&AppEvent::Music(news));
        }
    }

    /// The run of app `id` that hears of its music.
    fn music_run(&self, id: &str) -> Option<&crate::apps::process::Running> {
        self.apps
            .running
            .iter()
            .chain(self.apps.kept.iter())
            .rev()
            .find(|r| r.id == id && !r.stopping)
    }

    /// The heart of the piece on: the screen shows it at once, the app
    /// hears of it.
    fn music_like(&mut self) {
        let Some(MusicSource::Queue(s)) = &mut self.music.session else {
            return;
        };
        let index = s.queue.index();
        let Some(item) = s.queue.items.get_mut(index) else {
            return;
        };
        let Some(on) = item.liked.map(|l| !l) else {
            return;
        };
        item.liked = Some(on);
        let (id, owner) = (item.id.clone(), s.owner.clone());
        self.music_news(&owner, MusicEvent::Like { index, id, on });
    }

    /// What app run `run` asks of the queue it played: ignored when the
    /// music on isn't its app's.
    pub(super) fn music_call(&mut self, run: u64, call: MusicCall) {
        let id = self.running(run).map(|r| r.id.clone());
        if id.is_none() || self.music.queue().map(|s| &s.owner) != id.as_ref() {
            log::info!("music: run {run} asks of music that isn't its own: ignored");
            return;
        }
        match call {
            MusicCall::Control(c) => self.music_command(c),
            MusicCall::Add { mut items, next } => {
                let Some(s) = self.music.queue_mut() else {
                    return;
                };
                let room = MAX_MUSIC_ITEMS.saturating_sub(s.queue.items.len());
                if items.len() > room {
                    log::warn!("music: {} pieces added, {room} kept", items.len());
                    items.truncate(room);
                }
                log::info!("music: {} pieces added", items.len());
                s.queue.add(items, next);
                self.music_preload();
                self.sync_player_light();
            }
            MusicCall::Change(c) => self.music_change(c),
        }
    }

    /// The app's own buttons, as the viewer's.
    fn music_command(&mut self, c: NowPlayingCommand) {
        match c {
            NowPlayingCommand::Play => self.apply(Effect::Play),
            NowPlayingCommand::Pause => self.apply(Effect::Pause),
            NowPlayingCommand::Next => self.music_skip(1),
            NowPlayingCommand::Previous => self.music_skip(-1),
            NowPlayingCommand::Seek { position_ms } => self.seek_to(position_ms),
            NowPlayingCommand::Jump { index } => {
                if let Some(n) = self.music.queue().and_then(|s| s.queue.place(index)) {
                    self.music_jump(n);
                }
            }
            NowPlayingCommand::Shuffle { on } => {
                if self.music.queue().is_some_and(|s| s.queue.shuffle != on) {
                    self.music_shuffle();
                }
            }
            NowPlayingCommand::Repeat { mode } => {
                if let Some(s) = self.music.queue_mut() {
                    s.queue.repeat = repeat_of(mode);
                    self.music_preload();
                }
            }
            NowPlayingCommand::Stop => self.stop_playback(),
            NowPlayingCommand::Like { .. } => {}
        }
        self.sync_player_light();
    }

    /// More of a piece of the queue, from its app.
    fn music_change(&mut self, c: MusicChange) {
        let Some(s) = self.music.queue_mut() else {
            return;
        };
        let on = s.queue.index() == c.index;
        let Some(item) = s.queue.items.get_mut(c.index) else {
            log::info!("music: no piece {} to change", c.index);
            return;
        };
        if let Some(l) = c.lyrics.clone() {
            item.tags.lyrics = l;
        }
        if c.cover.is_some() {
            item.cover = c.cover.clone();
        }
        if c.liked.is_some() {
            item.liked = c.liked;
        }
        if !on {
            return;
        }
        if let Some(l) = c.lyrics {
            let tags = MusicTags {
                lyrics: l,
                ..self.music.tags.clone()
            };
            self.music_tags(tags);
        }
        if c.cover.is_some() {
            self.music_art(c.cover);
        }
        self.sync_player_light();
    }

    /// `volume` goes (pulled out, or its disc is being ejected): the music
    /// from it stops.
    pub(super) fn music_volume_gone(&mut self, volume: &Volume) {
        let Some(item) = self.music.queue().and_then(|s| s.queue.item()) else {
            return;
        };
        let from_it = match &volume.state {
            VolumeState::Mounted { path, .. } => {
                matte_app::uri::file_path(&item.url).is_some_and(|f| f.starts_with(path))
            }
            VolumeState::AudioCd { device } => matte_cdda::Location::parse(&item.url)
                .is_some_and(|l| l.device == std::path::Path::new(device)),
            _ => false,
        };
        if from_it {
            self.stop_playback();
        }
    }
}

fn ended(error: Option<String>) -> MusicEvent {
    MusicEvent::Ended { error }
}

/// A file URI is escaped (`%20`); the player opens the path as it is.
pub(super) fn player_url(url: &str) -> String {
    match matte_app::uri::file_path(url) {
        Some(path) => format!("file://{}", path.display()),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(n: usize, start: usize) -> Queue {
        let items = (0..n)
            .map(|i| MusicItem {
                url: format!("file:///m/{i}.flac"),
                ..Default::default()
            })
            .collect();
        Queue::new(items, start)
    }

    #[test]
    fn the_queue_plays_in_order_and_ends() {
        let mut q = queue(3, 1);
        assert_eq!(q.index(), 1);
        assert!(q.ended());
        assert_eq!(q.index(), 2);
        assert!(!q.ended(), "nothing after the last");
        assert!(q.previous() && q.previous());
        assert_eq!(q.index(), 0);
        assert!(!q.previous());
        assert_eq!(queue(2, 9).index(), 1, "a start past the end");
        assert!(queue(0, 0).item().is_none());
    }

    #[test]
    fn repeat_goes_round_or_stays() {
        let mut q = queue(2, 1);
        q.repeat = Repeat::All;
        assert!(q.ended());
        assert_eq!(q.index(), 0);
        assert!(q.previous());
        assert_eq!(q.index(), 1);
        q.repeat = Repeat::One;
        assert!(q.ended());
        assert_eq!(q.index(), 1, "the same again");
        assert!(q.next());
        assert_eq!(q.index(), 0, "Next still goes on");
    }

    #[test]
    fn shuffle_keeps_the_piece_on_and_plays_each_once() {
        for seed in 0..50 {
            let mut q = queue(10, 4);
            q.set_shuffle(true, seed);
            assert_eq!(q.index(), 4);
            let mut seen = vec![q.index()];
            while q.next() {
                seen.push(q.index());
            }
            let mut all = seen.clone();
            all.sort();
            assert_eq!(all, (0..10).collect::<Vec<_>>(), "{seen:?}");
            let on = q.index();
            q.set_shuffle(false, 0);
            assert_eq!(q.index(), on);
            assert_eq!(q.next(), on < 9);
        }
        let mut one = queue(1, 0);
        one.set_shuffle(true, 7);
        assert!(!one.next());
    }

    #[test]
    fn added_pieces_keep_their_places_and_next_plays_next() {
        let more = |n: usize| -> Vec<MusicItem> {
            (0..n)
                .map(|i| MusicItem {
                    id: format!("new-{i}"),
                    ..Default::default()
                })
                .collect()
        };
        // At the end, in order.
        let mut q = queue(3, 2);
        assert!(q.at_end());
        q.add(more(2), false);
        assert!(!q.at_end());
        let order: Vec<_> = std::iter::from_fn(|| q.next().then(|| q.index())).collect();
        assert_eq!(order, [3, 4]);
        // Next: right after the one on, in shuffle too, and after it
        // again once shuffle is off.
        for seed in 0..20 {
            let mut q = queue(6, 1);
            q.set_shuffle(true, seed);
            q.add(more(2), true);
            assert_eq!(q.items[6].id, "new-0");
            assert!(q.next());
            assert_eq!(q.index(), 6);
            assert!(q.next());
            assert_eq!(q.index(), 7);
            q.set_shuffle(false, 0);
            assert_eq!(q.index(), 7);
            assert!(q.previous());
            assert_eq!(q.index(), 6);
            assert!(q.previous());
            assert_eq!(q.index(), 1);
            assert_eq!(q.place(7), Some(3));
        }
        // To an empty queue: it plays from the first.
        let mut q = Queue::default();
        q.add(more(1), true);
        assert_eq!(q.item().map(|i| i.id.as_str()), Some("new-0"));
    }

    #[test]
    fn long_lines_are_cut_between_words() {
        assert_eq!(wrapped("Short"), ["Short"]);
        assert_eq!(wrapped(""), [""]);
        let long = "one two three ".repeat(12);
        let w = wrapped(&long);
        assert!(w.len() > 1);
        assert!(w.iter().all(|l| l.chars().count() <= LYRICS_WIDTH));
        assert_eq!(w.join(" "), long.trim_end());
        assert_eq!(wrapped(&"원".repeat(40)).len(), 2);
    }

    #[test]
    fn the_apps_words_win_and_the_files_fill_in() {
        let app = MusicTags {
            title: "Time".into(),
            ..Default::default()
        };
        let file = MusicTags {
            title: "04 time".into(),
            artists: vec!["Pink Floyd".into()],
            album: "The Dark Side of the Moon".into(),
            date: "1973-03-01".into(),
            track: Some(4),
            track_total: Some(10),
            other: vec![("TBPM".into(), "120".into())],
            lyrics: "Ticking away".into(),
            ..Default::default()
        };
        let t = merged(&app, &file);
        assert_eq!(name(&t, "file:///x/a.flac"), "Time");
        assert_eq!(byline(&t), "Pink Floyd · The Dark Side of the Moon · 1973");
        let rows = about(&t, "Time").credits;
        let row = |k: &str| rows.iter().find(|r| r.0 == k).map(|r| r.1.as_str());
        assert_eq!(row("Track"), Some("4 of 10"));
        assert_eq!(row("TBPM"), Some("120"));
        assert_eq!(row("Composer"), None);
        assert_eq!(row("Lyrics"), None, "they have a panel of their own");
        let none = MusicTags::default();
        assert_eq!(name(&none, "file:///x/My%20song.mp3"), "My song");
        assert_eq!(name(&none, "https://h/a"), "Untitled");
        assert_eq!(byline(&none), "");
    }
}
