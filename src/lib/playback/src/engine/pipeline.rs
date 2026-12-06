//! What the decode loop reads from: one container (`PlayerInput::Container`)
//! or several sources put together by the consumer
//! (`PlayerInput::Custom`), on one timeline.
//!
//! A `Pipeline` has the methods of a `tvos_av::Media` that the decode loop
//! uses, so the loop doesn't know which it has. A container is one `Media`
//! and everything goes to it. A custom input is up to two: the video source
//! (which also draws the subtitles) and the source of the audio track in
//! use; the other audio sources are only opened to be listed, and again
//! when they are chosen. The sources are read in turn, whichever is behind,
//! and their times are shifted by the consumer's offsets.

use super::*;
use tvos_av::{Info, OpenOptions, SubtitleOptions, Track as AvTrack};

/// One source being read.
struct Part {
    media: Media,
    /// Added to its times (µs).
    offset_us: i64,
    /// Nothing more to read.
    done: bool,
    /// Time of the last frame it gave (µs), to read the one behind next.
    last_us: i64,
}

impl Part {
    fn new(media: Media, offset_us: i64) -> Self {
        Self {
            media,
            offset_us,
            done: false,
            last_us: 0,
        }
    }
}

/// A subtitle of the consumer's, read into the video source.
struct SubEntry {
    spec: SubtitleSpec,
    /// The id the video source gave it.
    id: usize,
}

/// What the consumer said, and what is known of it.
struct Custom {
    input: CustomInput,
    closed: Cancel,
    /// Each audio source as a track (what was probed, with what the
    /// consumer said on top).
    audio: Vec<AvTrack>,
    audio_sel: Option<usize>,
    subs: Vec<SubEntry>,
    /// The subtitle list as last told: (id, default).
    told: Vec<(usize, bool)>,
}

pub(super) struct Pipeline {
    parts: Vec<Part>,
    video: Option<usize>,
    audio: Option<usize>,
    custom: Option<Custom>,
    /// The subtitle list changed since `take_subtitles` was last called.
    subtitles_changed: bool,
}

/// A source opened as the consumer says. `video` and `audio`: use that
/// stream of it.
fn open_part(
    spec: &SourceSpec,
    closed: &Cancel,
    video: bool,
    audio: bool,
) -> Result<Media, String> {
    let o = OpenOptions {
        hwaccel: video,
        format: spec.format.clone(),
        frame_rate: spec.frame_rate,
        video,
        audio,
    };
    if is_remote(&spec.uri) {
        let stream = Stream::open(&spec.uri, spec.headers.clone(), closed.clone())?;
        Media::open_source_with(
            Box::new(Remote {
                stream,
                error: None,
            }),
            &o,
        )
    } else {
        Media::open_with(spec.uri.strip_prefix("file://").unwrap_or(&spec.uri), &o)
    }
}

fn offset_us(spec: &SourceSpec) -> i64 {
    spec.offset_ms * 1000
}

/// What identifies a subtitle that `SetSubtitles` keeps or replaces: all
/// that was read into the video source for it.
fn same_subtitle(a: &SubtitleSpec, b: &SubtitleSpec) -> bool {
    (
        &a.source.uri,
        &a.source.format,
        a.source.offset_ms,
        &a.language,
        &a.title,
        a.forced,
        a.hearing_impaired,
    ) == (
        &b.source.uri,
        &b.source.format,
        b.source.offset_ms,
        &b.language,
        &b.title,
        b.forced,
        b.hearing_impaired,
    )
}

impl Pipeline {
    pub(super) fn container(media: Media) -> Self {
        let i = media.info();
        Self {
            parts: vec![Part::new(media, 0)],
            video: i.video.map(|_| 0),
            audio: Some(0),
            custom: None,
            subtitles_changed: false,
        }
    }

    /// Open what the consumer describes: the video, the first audio track
    /// (the default one), and the subtitles. `closed`: the title was closed
    /// meanwhile, give up.
    pub(super) fn custom(input: CustomInput, closed: Cancel) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut video = None;
        if let Some(v) = &input.video {
            let media = open_part(v, &closed, true, false)?;
            if media.info().video.is_none() {
                return Err(format!("no video in {}", v.uri));
            }
            video = Some(parts.len());
            parts.push(Part::new(media, offset_us(v)));
        }
        // Every audio source is opened once, to be listed with its codec and
        // channels; the one that plays first stays open.
        let first = input
            .audio
            .iter()
            .position(|a| a.default)
            .or((!input.audio.is_empty()).then_some(0));
        let mut audio = None;
        let mut tracks = Vec::new();
        for (n, spec) in input.audio.iter().enumerate() {
            let media = match open_part(&spec.source, &closed, false, true) {
                Ok(m) => Some(m),
                // The one that plays first must work; the others are listed
                // and fail when they are chosen.
                Err(e) if Some(n) == first => return Err(e),
                Err(e) => {
                    log::warn!("tracks: audio {}: {e}", spec.source.uri);
                    None
                }
            };
            tracks.push(audio_track(n, spec, media.as_ref().map(|m| m.info())));
            if Some(n) == first {
                audio = media.map(|m| {
                    parts.push(Part::new(m, offset_us(&spec.source)));
                    parts.len() - 1
                });
            }
        }
        if video.is_none() && audio.is_none() {
            return Err("nothing to play: no video and no audio".into());
        }
        let custom = Custom {
            input: input.clone(),
            closed,
            audio: tracks,
            audio_sel: first,
            subs: Vec::new(),
            told: Vec::new(),
        };
        let mut p = Self {
            parts,
            video,
            audio,
            custom: Some(custom),
            subtitles_changed: false,
        };
        p.set_subtitles(&input.subtitles);
        p.subtitles_changed = false;
        Ok(p)
    }

    // ------------------------------------------------------------ tracks --

    /// The audio tracks, and the subtitles on offer: the video source's own
    /// and the consumer's that go with the audio in use.
    pub(super) fn tracks(&self) -> Vec<AvTrack> {
        let Some(c) = &self.custom else {
            return self.parts[0].media.tracks();
        };
        let mut out = c.audio.clone();
        let Some(v) = self.video else { return out };
        let all = self.parts[v].media.tracks();
        out.extend(all.iter().filter(|t| !t.audio && !t.external).cloned());
        for e in c.subs.iter().filter(|e| self.fits(&e.spec)) {
            if let Some(t) = all.iter().find(|t| t.id == e.id) {
                out.push(AvTrack {
                    default: e.spec.default,
                    ..t.clone()
                });
            }
        }
        out
    }

    /// The subtitle `spec` is listed with the audio in use.
    fn fits(&self, spec: &SubtitleSpec) -> bool {
        let Some(c) = &self.custom else { return true };
        spec.audio.is_empty() || c.audio_sel.is_some_and(|a| spec.audio.contains(&a))
    }

    /// The subtitle track the consumer marked `default` and that is on
    /// offer: it starts shown.
    pub(super) fn default_subtitle(&self) -> Option<usize> {
        let c = self.custom.as_ref()?;
        c.subs
            .iter()
            .find(|e| e.spec.default && self.fits(&e.spec))
            .map(|e| e.id)
    }

    pub(super) fn selected(&self) -> (Option<usize>, Option<usize>) {
        match &self.custom {
            None => self.parts[0].media.selected(),
            Some(c) => (
                c.audio_sel,
                self.video.and_then(|v| self.parts[v].media.selected().1),
            ),
        }
    }

    pub(super) fn select_audio(&mut self, id: usize) -> Result<(), String> {
        let Some(c) = &self.custom else {
            return self.parts[0].media.select_audio(id);
        };
        let spec = c
            .input
            .audio
            .get(id)
            .ok_or_else(|| format!("no audio track {id}"))?;
        if c.audio_sel == Some(id) {
            return Ok(());
        }
        let media = open_part(&spec.source, &c.closed, false, true)?;
        let part = Part::new(media, offset_us(&spec.source));
        match self.audio {
            Some(a) => self.parts[a] = part,
            None => {
                self.parts.push(part);
                self.audio = Some(self.parts.len() - 1);
            }
        }
        self.custom.as_mut().unwrap().audio_sel = Some(id);
        // Its subtitles come with it.
        self.reconcile_subtitles();
        Ok(())
    }

    pub(super) fn select_subtitle(&mut self, id: Option<usize>) -> Result<(), String> {
        match self.video {
            Some(v) => self.parts[v].media.select_subtitle(id),
            None if id.is_none() => Ok(()),
            None => Err("no video to draw subtitles on".into()),
        }
    }

    /// The subtitle tracks are now `list` (a custom input): those no longer
    /// in it are taken away, the new ones are read, the others stay.
    pub(super) fn set_subtitles(&mut self, list: &[SubtitleSpec]) {
        let (Some(v), Some(c)) = (self.video, self.custom.as_mut()) else {
            if !list.is_empty() {
                log::warn!("subtitles: nothing to draw them on, or not a custom input");
            }
            return;
        };
        c.input.subtitles = list.to_vec();
        let media = &mut self.parts[v].media;
        // Gone: not in the new list as they were read.
        c.subs.retain(|old| {
            let kept = list.iter().any(|s| same_subtitle(s, &old.spec));
            if !kept {
                if let Err(e) = media.remove_subtitle(old.id) {
                    log::warn!("subtitles: can't remove {}: {e}", old.spec.source.uri);
                }
            }
            kept
        });
        // The others follow what is said now (which audio, shown at start),
        // in the new order; new ones are read.
        let mut now: Vec<SubEntry> = Vec::new();
        for s in list {
            if let Some(i) = c.subs.iter().position(|e| same_subtitle(s, &e.spec)) {
                let mut e = c.subs.remove(i);
                e.spec = s.clone();
                now.push(e);
                continue;
            }
            match add_subtitle(media, s, &c.closed) {
                Ok(id) => now.push(SubEntry {
                    spec: s.clone(),
                    id,
                }),
                Err(e) => log::warn!("subtitles: {}: {e}", s.source.uri),
            }
        }
        c.subs = now;
        self.reconcile_subtitles();
    }

    /// The subtitle shown must still be on offer; the list is told again if
    /// it changed.
    fn reconcile_subtitles(&mut self) {
        let (Some(v), Some(c)) = (self.video, &self.custom) else {
            return;
        };
        let shown = self.parts[v].media.selected().1;
        let gone = shown.is_some_and(|id| {
            id >= tvos_av::EXTERNAL && !c.subs.iter().any(|e| e.id == id && self.fits(&e.spec))
        });
        if gone {
            if let Err(e) = self.parts[v].media.select_subtitle(None) {
                log::warn!("subtitles: {e}");
            }
        }
        let now: Vec<(usize, bool)> = self
            .tracks()
            .iter()
            .filter(|t| !t.audio)
            .map(|t| (t.id, t.default))
            .collect();
        let c = self.custom.as_mut().unwrap();
        if now != c.told {
            c.told = now;
            self.subtitles_changed = true;
        }
    }

    /// The subtitle list, if it changed since this was last asked.
    pub(super) fn take_subtitles(&mut self) -> Option<Vec<AvTrack>> {
        std::mem::take(&mut self.subtitles_changed)
            .then(|| self.tracks().into_iter().filter(|t| !t.audio).collect())
    }

    // -------------------------------------------------------------- info --

    pub(super) fn info(&self) -> Info {
        let Some(c) = &self.custom else {
            return self.parts[0].media.info();
        };
        let mut i = match (self.video, self.audio) {
            (Some(v), _) => self.parts[v].media.info(),
            (None, Some(a)) => self.parts[a].media.info(),
            (None, None) => unreachable!("a custom input has video or audio"),
        };
        if let (Some(_), Some(a)) = (self.video, self.audio) {
            let ai = self.parts[a].media.info();
            let (vc, ac) = (i.details.container.clone(), ai.details.container.clone());
            i.details.container = if vc == ac { vc } else { format!("{vc} + {ac}") };
            i.audio = ai.audio;
            i.details.audio_profile = ai.details.audio_profile;
            i.details.audio_layout = ai.details.audio_layout;
            i.details.audio_sample_format = ai.details.audio_sample_format;
            i.details.audio_bitrate = ai.details.audio_bitrate;
            i.details.decode_errors += ai.details.decode_errors;
        }
        let tracks = self.tracks();
        i.details.audio_tracks = tracks.iter().filter(|t| t.audio).count() as u32;
        i.details.subtitle_tracks = tracks.iter().filter(|t| !t.audio).count() as u32;
        // The longest of the sources, each moved by its offset; else what
        // the consumer says.
        let ends = self
            .parts
            .iter()
            .filter_map(|p| p.media.info().duration_us.map(|d| d + p.offset_us));
        i.duration_us = ends
            .max()
            .or(c.input.duration_ms.map(|d| d as i64 * 1000))
            .filter(|d| *d > 0);
        i.title = c.input.title.clone().or(i.title);
        i
    }

    // ---------------------------------------------------------- reading --

    /// The next frame, from the source that is behind.
    pub(super) fn next_frame(&mut self) -> Result<Frame, String> {
        if self.parts.len() == 1 {
            return self.parts[0].media.next_frame();
        }
        loop {
            let Some(k) = (0..self.parts.len())
                .filter(|k| !self.parts[*k].done)
                .min_by_key(|k| self.parts[*k].last_us)
            else {
                return Ok(Frame::End);
            };
            let p = &mut self.parts[k];
            let frame = p.media.next_frame()?;
            let shift = |t: Option<i64>| t.map(|t| t + p.offset_us);
            match frame {
                Frame::End => p.done = true,
                Frame::Video(t) => {
                    let t = shift(t);
                    p.last_us = t.unwrap_or(p.last_us);
                    return Ok(Frame::Video(t));
                }
                Frame::Audio(t) => {
                    let t = shift(t);
                    p.last_us = t.unwrap_or(p.last_us);
                    return Ok(Frame::Audio(t));
                }
            }
        }
    }

    /// Every source goes to `us` (on the timeline). An audio source that
    /// can't (past its end) has nothing more to give.
    pub(super) fn seek(&mut self, us: i64) -> Result<(), String> {
        let video = self.video;
        let only = self.parts.len() == 1;
        for (k, p) in self.parts.iter_mut().enumerate() {
            match p.media.seek((us - p.offset_us).max(0)) {
                Ok(()) => (p.done, p.last_us) = (false, us),
                Err(e) if Some(k) == video || only => return Err(e),
                Err(e) => {
                    log::info!("seek: nothing of a source here: {e}");
                    p.done = true;
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------ video output --

    fn v(&mut self) -> Option<&mut Media> {
        self.video.map(|v| &mut self.parts[v].media)
    }

    fn a(&mut self) -> Option<&mut Media> {
        self.audio.map(|a| &mut self.parts[a].media)
    }

    pub(super) fn set_video_output(&mut self, w: u32, h: u32) {
        if let Some(m) = self.v() {
            m.set_video_output(w, h);
        }
    }

    pub(super) fn set_hdr_output(&mut self, t: Transfer) {
        if let Some(m) = self.v() {
            m.set_hdr_output(t);
        }
    }

    pub(super) fn set_tone_mapping(&mut self, t: tvos_av::ToneMapping) {
        if let Some(m) = self.v() {
            m.set_tone_mapping(t);
        }
    }

    pub(super) fn set_subtitle_font(&mut self, path: &str) {
        if let Some(m) = self.v() {
            m.set_subtitle_font(path);
        }
    }

    pub(super) fn video(&mut self, dst: &mut [u8], stride: usize) -> Result<(), String> {
        self.v().ok_or("no video")?.video(dst, stride)
    }

    pub(super) fn video_plane(
        &mut self,
        hold: usize,
    ) -> Result<Result<tvos_av::PlaneFrame, String>, String> {
        self.v().ok_or("no video")?.video_plane(hold)
    }

    pub(super) fn plane_surfaces(&mut self) -> (Vec<tvos_av::Surface>, u64) {
        self.v().map_or((vec![], 0), |m| m.plane_surfaces())
    }

    pub(super) fn plane_release_one(&mut self, hold: usize) {
        if let Some(m) = self.v() {
            m.plane_release_one(hold);
        }
    }

    pub(super) fn plane_blocker(&mut self) -> Option<String> {
        self.v().and_then(|m| m.plane_blocker())
    }

    pub(super) fn subtitle_sig(&mut self) -> i64 {
        self.v().map_or(0, |m| m.subtitle_sig())
    }

    pub(super) fn draw_subtitles(&mut self, dst: &mut [u8], stride: usize) -> Option<(u32, u32)> {
        self.v().and_then(|m| m.draw_subtitles(dst, stride))
    }

    // ------------------------------------------------------ audio output --

    pub(super) fn audio(&mut self) -> Result<&[u8], String> {
        self.a().ok_or("no audio")?.audio()
    }

    pub(super) fn set_audio_output(
        &mut self,
        rate: u32,
        channels: u32,
        bits: u32,
    ) -> Result<u32, String> {
        self.a()
            .ok_or("no audio")?
            .set_audio_output(rate, channels, bits)
    }

    pub(super) fn set_passthrough(
        &mut self,
        mode: Option<&str>,
    ) -> Result<Option<(u32, u32)>, String> {
        match self.a() {
            Some(m) => m.set_passthrough(mode),
            None => Ok(None),
        }
    }
}

/// An audio source as a track: what it was probed to be, and what the
/// consumer says it is.
fn audio_track(n: usize, spec: &AudioSpec, probed: Option<Info>) -> AvTrack {
    let audio = probed.and_then(|i| i.audio);
    AvTrack {
        id: n,
        audio: true,
        codec: audio.as_ref().map(|a| a.0.clone()).unwrap_or_default(),
        language: spec
            .language
            .clone()
            .or(audio.as_ref().and_then(|a| a.3.clone())),
        title: spec.title.clone(),
        channels: audio.as_ref().map(|a| a.1),
        default: spec.default,
        forced: false,
        hearing_impaired: false,
        bitmap: false,
        external: false,
    }
}

/// Read a subtitle source into the video source: the id of its track.
fn add_subtitle(media: &mut Media, s: &SubtitleSpec, closed: &Cancel) -> Result<usize, String> {
    let (url, from): (String, Option<Box<dyn tvos_av::Source>>) = if is_remote(&s.source.uri) {
        let stream = Stream::open(&s.source.uri, s.source.headers.clone(), closed.clone())?;
        (
            s.source.uri.clone(),
            Some(Box::new(Remote {
                stream,
                error: None,
            })),
        )
    } else {
        (
            s.source
                .uri
                .strip_prefix("file://")
                .unwrap_or(&s.source.uri)
                .to_string(),
            None,
        )
    };
    let opts = SubtitleOptions {
        url: &url,
        format: s.source.format.as_deref(),
        offset_us: offset_us(&s.source),
        language: s.language.as_deref(),
        title: s.title.as_deref(),
        forced: s.forced,
        hearing_impaired: s.hearing_impaired,
    };
    media.add_subtitle(opts, from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A file made by the ffmpeg CLI (`args` between the inputs and the
    /// output). None without it.
    fn make(name: &str, args: &[&str]) -> Option<String> {
        let dir = std::env::temp_dir().join(format!("tvos-pipeline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path: PathBuf = dir.join(name);
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("no ffmpeg CLI: skipped");
        }
        ok.then(|| path.to_string_lossy().into_owned())
    }

    fn srt(name: &str, text: &str) -> String {
        let dir = std::env::temp_dir().join(format!("tvos-pipeline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(
            &path,
            format!("1\n00:00:00,500 --> 00:00:02,500\n{text}\n\n"),
        )
        .unwrap();
        path.to_string_lossy().into_owned()
    }

    fn raw(uri: String, format: &str) -> SourceSpec {
        SourceSpec {
            format: Some(format.into()),
            frame_rate: Some((25, 1)),
            ..SourceSpec::new(uri)
        }
    }

    fn audio(uri: String, language: &str, default: bool) -> AudioSpec {
        AudioSpec {
            source: raw(uri, "ac3"),
            language: Some(language.into()),
            title: None,
            default,
        }
    }

    fn sub(uri: String, language: &str, audio: Vec<usize>) -> SubtitleSpec {
        SubtitleSpec {
            source: SourceSpec {
                format: Some("srt".into()),
                ..SourceSpec::new(uri)
            },
            language: Some(language.into()),
            title: None,
            default: false,
            forced: false,
            hearing_impaired: false,
            audio,
        }
    }

    /// Video as raw HEVC, and two sounds as raw AC-3: made once, the tests
    /// run together.
    fn clips() -> Option<(String, String, String)> {
        static CLIPS: std::sync::OnceLock<Option<(String, String, String)>> =
            std::sync::OnceLock::new();
        CLIPS
            .get_or_init(|| {
                let v = make(
                    "v.hevc",
                    &[
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc2=size=320x240:rate=25:duration=3",
                        "-c:v",
                        "libx265",
                        "-f",
                        "hevc",
                    ],
                )?;
                let a1 = make(
                    "en.ac3",
                    &[
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=440:duration=3",
                        "-f",
                        "ac3",
                    ],
                )?;
                let a2 = make(
                    "fr.ac3",
                    &[
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=880:duration=3",
                        "-f",
                        "ac3",
                    ],
                )?;
                Some((v, a1, a2))
            })
            .clone()
    }

    fn input(v: &str, a1: &str, a2: &str, subs: Vec<SubtitleSpec>) -> CustomInput {
        CustomInput {
            title: Some("A film".into()),
            duration_ms: Some(3000),
            video: Some(raw(v.into(), "hevc")),
            audio: vec![
                audio(a1.into(), "eng", false),
                audio(a2.into(), "fra", false),
            ],
            subtitles: subs,
        }
    }

    #[test]
    fn separate_streams_play_on_one_timeline() {
        let Some((v, a1, a2)) = clips() else { return };
        let mut i = input(&v, &a1, &a2, vec![]);
        // The sound starts half a second late.
        i.audio[0].source.offset_ms = 500;
        let mut p = Pipeline::custom(i, Arc::new(|| false)).unwrap();
        let info = p.info();
        assert_eq!(info.video, Some((320, 240)));
        assert_eq!(info.title.as_deref(), Some("A film"));
        // Two sources, a duration none of them knows for the video: the
        // sound's (3 s + 0.5 s offset).
        assert!(
            info.duration_us
                .is_some_and(|d| (3_300_000..=3_700_000).contains(&d)),
            "{:?}",
            info.duration_us
        );
        let tracks = p.tracks();
        assert_eq!(
            tracks
                .iter()
                .filter(|t| t.audio)
                .map(|t| (t.id, t.codec.as_str(), t.language.as_deref()))
                .collect::<Vec<_>>(),
            [(0, "ac3", Some("eng")), (1, "ac3", Some("fra"))]
        );
        assert_eq!(p.selected().0, Some(0));
        p.set_video_output(320, 240);
        let (mut vf, mut af, mut first_audio, mut last_video) = (0, 0, None, -1);
        loop {
            match p.next_frame().unwrap() {
                Frame::Video(t) => {
                    let t = t.unwrap();
                    assert!(t > last_video, "video times go up: {t} after {last_video}");
                    last_video = t;
                    vf += 1;
                }
                Frame::Audio(t) => {
                    first_audio.get_or_insert(t.unwrap());
                    af += 1;
                }
                Frame::End => break,
            }
        }
        assert_eq!(vf, 75);
        assert!(af > 50);
        assert!(
            first_audio.is_some_and(|t| (450_000..=560_000).contains(&t)),
            "sound began at {first_audio:?}"
        );
        assert!(
            (2_900_000..=3_000_000).contains(&last_video),
            "{last_video}"
        );
        // Seeking puts both back: the video starts over (no timestamps), the
        // sound at the offset.
        p.seek(1_000_000).unwrap();
        let mut got = (false, false);
        while !(got.0 && got.1) {
            match p.next_frame().unwrap() {
                Frame::Video(Some(t)) if !got.0 => {
                    assert!(t < 100_000);
                    got.0 = true;
                }
                Frame::Audio(Some(t)) if !got.1 => {
                    assert!(
                        (900_000..=1_100_000).contains(&t),
                        "sound after the seek at {t}"
                    );
                    got.1 = true;
                }
                Frame::End => panic!("ended before both came"),
                _ => {}
            }
        }
    }

    #[test]
    fn each_audio_track_has_its_own_subtitles_that_change_live() {
        let Some((v, a1, a2)) = clips() else { return };
        let (en, fr, shared) = (
            srt("en.srt", "ENGLISH"),
            srt("fr.srt", "FRANCAIS"),
            srt("any.srt", "FOR ALL"),
        );
        let subs = vec![
            sub(en.clone(), "eng", vec![0]),
            sub(fr.clone(), "fra", vec![1]),
            sub(shared.clone(), "und", vec![]),
        ];
        let mut p =
            Pipeline::custom(input(&v, &a1, &a2, subs.clone()), Arc::new(|| false)).unwrap();
        let langs = |p: &Pipeline| {
            p.tracks()
                .iter()
                .filter(|t| !t.audio)
                .map(|t| t.language.clone().unwrap())
                .collect::<Vec<_>>()
        };
        // The English sound: its subtitles, and the ones for every sound.
        assert_eq!(langs(&p), ["eng", "und"]);
        assert!(
            p.take_subtitles().is_none(),
            "what is there at the start isn't a change"
        );
        let shown = p
            .tracks()
            .iter()
            .find(|t| !t.audio && t.language.as_deref() == Some("eng"))
            .unwrap()
            .id;
        p.select_subtitle(Some(shown)).unwrap();
        assert_eq!(p.selected().1, Some(shown));
        // The French sound: the list is another, and the one shown, which
        // doesn't go with it, goes off.
        p.select_audio(1).unwrap();
        assert_eq!(
            (langs(&p), p.selected()),
            (vec!["fra".to_string(), "und".to_string()], (Some(1), None))
        );
        let told = p.take_subtitles().expect("told");
        assert_eq!(told.len(), 2);
        assert!(p.take_subtitles().is_none(), "told once");
        // The list changes while it plays: one goes, one comes, one stays
        // (and keeps its id).
        let kept = p
            .tracks()
            .iter()
            .find(|t| !t.audio && t.language.as_deref() == Some("und"))
            .unwrap()
            .id;
        let de = sub(srt("de.srt", "DEUTSCH"), "deu", vec![1]);
        p.set_subtitles(&[subs[2].clone(), de]);
        assert_eq!(langs(&p), ["und", "deu"]);
        assert_eq!(
            p.tracks()
                .iter()
                .find(|t| !t.audio && t.language.as_deref() == Some("und"))
                .unwrap()
                .id,
            kept
        );
        assert_eq!(p.take_subtitles().map(|t| t.len()), Some(2));
        // The one that stays can be shown; taking it away turns it off.
        p.select_subtitle(Some(kept)).unwrap();
        p.set_subtitles(&[]);
        assert_eq!((langs(&p), p.selected().1), (vec![], None));
        assert!(p.take_subtitles().is_some());
        // A subtitle that can't be read isn't listed, the rest are.
        p.set_subtitles(&[
            sub("/nope/missing.srt".into(), "eng", vec![]),
            subs[2].clone(),
        ]);
        assert_eq!(langs(&p), ["und"]);
    }

    #[test]
    fn a_default_subtitle_of_the_consumer_starts_shown() {
        let Some((v, a1, a2)) = clips() else { return };
        let mut forced = sub(srt("f.srt", "SIGNS"), "eng", vec![0]);
        forced.default = true;
        let p = Pipeline::custom(input(&v, &a1, &a2, vec![forced]), Arc::new(|| false)).unwrap();
        let id = p
            .default_subtitle()
            .expect("the default one fits the first sound");
        assert!(p.tracks().iter().any(|t| t.id == id && t.default));
        // Not with the other sound.
        let mut p = p;
        p.select_audio(1).unwrap();
        assert_eq!(p.default_subtitle(), None);
    }

    #[test]
    fn sound_only_and_video_only_inputs_open() {
        let Some((v, a1, _)) = clips() else { return };
        let sound = CustomInput {
            audio: vec![audio(a1, "eng", false)],
            ..Default::default()
        };
        let p = Pipeline::custom(sound, Arc::new(|| false)).unwrap();
        assert_eq!((p.info().video, p.selected().0), (None, Some(0)));
        let picture = CustomInput {
            video: Some(raw(v, "hevc")),
            ..Default::default()
        };
        let p = Pipeline::custom(picture, Arc::new(|| false)).unwrap();
        assert_eq!(
            (p.info().video.is_some(), p.info().audio, p.selected().0),
            (true, None, None)
        );
        // Nothing, or something that isn't what it is said to be: refused.
        assert!(Pipeline::custom(CustomInput::default(), Arc::new(|| false)).is_err());
        let bad = CustomInput {
            audio: vec![audio("/nope/none.ac3".into(), "eng", false)],
            ..Default::default()
        };
        assert!(Pipeline::custom(bad, Arc::new(|| false)).is_err());
    }
}
