//! What an app asks of the shell.

use super::*;

// A message, made once and sent: `Play`'s size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AppRequest {
    /// First message: the protocol the app speaks.
    Hello { protocol: u32 },
    /// The surface holds a new frame: `width` x `height` premultiplied
    /// RGBA pixels, `stride` pixels per row, from its first byte. Only the
    /// `damage` rectangles changed since the last frame (all of it for the
    /// first). The app doesn't touch the surface again until `FrameDone`.
    Frame {
        width: u32,
        height: u32,
        stride: u32,
        damage: Vec<Rect>,
    },
    /// A new frame drawn by the GPU (decision 0044), in buffer `buffer` of
    /// the app's own (one of a few it draws into in turn): premultiplied
    /// ARGB8888 (`fourcc`) with `modifier`, its planes in the app's
    /// DMA-BUFs `fds` (its own fd numbers: the shell takes them from the
    /// app's process, the first time it sees the buffer), at `offsets`,
    /// `pitches` bytes a row. Only when `Welcome::features` has
    /// [`FEATURE_GPU_SURFACE`]. The buffer is the shell's until
    /// `AppEvent::Release` names it; `FrameDone` says when to draw the next
    /// frame, as for `Frame`. The GPU's work on it is done when the shell
    /// reads it (the kernel's implicit fences, as Wayland's linux-dmabuf).
    GpuFrame {
        buffer: u32,
        fds: [i32; 4],
        width: u32,
        height: u32,
        fourcc: u32,
        modifier: u64,
        planes: u32,
        offsets: [u32; 4],
        pitches: [u32; 4],
    },
    /// The viewer is done with the app (Back on its first screen): the
    /// shell shows what was on screen before and stops the app.
    Close,
    /// Open a URI with the app that handles it (this one included).
    OpenUri { uri: String },
    /// Play a video or a song with the system player. The shell takes the
    /// screen; `PlaybackEnded` says when and where it stopped.
    Play(PlayRequest),
    /// Play music with the system player (decision 0061): a queue the
    /// shell keeps, which goes on once the player's screen, and the app,
    /// are left. Only when `Welcome::features` has [`FEATURE_MUSIC`].
    PlayMusic(MusicRequest),
    /// The queue the app played with `PlayMusic`, after it started: what
    /// the viewer's buttons do, pieces added, pieces told more of. Ignored
    /// when the music on isn't this app's.
    Music(MusicCall),
    /// Music the app plays itself (its audio stream), shown on the
    /// system's music screens (decision 0062): the viewer's buttons and
    /// media keys come back as `AppEvent::NowPlaying`. Only when
    /// `Welcome::features` has [`FEATURE_NOW_PLAYING`].
    NowPlaying(NowPlayingRequest),
    /// Show `channel` on Home, in place of the app's channel with the same
    /// id. Kept by the shell (on the data partition) until the app removes
    /// or replaces it, whether the app is running or not.
    Publish { channel: Channel },
    /// Remove one of the app's channels.
    Unpublish { id: String },
    /// A toast. `history`: also kept in Quick settings' notifications
    /// (for what the viewer may have missed), else shown only.
    Notify {
        text: String,
        tone: Tone,
        history: bool,
    },
    /// Ask the viewer for text with the system keyboard. Answered by
    /// `TextEntered` with the same `id`.
    TextInput(TextRequest),
    /// The system API: allowed to system apps only (decision 0022).
    System(SystemRequest),
    /// A channel provider's channels (decision 0034), in place of all it
    /// published before: those no longer listed go, with their guide.
    /// Kept by the shell like Home's channels. Only for apps whose
    /// manifest `provides` "live-tv".
    PublishLineup { channels: Vec<LiveChannel> },
    /// What is on one of the provider's channels, in place of what it
    /// published for it before. Programmes that have ended are dropped by
    /// the shell.
    PublishGuide {
        channel: String,
        programmes: Vec<Programme>,
    },
    /// The answer to `ResolveChannel` with the same `id`: where the
    /// channel plays now, or why it can't.
    ChannelResolved {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<LiveStream>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `RefreshLineup` with the same `id`: what had to be
    /// published was (`error`: why not).
    LineupRefreshed {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Sound the app makes itself, played by the system player while the
    /// app stays on screen (decision 0041). Only when `Welcome::features`
    /// has [`FEATURE_AUDIO_STREAM`].
    Audio(AudioRequest),
    /// Video and sound the app feeds, played by
    /// the system player under the app's UI (`org.matte.player.v1`'s
    /// `OpenStream`, sandboxed apps only).
    Stream(StreamRequest),
}

/// An app-fed stream. Tagged `call`, inside an `AppRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "kebab-case")]
pub enum StreamRequest {
    /// Open it, paused: the pipes the shell made in its run folder and
    /// pumps the app's into (IVF video, ADTS sound), and where the sound
    /// starts on the video's timeline. A stream already open ends first.
    Start {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<String>,
        audio_offset_ms: i64,
    },
    /// Top-left and size, in ten-thousandths of the stage.
    Bounds {
        rect: [u32; 4],
    },
    Play,
    Pause,
    Stop,
}

/// `Welcome::features`: the shell plays an app's own sound
/// ([`AppRequest::Audio`]).
pub const FEATURE_AUDIO_STREAM: &str = "audio-stream";

/// `Welcome::features`: the shell takes frames the app's GPU drew
/// ([`AppRequest::GpuFrame`]), on `Welcome::render_node`.
pub const FEATURE_GPU_SURFACE: &str = "gpu-surface";

/// `Welcome::features`: the shell plays music ([`AppRequest::PlayMusic`]).
pub const FEATURE_MUSIC: &str = "music-player";

/// The most pieces a queue takes: the shell drops those past it.
pub const MAX_MUSIC_ITEMS: usize = 2000;

/// Music to play, in order, in place of whatever plays.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MusicRequest {
    pub items: Vec<MusicItem>,
    /// The piece it starts with (its place in `items`), and where in it.
    #[serde(default)]
    pub start: usize,
    #[serde(default)]
    pub start_ms: u64,
    /// How it starts: in a random order (the piece `start` first), and
    /// going round.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: MusicRepeat,
    /// What it is played from ("Road Trip", a playlist), shown above the
    /// title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// How its screen looks while it plays.
    #[serde(default, skip_serializing_if = "MusicLook::is_default")]
    pub look: MusicLook,
}

/// How the music's screen looks for an app's music (decision 0064): the
/// shell draws it, the app picks the layout and a tint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MusicLook {
    #[serde(default)]
    pub layout: MusicLayout,
    /// The backdrop's colour and what is on (shuffle, repeat, the heart),
    /// as RGB; none: the theme's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[u8; 3]>,
}

impl MusicLook {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MusicLayout {
    /// The cover in the middle, what plays with the buttons.
    #[default]
    Centered,
    /// The cover at the left, what plays large at its right.
    Side,
}

/// What an app asks of the queue it played (`AppRequest::Music`). Tagged
/// `call`, inside an `AppRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "kebab-case")]
pub enum MusicCall {
    /// What the viewer's buttons do (`Like` is the viewer's own: ignored).
    /// `Jump`'s index is a place in the queue's items, as in the events.
    Control(NowPlayingCommand),
    /// More pieces: right after the one on (`next`), or at the end. Their
    /// places in the items follow the last one's, whichever.
    Add {
        items: Vec<MusicItem>,
        #[serde(default)]
        next: bool,
    },
    /// More of the `index`th piece: what is set replaces what it had.
    Change(MusicChange),
}

/// What an app tells of a piece of its queue after it played it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MusicChange {
    /// Its place in the queue's items.
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
}

/// One piece of music.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MusicItem {
    /// `file:///…`, `http(s)://…`, or a CD's track,
    /// `cdda:///dev/sr0?track=3` (`matte_cdda::Location`).
    pub url: String,
    /// Sent with every request for `url` (see `PlayRequest::headers`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    /// What the app knows of it: wins over the file's own tags, which fill
    /// in the rest.
    #[serde(default)]
    pub tags: crate::MusicTags,
    /// Its cover art, like `PlayAbout::poster` but square; without, the
    /// file's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Its length if known, for the queue's list.
    #[serde(default)]
    pub duration_ms: u64,
    /// The app's own name for it, given back with its news.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Marked explicit: an E by its title.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    /// Whether the viewer likes it (a heart, full or empty); none: no
    /// heart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
    /// The heading it is under in the queue's list, shown where it
    /// changes ("Next in queue", "Next from Road Trip").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
}

/// What happens to the music an app asked for, while the app runs. Tagged
/// `news`, as `AudioEvent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "news", rename_all = "kebab-case")]
pub enum MusicEvent {
    /// Where it is: when a piece has opened, when it starts or pauses, and
    /// every 10 s while it plays, and when the app comes back while it
    /// plays. `index`: its place in the queue's items (the request's,
    /// then those added), `id` the app's name for it.
    Progress {
        index: usize,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        position_ms: u64,
        /// 0 when unknown.
        duration_ms: u64,
        paused: bool,
        #[serde(default)]
        shuffle: bool,
        #[serde(default)]
        repeat: MusicRepeat,
    },
    /// The viewer liked the piece (`on`), or no longer does: the heart
    /// changed on screen already.
    Like {
        index: usize,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        on: bool,
    },
    /// The last piece started, and nothing plays after it: the app may
    /// add more (a radio, a mix).
    NearEnd {
        index: usize,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
    },
    /// The music is over: the queue ended, the viewer stopped it, something
    /// else plays, or it couldn't be played (`error`, for the viewer).
    Ended {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// `Welcome::features`: the shell shows music the app plays itself
/// ([`AppRequest::NowPlaying`]).
pub const FEATURE_NOW_PLAYING: &str = "now-playing";

/// The most pieces of a `NowPlayingState::queue`: the shell drops those
/// past it.
pub const MAX_NOW_PLAYING_QUEUE: usize = 500;

/// Music an app plays itself (decision 0062). Tagged `call`, inside an
/// `AppRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "kebab-case")]
pub enum NowPlayingRequest {
    /// What is on, in place of what was said before. The first one ends
    /// any other music. For the app on screen only.
    Set(NowPlayingState),
    /// Show the player's screen with it.
    Open,
    /// The music is over: its screens go.
    Clear,
}

/// How an app's own music goes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct NowPlayingState {
    /// The piece on (its `url` unused): what is known of it, its cover,
    /// its length, its lyrics (`tags.lyrics`).
    pub item: MusicItem,
    /// The pieces in the order they play, `item` among them at `index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<MusicItem>,
    #[serde(default)]
    pub index: usize,
    /// Where the piece was when this was sent: the shell moves it on while
    /// it isn't paused.
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: MusicRepeat,
    #[serde(default)]
    pub can: MusicCan,
    /// What it is played from ("Road Trip", a playlist), shown above the
    /// title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// A line under the title, for what the viewer should know ("Your
    /// key expires in 3 days").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// It is loading: the position stays where it is until a `Set` says
    /// otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub buffering: bool,
    /// How its screen looks.
    #[serde(default, skip_serializing_if = "MusicLook::is_default")]
    pub look: MusicLook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MusicRepeat {
    #[default]
    Off,
    All,
    One,
}

/// What the viewer can ask of an app's music: the others' buttons don't
/// show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MusicCan {
    #[serde(default)]
    pub previous: bool,
    #[serde(default)]
    pub next: bool,
    #[serde(default)]
    pub seek: bool,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: bool,
    /// To another piece of the queue.
    #[serde(default)]
    pub jump: bool,
}

/// What the viewer asks of an app's own music. Tagged `command`, inside an
/// `AppEvent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "kebab-case")]
pub enum NowPlayingCommand {
    Play,
    Pause,
    Next,
    Previous,
    Seek { position_ms: u64 },
    /// To the `index`th piece of the queue.
    Jump { index: usize },
    Shuffle { on: bool },
    Repeat { mode: MusicRepeat },
    /// The viewer stopped the music, or something else plays: the app
    /// stops playing; its screens are gone already.
    Stop,
    /// The viewer liked the `index`th piece of the queue (`on`), or no
    /// longer does: the heart changed on screen already.
    Like {
        index: usize,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
        on: bool,
    },
}

/// An app's audio stream (decision 0041). Tagged `call`: it travels inside
/// an `AppRequest`, whose tag is `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "kebab-case")]
pub enum AudioRequest {
    /// Open a stream: answered by `AudioEvent::Started` with the pipe to
    /// write it into (a WAV header, then interleaved signed 16-bit
    /// little-endian samples at `rate` and `channels`), or `Ended` with
    /// why not. A stream already open ends first. For the app on screen
    /// only; anything else that plays ends it.
    Start {
        rate: u32,
        channels: u16,
    },
    /// Hold what is queued and stay silent; `Resume` goes on from there.
    Pause,
    Resume,
    /// End the stream (closing the pipe does too).
    Stop,
}

/// What happens to an app's audio stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "news", rename_all = "kebab-case")]
pub enum AudioEvent {
    /// The stream is open: write it into the pipe at `path`.
    Started { path: String },
    /// It ended: the app stopped it or closed the pipe, something else
    /// plays, or it couldn't be played (`error`, in words for the viewer).
    Ended {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// A rectangle of the surface, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    Success,
    #[default]
    Info,
    Warning,
}

/// What to play, for the system player.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlayRequest {
    /// What the player opens: `file:///…`, `http(s)://…`, anything FFmpeg
    /// reads; a disc's title, `dvd://…?title=N`, `bluray://…?title=N`
    /// (`matte_disc::Location`).
    pub url: String,
    /// Shown by the player's controls and information panel.
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// Where to start, in ms from the beginning.
    #[serde(default)]
    pub start_ms: u64,
    /// Sent with every request for `url` when it is http(s): credentials
    /// (a token) travel here, never in the URL, which is logged and shown
    /// on the player's information panel. The shell never logs or shows
    /// them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    /// What the title is, for the player's About panel. None: the player
    /// has no About button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<PlayAbout>,
    /// The title's chapters, in order. None: the player has no Chapters
    /// button and its progress bar is one piece.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<Chapter>,
    /// Pictures of the title over time, shown above the progress bar while
    /// the viewer seeks (decision 0030). Empty: the time alone is shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trickplay: Vec<TrickplayImage>,
    /// Sound tracks at URLs of their own, for a title whose `url` is the
    /// video alone (adaptive streaming, decision 0052): `url`'s own sound,
    /// if any, isn't played. Empty: the sound is `url`'s.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio: Vec<PlayAudio>,
    /// Text subtitles at URLs of their own, offered with the title's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<PlaySubtitle>,
    /// Parts the player passes over by itself as playback reaches them
    /// (decision 0052), in any order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<SkipRange>,
}

/// A sound track at a URL of its own (`PlayRequest::audio`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlayAudio {
    /// `http(s)://…`, sent `PlayRequest::headers` like the video.
    pub url: String,
    /// ISO 639 ("en", "fra").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What the viewer sees in Audio; the language's name without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Plays first. None marked: the first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// Text subtitles at a URL of their own (`PlayRequest::subtitles`):
/// WebVTT, SRT or ASS.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlaySubtitle {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// On from the start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// Only the foreign-language parts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
}

/// A part of the title the player passes over (`PlayRequest::skip`): a
/// sponsor, an intro. Reached by playing, playback goes on from `end_ms`
/// and the player shows `label`; a seek into it plays it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkipRange {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Shown when it is passed over ("Sponsor skipped"); "Skipped" without.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// One trickplay picture: what the title shows from `start_ms` until the
/// next picture's start.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TrickplayImage {
    /// From when it shows the title, in ms from the beginning.
    pub start_ms: u64,
    /// An absolute path the shell can read (PNG, JPEG or WebP), in the
    /// app's data folder or its own files, like `PlayAbout::poster`. Read
    /// when it is needed, not before.
    pub path: String,
    /// The picture is only this part of the file, in its pixels: `[x, y,
    /// width, height]`. For sheets of tiles (Jellyfin's: 10 × 10 pictures
    /// a file), every tile of a sheet is an entry with the same `path`.
    /// None: the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
}

/// What a title is, as the player's About panel shows it (decision 0026).
/// Every field is optional: what is missing isn't shown.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlayAbout {
    /// The title's own name when it isn't `PlayRequest::title` (an
    /// episode's, under its show's).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_min: Option<u32>,
    /// What viewers think of it, out of 10 (shown "★ 6.8").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    /// Age rating ("12", "PG-13").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub overview: String,
    /// Who made it: ("Director", "Sacha Goedegebure"), in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<(String, String)>,
    /// Poster, 2:3: an absolute path the shell can read (PNG, JPEG or
    /// WebP), in the app's data folder or its own files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
}

/// One chapter of a title.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Chapter {
    /// Its name; empty: "Chapter 3".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Where it starts, in ms from the beginning.
    pub start_ms: u64,
}

/// Where playback the app started is, while it plays: sent when the title
/// has opened, when it starts or pauses, and every 10 s while it plays,
/// for an app whose server keeps the viewer's place itself.
/// `PlaybackEnded` follows when it stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_frames: Option<u64>,
    pub url: String,
    pub position_ms: u64,
    /// The title's length; 0 when unknown (a stream).
    pub duration_ms: u64,
    /// Not playing: just opened, or paused.
    pub paused: bool,
}

/// Where playback stopped, sent to the app that asked for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackResult {
    pub url: String,
    /// The last position reached, in ms.
    pub position_ms: u64,
    /// The title's length; 0 when unknown (a stream).
    pub duration_ms: u64,
    /// It played to the end.
    pub finished: bool,
    /// It couldn't be played: why, in words for the viewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A text field the system keyboard fills.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TextRequest {
    pub id: u32,
    /// "Wi-Fi password", "Name".
    pub title: String,
    /// Under the title: what it is for ("for Matte-Test").
    #[serde(default)]
    pub subtitle: String,
    /// What the field holds when it opens.
    #[serde(default)]
    pub initial: String,
    /// Typed text is hidden and never logged (a password).
    #[serde(default)]
    pub secret: bool,
    /// Fewer characters than this can't be submitted (a WPA password: 8).
    #[serde(default)]
    pub min_len: u32,
    /// The most characters it takes; 0: no limit.
    #[serde(default)]
    pub max_len: u32,
    /// The key that submits it ("Join", "Save"); "Done" when empty.
    #[serde(default)]
    pub done_label: String,
    /// Under the field while it is empty ("Empty: its own name again").
    #[serde(default)]
    pub empty_hint: String,
    /// The keys the on-screen keyboard offers.
    #[serde(default, skip_serializing_if = "TextLayout::is_text")]
    pub layout: TextLayout,
}

/// Which keys the system keyboard shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextLayout {
    /// Letters, digits and a space bar.
    #[default]
    Text,
    /// A server's address: `.`, `:`, `/` and `_` next to the letters in
    /// place of the space bar, so it is typed without leaving them.
    Address,
}

impl TextLayout {
    fn is_text(&self) -> bool {
        *self == TextLayout::Text
    }
}
