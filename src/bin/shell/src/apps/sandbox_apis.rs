//! `org.matte.player.v1`, `org.matte.content.v1` and `org.matte.notify.v1`
//! for sandboxed apps (decision 0040): what an app of the old protocol
//! asks with `Play`, `Publish`, `Unpublish` and `Notify`, checked and
//! turned into the same requests, so the rest of the shell doesn't know
//! the difference.
//!
//! Pictures are paths inside the app's container, under `/data` or
//! `/cache`. The shell runs as root: it never opens them by path later.
//! Each is copied when the call comes, opened beneath the app's own folder
//! with no symlink or `..` on the way (`openat2`), a regular file of 4 MiB
//! at most, into the shell's folder for the app (`<data>/app-pictures/
//! <id>/<sha256>`); the request names the copy. URLs given to the player
//! are http or https: a `file://` would have the player read the box's
//! files for the app.

use matte_api::rpc::Fault;
use matte_api::{content, music, nowplaying, player};
use matte_ipc::app::{
    Channel, ChannelKind, Chapter, ContentItem, FeaturedDetails, MusicCall, MusicCan, MusicChange,
    MusicItem, MusicLayout, MusicLook, MusicRepeat, MusicRequest, NowPlayingCommand,
    NowPlayingState, PlayAbout, PlayAudio, PlayRequest, PlaySubtitle, SkipRange, TrickplayImage,
};
use matte_ipc::MusicTags;
use std::collections::HashMap;
use std::ffi::CString;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};

/// The largest picture copied.
pub const MAX_PICTURE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TEXT: usize = 500;

/// Where the shell keeps the pictures it copied for app `id`.
pub fn pictures_dir(id: &str) -> PathBuf {
    matte_settings::data_dir().join("app-pictures").join(id)
}

/// Copies an app's pictures out of its folders, once per path per call.
pub struct Pictures {
    /// appd's folder for the app: `data` and `cache` are in it.
    app_dir: PathBuf,
    out: PathBuf,
    copied: HashMap<String, String>,
    max_files: usize,
}

impl Pictures {
    pub fn new(app_dir: &Path, out: &Path, max_files: usize) -> Self {
        Self {
            app_dir: app_dir.to_path_buf(),
            out: out.to_path_buf(),
            copied: HashMap::new(),
            max_files,
        }
    }

    /// The copy of the app's picture `path` (a path in its container).
    pub fn import(&mut self, path: &str) -> Result<String, String> {
        if let Some(p) = self.copied.get(path) {
            return Ok(p.clone());
        }
        if self.copied.len() >= self.max_files {
            return Err(format!("more than {} pictures", self.max_files));
        }
        let (folder, rel) = match path
            .strip_prefix("/data/")
            .map(|r| ("data", r))
            .or_else(|| path.strip_prefix("/cache/").map(|r| ("cache", r)))
        {
            Some((f, r)) if !r.is_empty() && r.len() <= 1024 && !r.contains('\0') => (f, r),
            _ => return Err("not a file under /data or /cache".into()),
        };
        let bytes = read_beneath(&self.app_dir.join(folder), rel)?;
        let name = {
            use sha2::Digest;
            hex(&sha2::Sha256::digest(&bytes))
        };
        std::fs::create_dir_all(&self.out).map_err(|e| e.to_string())?;
        let dest = self.out.join(&name);
        if !dest.exists() {
            let tmp = self.out.join(format!(".{name}.tmp"));
            std::fs::write(&tmp, &bytes)
                .and_then(|()| std::fs::rename(&tmp, &dest))
                .map_err(|e| e.to_string())?;
        }
        let dest = dest.to_string_lossy().into_owned();
        self.copied.insert(path.to_string(), dest.clone());
        Ok(dest)
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Read `rel` beneath `root`: no `..`, no symlink, no magic link on the
/// way, a regular file of [`MAX_PICTURE_BYTES`] at most.
fn read_beneath(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let root_c = CString::new(root.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    let dir = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if dir < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let dir = unsafe { OwnedFd::from_raw_fd(dir) };
    let rel_c = CString::new(rel).map_err(|e| e.to_string())?;
    // struct open_how { u64 flags, mode, resolve } (libc's is non-exhaustive).
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let how = OpenHow {
        // O_NONBLOCK: a FIFO the app made doesn't hold the shell up.
        flags: (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK) as u64,
        mode: 0,
        resolve: libc::RESOLVE_BENEATH
            | libc::RESOLVE_NO_SYMLINKS
            | libc::RESOLVE_NO_MAGICLINKS
            | libc::RESOLVE_NO_XDEV,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            rel_c.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd as i32) });
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > MAX_PICTURE_BYTES {
        return Err(format!("{} bytes: {MAX_PICTURE_BYTES} at most", meta.len()));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(MAX_PICTURE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PICTURE_BYTES {
        return Err("it grew past the limit".into());
    }
    Ok(bytes)
}

fn short(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn too_much(error: &str, what: &str, max: usize) -> Fault {
    Fault::new(error, serde_json::json!({ "what": what, "max": max }))
}

fn bad_picture(error: &str, path: &str, reason: String) -> Fault {
    Fault::new(
        error,
        serde_json::json!({ "path": short(path, 256), "reason": reason }),
    )
}

fn non_negative(n: i64) -> u64 {
    n.max(0) as u64
}

/// A header the player may send: a token, a cookie; never the ones that
/// change what is fetched or where (`Host`, `Range`, ...).
fn header_allowed(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && ![
            "host",
            "range",
            "content-length",
            "transfer-encoding",
            "connection",
        ]
        .contains(&name.to_ascii_lowercase().as_str())
}

/// An address the player may open: http or https, nothing on the box;
/// trimmed, else `error`.
fn web_url<'a>(url: &'a str, error: &str) -> Result<&'a str, Fault> {
    let url = url.trim();
    let scheme_ok = url.starts_with("https://") || url.starts_with("http://");
    if !scheme_ok || url.len() > 4096 || url.contains(char::is_control) || url.contains(' ') {
        return Err(Fault::new(
            error,
            serde_json::json!({ "reason": "an http or https URL" }),
        ));
    }
    Ok(url)
}

/// A language code as the player reads it ("en", "pt-BR"), or nothing.
fn language(l: Option<String>) -> Option<String> {
    l.filter(|l| {
        (1..=16).contains(&l.len())
            && l.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn web_headers(
    headers: Option<Vec<player::Header>>,
    bad_url: &str,
    too_many: &str,
) -> Result<Vec<(String, String)>, Fault> {
    let headers = headers.unwrap_or_default();
    if headers.len() > player::MAX_HEADERS {
        return Err(too_much(too_many, "headers", player::MAX_HEADERS));
    }
    headers
        .into_iter()
        .map(|h| {
            if !header_allowed(&h.name) || h.value.len() > 8192 || h.value.contains(['\r', '\n']) {
                return Err(Fault::new(
                    bad_url,
                    serde_json::json!({ "reason": format!("header {} isn't allowed", short(&h.name, 64)) }),
                ));
            }
            Ok((h.name, h.value))
        })
        .collect()
}

/// Names (artists, genres): at most 16, each short.
fn names(v: Option<Vec<String>>) -> Vec<String> {
    v.unwrap_or_default()
        .iter()
        .take(16)
        .map(|n| short(n, 128))
        .filter(|n| !n.is_empty())
        .collect()
}

fn text(s: Option<String>) -> String {
    short(&s.unwrap_or_default(), MAX_TEXT)
}

fn repeat(r: Option<nowplaying::Repeat>) -> MusicRepeat {
    match r.unwrap_or_default() {
        nowplaying::Repeat::Off => MusicRepeat::Off,
        nowplaying::Repeat::All => MusicRepeat::All,
        nowplaying::Repeat::One => MusicRepeat::One,
    }
}

/// How an app's music screen looks: a tint that isn't "#RRGGBB" is left
/// out.
fn look(l: Option<nowplaying::Look>) -> MusicLook {
    let l = l.unwrap_or_default();
    MusicLook {
        layout: match l.layout.unwrap_or_default() {
            nowplaying::Layout::Centered => MusicLayout::Centered,
            nowplaying::Layout::Side => MusicLayout::Side,
        },
        tint: l.tint.as_deref().and_then(rgb),
    }
}

/// "#RRGGBB", as its three bytes.
fn rgb(s: &str) -> Option<[u8; 3]> {
    let h = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

/// Lyrics a call gives, within the bound.
fn lyrics(l: Option<String>, error: &str, max: usize) -> Result<String, Fault> {
    let l = l.unwrap_or_default();
    if l.len() > max {
        return Err(too_much(error, "lyrics", max));
    }
    Ok(l)
}

/// The pieces of a music `Play` or `Add`, as the shell's.
fn music_items(
    items: Vec<music::Item>,
    headers: Option<Vec<music::Header>>,
    pics: &mut Pictures,
) -> Result<Vec<MusicItem>, Fault> {
    if items.len() > music::MAX_ITEMS {
        return Err(too_much(music::ERROR_TOO_MUCH, "items", music::MAX_ITEMS));
    }
    let headers = web_headers(headers, music::ERROR_BAD_URL, music::ERROR_TOO_MUCH)?;
    items
        .into_iter()
        .map(|i| {
            let url = web_url(&i.url, music::ERROR_BAD_URL)?.to_string();
            let cover = i
                .cover
                .map(|c| {
                    pics.import(&c)
                        .map_err(|reason| bad_picture(music::ERROR_BAD_PICTURE, &c, reason))
                })
                .transpose()?;
            Ok(MusicItem {
                url,
                headers: headers.clone(),
                tags: MusicTags {
                    title: text(i.title),
                    artists: names(i.artists),
                    album: text(i.album),
                    album_artist: text(i.album_artist),
                    track: i
                        .track
                        .and_then(|t| u32::try_from(t).ok())
                        .filter(|t| *t > 0),
                    date: short(&i.date.unwrap_or_default(), 32),
                    genres: names(i.genres),
                    lyrics: lyrics(i.lyrics, music::ERROR_TOO_MUCH, music::MAX_LYRICS)?,
                    ..Default::default()
                },
                cover,
                duration_ms: non_negative(i.duration_ms.unwrap_or(0)),
                id: short(&i.id.unwrap_or_default(), MAX_TEXT),
                explicit: i.explicit.unwrap_or(false),
                liked: i.liked,
                section: text(i.section),
            })
        })
        .collect()
}

/// A music `Play` call, as the shell's request.
pub fn music_request(p: music::Play, pics: &mut Pictures) -> Result<MusicRequest, Fault> {
    Ok(MusicRequest {
        items: music_items(p.items, p.headers, pics)?,
        start: non_negative(p.start.unwrap_or(0)) as usize,
        start_ms: non_negative(p.start_ms.unwrap_or(0)),
        shuffle: p.shuffle.unwrap_or(false),
        repeat: repeat(p.repeat),
        from: text(p.from),
        look: look(p.look),
    })
}

/// A music `Control` call, as the viewer's command.
pub fn music_control(c: music::Control) -> NowPlayingCommand {
    use music::ControlKind as K;
    let n = |v: Option<i64>| non_negative(v.unwrap_or(0));
    match c.kind {
        K::Play => NowPlayingCommand::Play,
        K::Pause => NowPlayingCommand::Pause,
        K::Next => NowPlayingCommand::Next,
        K::Previous => NowPlayingCommand::Previous,
        K::Seek => NowPlayingCommand::Seek {
            position_ms: n(c.position_ms),
        },
        K::Jump => NowPlayingCommand::Jump {
            index: n(c.index) as usize,
        },
        K::Shuffle => NowPlayingCommand::Shuffle {
            on: c.on.unwrap_or(true),
        },
        K::Repeat => NowPlayingCommand::Repeat {
            mode: repeat(c.mode),
        },
        K::Stop => NowPlayingCommand::Stop,
    }
}

/// A music `Add` call, as the shell's.
pub fn music_add(p: music::Add, pics: &mut Pictures) -> Result<MusicCall, Fault> {
    Ok(MusicCall::Add {
        items: music_items(p.items, p.headers, pics)?,
        next: p.next.unwrap_or(false),
    })
}

/// A music `Change` call, as the shell's.
pub fn music_change(p: music::Change, pics: &mut Pictures) -> Result<MusicCall, Fault> {
    let cover = p
        .cover
        .map(|c| {
            pics.import(&c)
                .map_err(|reason| bad_picture(music::ERROR_BAD_PICTURE, &c, reason))
        })
        .transpose()?;
    Ok(MusicCall::Change(MusicChange {
        index: non_negative(p.index) as usize,
        lyrics: p
            .lyrics
            .map(|l| lyrics(Some(l), music::ERROR_TOO_MUCH, music::MAX_LYRICS))
            .transpose()?,
        cover,
        liked: p.liked,
    }))
}

/// A now-playing `Set` call (decision 0062), as the shell's request. Only
/// the piece on has its cover copied: the queue's list shows none.
pub fn now_playing_request(
    p: nowplaying::Set,
    pics: &mut Pictures,
) -> Result<NowPlayingState, Fault> {
    let queue = p.queue.unwrap_or_default();
    if queue.len() > nowplaying::MAX_QUEUE {
        return Err(too_much(
            nowplaying::ERROR_TOO_MUCH,
            "queue",
            nowplaying::MAX_QUEUE,
        ));
    }
    let item = |i: nowplaying::Item| -> Result<MusicItem, Fault> {
        let lyrics = lyrics(i.lyrics, nowplaying::ERROR_TOO_MUCH, nowplaying::MAX_LYRICS)?;
        Ok(MusicItem {
            tags: MusicTags {
                title: text(i.title),
                artists: names(i.artists),
                album: text(i.album),
                album_artist: text(i.album_artist),
                track: i
                    .track
                    .and_then(|t| u32::try_from(t).ok())
                    .filter(|t| *t > 0),
                date: short(&i.date.unwrap_or_default(), 32),
                genres: names(i.genres),
                lyrics,
                ..Default::default()
            },
            cover: i.cover,
            duration_ms: non_negative(i.duration_ms.unwrap_or(0)),
            id: short(&i.id.unwrap_or_default(), MAX_TEXT),
            explicit: i.explicit.unwrap_or(false),
            liked: i.liked,
            section: text(i.section),
            ..Default::default()
        })
    };
    let mut on = item(p.item)?;
    on.cover = on
        .cover
        .map(|c| {
            pics.import(&c)
                .map_err(|reason| bad_picture(nowplaying::ERROR_BAD_PICTURE, &c, reason))
        })
        .transpose()?;
    let queue = queue
        .into_iter()
        .map(|i| {
            item(i).map(|mut i| {
                i.cover = None;
                // Lyrics come with the piece when it is on.
                i.tags.lyrics = String::new();
                i
            })
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    let c = p.can;
    Ok(NowPlayingState {
        item: on,
        index: non_negative(p.index.unwrap_or(0)) as usize,
        queue,
        position_ms: non_negative(p.position_ms.unwrap_or(0)),
        paused: p.paused,
        shuffle: p.shuffle.unwrap_or(false),
        repeat: repeat(p.repeat),
        can: MusicCan {
            previous: c.previous,
            next: c.next,
            seek: c.seek,
            shuffle: c.shuffle,
            repeat: c.repeat,
            jump: c.jump,
        },
        from: text(p.from),
        note: text(p.note),
        buffering: p.buffering.unwrap_or(false),
        look: look(p.look),
    })
}

/// A `Play` call, as the shell's player request.
pub fn play_request(p: player::Play, pics: &mut Pictures) -> Result<PlayRequest, Fault> {
    let url = web_url(&p.url, player::ERROR_BAD_URL)?;
    let headers = web_headers(p.headers, player::ERROR_BAD_URL, player::ERROR_TOO_MUCH)?;
    let audio = p.audio.unwrap_or_default();
    if audio.len() > player::MAX_AUDIO {
        return Err(too_much(player::ERROR_TOO_MUCH, "audio", player::MAX_AUDIO));
    }
    let subtitles = p.subtitles.unwrap_or_default();
    if subtitles.len() > player::MAX_SUBTITLES {
        return Err(too_much(
            player::ERROR_TOO_MUCH,
            "subtitles",
            player::MAX_SUBTITLES,
        ));
    }
    let skip = p.skip.unwrap_or_default();
    if skip.len() > player::MAX_SKIP {
        return Err(too_much(player::ERROR_TOO_MUCH, "skip", player::MAX_SKIP));
    }
    let audio = audio
        .into_iter()
        .map(|a| {
            Ok(PlayAudio {
                url: web_url(&a.url, player::ERROR_BAD_URL)?.to_string(),
                language: language(a.language),
                name: short(&a.name.unwrap_or_default(), 100),
                default: a.default.unwrap_or(false),
            })
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    let subtitles = subtitles
        .into_iter()
        .map(|t| {
            Ok(PlaySubtitle {
                url: web_url(&t.url, player::ERROR_BAD_URL)?.to_string(),
                language: language(t.language),
                name: short(&t.name.unwrap_or_default(), 100),
                default: t.default.unwrap_or(false),
                forced: t.forced.unwrap_or(false),
            })
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    // A range that ends where it starts, or before, passes over nothing.
    let skip = skip
        .into_iter()
        .filter(|r| r.end_ms > r.start_ms)
        .map(|r| SkipRange {
            start_ms: non_negative(r.start_ms),
            end_ms: non_negative(r.end_ms),
            label: short(&r.label.unwrap_or_default(), 64),
        })
        .collect();
    let chapters = p.chapters.unwrap_or_default();
    if chapters.len() > player::MAX_CHAPTERS {
        return Err(too_much(
            player::ERROR_TOO_MUCH,
            "chapters",
            player::MAX_CHAPTERS,
        ));
    }
    let trickplay = p.trickplay.unwrap_or_default();
    if trickplay.len() > player::MAX_TRICKPLAY {
        return Err(too_much(
            player::ERROR_TOO_MUCH,
            "trickplay",
            player::MAX_TRICKPLAY,
        ));
    }
    let picture = |pics: &mut Pictures, path: &str| {
        pics.import(path)
            .map_err(|reason| bad_picture(player::ERROR_BAD_PICTURE, path, reason))
    };
    let about = match p.about {
        None => None,
        Some(a) => Some(PlayAbout {
            title: short(&a.title.unwrap_or_default(), MAX_TEXT),
            year: a.year.and_then(|y| u32::try_from(y).ok()),
            runtime_min: a.runtime_min.and_then(|y| u32::try_from(y).ok()),
            score: a
                .score
                .filter(|s| s.is_finite())
                .map(|s| s.clamp(0.0, 10.0) as f32),
            rating: a.rating.map(|r| short(&r, 16)),
            genres: a
                .genres
                .unwrap_or_default()
                .iter()
                .take(16)
                .map(|g| short(g, 64))
                .collect(),
            overview: short(&a.overview.unwrap_or_default(), 4000),
            credits: a
                .credits
                .unwrap_or_default()
                .iter()
                .take(64)
                .map(|c| (short(&c.role, 64), short(&c.name, 128)))
                .collect(),
            poster: match a.poster {
                Some(p) => Some(picture(pics, &p)?),
                None => None,
            },
        }),
    };
    let mut tp = Vec::with_capacity(trickplay.len());
    for t in trickplay {
        let crop = match t.crop.as_deref() {
            None => None,
            Some([x, y, w, h]) if [*x, *y, *w, *h].iter().all(|v| (0..=1 << 16).contains(v)) => {
                Some([*x as u32, *y as u32, *w as u32, *h as u32])
            }
            Some(_) => {
                return Err(bad_picture(
                    player::ERROR_BAD_PICTURE,
                    &t.picture,
                    "crop is [x, y, width, height]".into(),
                ))
            }
        };
        tp.push(TrickplayImage {
            start_ms: non_negative(t.start_ms),
            path: picture(pics, &t.picture)?,
            crop,
        });
    }
    Ok(PlayRequest {
        url: url.to_string(),
        title: short(&p.title, MAX_TEXT),
        subtitle: short(&p.subtitle.unwrap_or_default(), MAX_TEXT),
        start_ms: non_negative(p.start_ms.unwrap_or(0)),
        headers,
        about,
        chapters: chapters
            .into_iter()
            .map(|c| Chapter {
                title: short(&c.title.unwrap_or_default(), 200),
                start_ms: non_negative(c.start_ms),
            })
            .collect(),
        trickplay: tp,
        audio,
        subtitles,
        skip,
    })
}

/// A `Publish` call, as the shell's channel (its own checks follow, in
/// `apps::content`).
pub fn channel(p: content::Publish, pics: &mut Pictures) -> Result<Channel, Fault> {
    let refused = |reason: String| {
        Fault::new(
            content::ERROR_REFUSED,
            serde_json::json!({ "reason": reason }),
        )
    };
    if p.items.len() > super::content::MAX_ITEMS {
        return Err(refused(format!(
            "{} items: at most {}",
            p.items.len(),
            super::content::MAX_ITEMS
        )));
    }
    let picture = |pics: &mut Pictures, path: &str| {
        pics.import(path)
            .map_err(|reason| bad_picture(content::ERROR_BAD_PICTURE, path, reason))
    };
    let mut items = Vec::with_capacity(p.items.len());
    for i in p.items {
        if i.uri.contains(char::is_control) || i.uri.len() > 4096 {
            return Err(refused(format!("item {}: a bad URI", short(&i.id, 64))));
        }
        let featured = match i.featured {
            None => None,
            Some(f) => Some(FeaturedDetails {
                kind: match f.kind {
                    content::FeaturedKind::Movie => "movie".into(),
                    content::FeaturedKind::Series => "series".into(),
                },
                year: u32::try_from(f.year).unwrap_or(0),
                genres: f
                    .genres
                    .unwrap_or_default()
                    .iter()
                    .take(16)
                    .map(|g| short(g, 64))
                    .collect(),
                runtime_min: f.runtime_min.and_then(|v| u32::try_from(v).ok()),
                seasons: f.seasons.and_then(|v| u32::try_from(v).ok()),
                rating: f.rating.map(|r| short(&r, 16)),
                overview: short(&f.overview, 4000),
                backdrop: picture(pics, &f.backdrop)?,
                logo: match f.logo {
                    Some(l) => Some(picture(pics, &l)?),
                    None => None,
                },
            }),
        };
        items.push(ContentItem {
            id: i.id,
            title: i.title,
            subtitle: i.subtitle.unwrap_or_default(),
            uri: i.uri,
            image: match i.picture {
                Some(p) => Some(picture(pics, &p)?),
                None => None,
            },
            progress: i
                .progress
                .filter(|p| p.is_finite())
                .map(|p| p.clamp(0.0, 1.0) as f32),
            featured,
        });
    }
    Ok(Channel {
        id: p.id,
        kind: match p.kind {
            content::Kind::Featured => ChannelKind::Featured,
            content::Kind::ContinueWatching => ChannelKind::ContinueWatching,
            content::Kind::UpNext => ChannelKind::UpNext,
            content::Kind::Trending => ChannelKind::Trending,
            content::Kind::Other => ChannelKind::Other,
        },
        title: p.title.unwrap_or_default(),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("matte-shell-pics-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let app = base.join("app");
        for d in ["data/posters", "cache"] {
            std::fs::create_dir_all(app.join(d)).unwrap();
        }
        std::fs::write(app.join("data/posters/a.jpg"), b"jpeg").unwrap();
        std::fs::write(app.join("cache/t.jpg"), b"sheet").unwrap();
        std::fs::write(base.join("secret"), b"root only").unwrap();
        std::os::unix::fs::symlink(base.join("secret"), app.join("data/link.jpg")).unwrap();
        std::os::unix::fs::symlink("../..", app.join("data/up")).unwrap();
        std::fs::write(
            app.join("data/big"),
            vec![0u8; MAX_PICTURE_BYTES as usize + 1],
        )
        .unwrap();
        (app, base.join("out"))
    }

    #[test]
    fn pictures_are_copied_from_the_apps_folders_only() {
        let (app, out) = setup("copy");
        let mut p = Pictures::new(&app, &out, 3);
        let a = p.import("/data/posters/a.jpg").unwrap();
        assert!(a.starts_with(out.to_str().unwrap()));
        assert_eq!(std::fs::read(&a).unwrap(), b"jpeg");
        // The copy stays as it was when the app changes its file.
        std::fs::write(app.join("data/posters/a.jpg"), b"changed").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"jpeg");
        assert_eq!(p.import("/data/posters/a.jpg").unwrap(), a, "once per call");
        assert!(p.import("/cache/t.jpg").is_ok());
        for bad in [
            "/data/link.jpg",
            "/data/up/secret",
            "/data/../secret",
            "/etc/passwd",
            "data/posters/a.jpg",
            "/data/",
            "/data/posters",
            "/data/big",
            "/data/missing.jpg",
        ] {
            assert!(p.import(bad).is_err(), "{bad}");
        }
        let mut few = Pictures::new(&app, &out, 1);
        few.import("/data/posters/a.jpg").unwrap();
        assert!(few
            .import("/cache/t.jpg")
            .unwrap_err()
            .contains("more than 1"));
    }

    #[test]
    fn play_takes_http_urls_and_copies_its_pictures() {
        let (app, out) = setup("play");
        let mut pics = Pictures::new(&app, &out, 8);
        let mut p = player::Play {
            url: "https://jf.example/v/1".into(),
            title: "Film".into(),
            headers: Some(vec![player::Header {
                name: "X-Emby-Token".into(),
                value: "secret".into(),
            }]),
            about: Some(player::About {
                poster: Some("/data/posters/a.jpg".into()),
                ..Default::default()
            }),
            trickplay: Some(vec![player::Trickplay {
                start_ms: 0,
                picture: "/cache/t.jpg".into(),
                crop: Some(vec![0, 0, 320, 180]),
            }]),
            ..Default::default()
        };
        let r = play_request(p.clone(), &mut pics).unwrap();
        assert_eq!(r.headers, vec![("X-Emby-Token".into(), "secret".into())]);
        assert!(r
            .about
            .unwrap()
            .poster
            .unwrap()
            .starts_with(out.to_str().unwrap()));
        assert_eq!(r.trickplay[0].crop, Some([0, 0, 320, 180]));
        for url in [
            "file:///etc/shadow",
            "dvd:///dev/sr0",
            "/data/x.mkv",
            "https://a b",
        ] {
            p.url = url.into();
            let e = play_request(p.clone(), &mut pics).unwrap_err();
            assert_eq!(e.error, player::ERROR_BAD_URL, "{url}");
        }
        p.url = "http://x".into();
        p.headers = Some(vec![player::Header {
            name: "Host".into(),
            value: "elsewhere".into(),
        }]);
        assert!(play_request(p.clone(), &mut pics).is_err());
        p.headers = None;
        p.about = Some(player::About {
            poster: Some("/data/link.jpg".into()),
            ..Default::default()
        });
        assert_eq!(
            play_request(p, &mut pics).unwrap_err().error,
            player::ERROR_BAD_PICTURE
        );
    }

    #[test]
    fn play_takes_separate_sound_subtitles_and_skips() {
        let (app, out) = setup("sources");
        let mut pics = Pictures::new(&app, &out, 8);
        let mut p = player::Play {
            url: "https://v.example/video".into(),
            title: "Talk".into(),
            audio: Some(vec![
                player::Audio {
                    url: " https://v.example/en ".into(),
                    language: Some("en".into()),
                    name: Some("English".into()),
                    default: None,
                },
                player::Audio {
                    url: "https://v.example/fr".into(),
                    language: Some("fr; rm -rf".into()),
                    name: None,
                    default: Some(true),
                },
            ]),
            subtitles: Some(vec![player::Subtitle {
                url: "https://v.example/en.vtt".into(),
                language: Some("en".into()),
                ..Default::default()
            }]),
            skip: Some(vec![
                player::Skip {
                    start_ms: 1000,
                    end_ms: 5000,
                    label: Some("Sponsor skipped".into()),
                },
                player::Skip {
                    start_ms: 9000,
                    end_ms: 9000,
                    label: None,
                },
            ]),
            ..Default::default()
        };
        let r = play_request(p.clone(), &mut pics).unwrap();
        assert_eq!(r.audio.len(), 2);
        assert_eq!(r.audio[0].url, "https://v.example/en");
        assert!(!r.audio[0].default && r.audio[1].default);
        // A language that isn't a code is dropped, not passed on.
        assert_eq!(r.audio[1].language, None);
        assert_eq!(r.subtitles[0].language.as_deref(), Some("en"));
        assert_eq!(
            r.skip,
            vec![SkipRange {
                start_ms: 1000,
                end_ms: 5000,
                label: "Sponsor skipped".into()
            }]
        );
        p.audio = Some(vec![player::Audio {
            url: "file:///etc/shadow".into(),
            ..Default::default()
        }]);
        assert_eq!(
            play_request(p.clone(), &mut pics).unwrap_err().error,
            player::ERROR_BAD_URL
        );
        p.audio = None;
        p.skip = Some(vec![player::Skip::default(); player::MAX_SKIP + 1]);
        assert_eq!(
            play_request(p, &mut pics).unwrap_err().error,
            player::ERROR_TOO_MUCH
        );
    }

    #[test]
    fn music_is_http_only_bounded_and_copies_its_covers() {
        let (app, out) = setup("music");
        let mut pics = Pictures::new(&app, &out, 8);
        let item = |url: &str| music::Item {
            url: url.into(),
            title: Some("One\n".into()),
            artists: Some(vec!["A".into(), "".into()]),
            cover: Some("/data/posters/a.jpg".into()),
            ..Default::default()
        };
        let play = |items| music::Play {
            items,
            start: Some(-3),
            headers: Some(vec![music::Header {
                name: "X-Token".into(),
                value: "secret".into(),
            }]),
            ..Default::default()
        };
        let r = music_request(
            play(vec![item("https://h/1"), item("http://h/2")]),
            &mut pics,
        )
        .unwrap();
        assert_eq!((r.items.len(), r.start), (2, 0));
        let i = &r.items[1];
        assert_eq!((i.tags.title.as_str(), i.tags.artists.len()), ("One", 1));
        assert_eq!(i.headers, [("X-Token".to_string(), "secret".to_string())]);
        assert!(i.cover.as_ref().unwrap().starts_with(out.to_str().unwrap()));
        for url in [
            "file:///etc/shadow",
            "cdda:///dev/sr0?track=1",
            "/data/a.mp3",
        ] {
            // Wherever it is in the list.
            let e =
                music_request(play(vec![item("https://h/1"), item(url)]), &mut pics).unwrap_err();
            assert_eq!(e.error, music::ERROR_BAD_URL, "{url}");
        }
        let many = vec![item("https://h/1"); music::MAX_ITEMS + 1];
        let e = music_request(play(many), &mut pics).unwrap_err();
        assert_eq!(e.error, music::ERROR_TOO_MUCH);
        let mut linked = item("https://h/1");
        linked.cover = Some("/data/link.jpg".into());
        let e = music_request(play(vec![linked]), &mut pics).unwrap_err();
        assert_eq!(e.error, music::ERROR_BAD_PICTURE);

        // Level 2: ids, hearts, lyrics, how it starts, more and changes.
        let mut full = item("https://h/3");
        full.id = Some("3".into());
        full.explicit = Some(true);
        full.liked = Some(false);
        full.section = Some("Next from Road Trip".into());
        full.lyrics = Some("[00:01.00] la".into());
        let mut p = play(vec![full.clone()]);
        p.shuffle = Some(true);
        p.repeat = Some(music::Repeat::One);
        p.from = Some("Road Trip".into());
        p.look = Some(music::Look {
            layout: Some(music::Layout::Side),
            tint: Some("#1db954".into()),
        });
        let r = music_request(p, &mut pics).unwrap();
        assert!(r.shuffle && r.repeat == MusicRepeat::One && r.from == "Road Trip");
        assert_eq!(
            r.look,
            MusicLook {
                layout: MusicLayout::Side,
                tint: Some([0x1D, 0xB9, 0x54]),
            }
        );
        for bad in ["1DB954", "#1DB95", "#1DB9545", "#GGGGGG", "#ÿÿÿ"] {
            assert_eq!(rgb(bad), None, "{bad}");
        }
        let i = &r.items[0];
        assert_eq!(
            (i.id.as_str(), i.explicit, i.liked),
            ("3", true, Some(false))
        );
        assert_eq!(i.section, "Next from Road Trip");
        assert_eq!(i.tags.lyrics, "[00:01.00] la");
        full.lyrics = Some("x".repeat(music::MAX_LYRICS + 1));
        let e = music_request(play(vec![full]), &mut pics).unwrap_err();
        assert_eq!(e.error, music::ERROR_TOO_MUCH);
        let add = |n| music::Add {
            items: vec![item("https://h/4"); n],
            next: Some(true),
            headers: None,
        };
        assert!(matches!(
            music_add(add(2), &mut pics).unwrap(),
            MusicCall::Add { ref items, next: true } if items.len() == 2
        ));
        let e = music_add(add(music::MAX_ITEMS + 1), &mut pics).unwrap_err();
        assert_eq!(e.error, music::ERROR_TOO_MUCH);
        let change = music::Change {
            index: 5,
            cover: Some("/data/posters/a.jpg".into()),
            liked: Some(true),
            ..Default::default()
        };
        let MusicCall::Change(c) = music_change(change, &mut pics).unwrap() else {
            panic!("not a change");
        };
        assert_eq!((c.index, c.liked, c.lyrics), (5, Some(true), None));
        assert!(c.cover.unwrap().starts_with(out.to_str().unwrap()));
        let jump = music::Control {
            kind: music::ControlKind::Jump,
            position_ms: None,
            index: Some(-1),
            on: None,
            mode: None,
        };
        assert_eq!(music_control(jump), NowPlayingCommand::Jump { index: 0 });
    }

    #[test]
    fn now_playing_copies_the_cover_on_and_is_bounded() {
        let (app, out) = setup("nowplaying");
        let mut pics = Pictures::new(&app, &out, nowplaying::MAX_PICTURE_FILES);
        let item = |title: &str| nowplaying::Item {
            title: Some(title.into()),
            artists: Some(vec!["A".into(), String::new()]),
            cover: Some("/data/posters/a.jpg".into()),
            duration_ms: Some(-4),
            lyrics: Some("[00:01.00] la".into()),
            ..Default::default()
        };
        let set = |queue: Vec<nowplaying::Item>| nowplaying::Set {
            item: item("On"),
            queue: Some(queue),
            index: Some(1),
            position_ms: Some(12_000),
            paused: true,
            repeat: Some(nowplaying::Repeat::One),
            can: nowplaying::Can {
                next: true,
                seek: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let s = now_playing_request(set(vec![item("Before"), item("On")]), &mut pics).unwrap();
        assert_eq!(s.item.tags.title, "On");
        assert_eq!(s.item.tags.artists, ["A"]);
        assert_eq!(s.item.duration_ms, 0);
        assert_eq!(s.item.tags.lyrics, "[00:01.00] la");
        let copy = s.item.cover.unwrap();
        assert!(copy.starts_with(out.to_str().unwrap()), "{copy}");
        // The queue's list shows names only.
        assert!(s
            .queue
            .iter()
            .all(|i| i.cover.is_none() && i.tags.lyrics.is_empty()));
        assert_eq!((s.index, s.position_ms, s.paused), (1, 12_000, true));
        assert_eq!(s.repeat, MusicRepeat::One);
        assert!(s.can.next && s.can.seek && !s.can.previous);

        let many = vec![nowplaying::Item::default(); nowplaying::MAX_QUEUE + 1];
        let e = now_playing_request(set(many), &mut pics).unwrap_err();
        assert_eq!(e.error, nowplaying::ERROR_TOO_MUCH);
        let mut long = set(vec![]);
        long.item.lyrics = Some("a".repeat(nowplaying::MAX_LYRICS + 1));
        let e = now_playing_request(long, &mut pics).unwrap_err();
        assert_eq!(e.error, nowplaying::ERROR_TOO_MUCH);
        let mut linked = set(vec![]);
        linked.item.cover = Some("/data/link.jpg".into());
        let e = now_playing_request(linked, &mut pics).unwrap_err();
        assert_eq!(e.error, nowplaying::ERROR_BAD_PICTURE);
    }

    #[test]
    fn a_channel_names_copies() {
        let (app, out) = setup("channel");
        let mut pics = Pictures::new(&app, &out, 8);
        let c = channel(
            content::Publish {
                id: "next".into(),
                kind: content::Kind::UpNext,
                title: Some("Next up".into()),
                items: vec![content::Item {
                    id: "1".into(),
                    title: "Ep".into(),
                    subtitle: None,
                    uri: "jellyfin://item/1".into(),
                    picture: Some("/data/posters/a.jpg".into()),
                    progress: Some(7.0),
                    featured: None,
                }],
            },
            &mut pics,
        )
        .unwrap();
        assert_eq!(c.kind, ChannelKind::UpNext);
        assert_eq!(c.items[0].progress, Some(1.0));
        assert!(c.items[0]
            .image
            .as_deref()
            .unwrap()
            .starts_with(out.to_str().unwrap()));
    }
}
