//! The player's buttons and their panels (decision 0026): the audio and
//! subtitle tracks the file carries, the chapters and what the title is
//! (when the app gave them), and what picking a row does.

use super::*;
use matte_ipc::app::{Chapter, PlayAbout};

/// One row of a list panel.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PanelLine {
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) selected: bool,
}

/// "French", "French · Forced", "English · SDH"; "Track 2" without a
/// language.
pub(super) fn track_label(t: &Track, n: usize) -> String {
    let mut parts = vec![t
        .language
        .as_deref()
        .and_then(matte_media::lang::name)
        .unwrap_or_else(|| format!("Track {n}"))];
    if t.forced {
        parts.push("Forced".into());
    }
    if t.hearing_impaired {
        parts.push("SDH".into());
    }
    parts.join(" · ")
}

/// What kind of track: "DTS · 5.1", "PGS", "SRT", and the file's own
/// name for it.
pub(super) fn track_detail(t: &Track, audio: bool) -> String {
    let mut parts = vec![codec_name(&t.codec)];
    if audio {
        if let Some(ch) = t.channels {
            parts.push(match ch {
                1 => "Mono".into(),
                2 => "Stereo".into(),
                6 => "5.1".into(),
                8 => "7.1".into(),
                n => format!("{n} ch"),
            });
        }
    }
    if let Some(title) = t.title.as_deref().filter(|s| !s.is_empty()) {
        parts.push(title.to_string());
    }
    parts.join(" · ")
}

/// A chapter's name: its own, or "Chapter 3".
pub(super) fn chapter_name(c: &Chapter, n: usize) -> String {
    if c.title.trim().is_empty() {
        format!("Chapter {n}")
    } else {
        c.title.clone()
    }
}

/// The chapter `position_ms` is in (the last one started).
pub(super) fn chapter_at(chapters: &[Chapter], position_ms: u64) -> Option<usize> {
    chapters.iter().rposition(|c| c.start_ms <= position_ms)
}

/// The progress bar's pieces, 0 to 1 of `duration_ms`: one per chapter
/// that starts inside the title, or the whole bar.
pub(super) fn bar_segments(chapters: &[Chapter], duration_ms: u64) -> Vec<(f32, f32)> {
    let starts: Vec<f32> = if duration_ms == 0 {
        vec![]
    } else {
        chapters
            .iter()
            .filter(|c| c.start_ms < duration_ms)
            .map(|c| c.start_ms as f32 / duration_ms as f32)
            .collect()
    };
    let mut cuts: Vec<f32> = starts.into_iter().filter(|s| *s > 0.0).collect();
    cuts.dedup();
    let mut out = Vec::new();
    let mut from = 0.0;
    for c in cuts {
        if c > from {
            out.push((from, c));
            from = c;
        }
    }
    out.push((from, 1.0));
    out
}

/// "2008 · 10 min · ★ 6.8 · 12 · Animation, Short, Comedy".
pub(super) fn about_details(a: &PlayAbout) -> String {
    let mut parts = Vec::new();
    if let Some(y) = a.year {
        parts.push(y.to_string());
    }
    match a.runtime_min {
        Some(m) if m >= 60 => parts.push(format!("{}h {:02}m", m / 60, m % 60)),
        Some(m) if m > 0 => parts.push(format!("{m} min")),
        _ => {}
    }
    if let Some(s) = a.score.filter(|s| *s > 0.0) {
        parts.push(format!("★ {s:.1}"));
    }
    if let Some(r) = a.rating.as_deref().filter(|r| !r.is_empty()) {
        parts.push(r.to_string());
    }
    if !a.genres.is_empty() {
        parts.push(a.genres.join(", "));
    }
    parts.join(" · ")
}

impl Shell {
    /// The buttons of what plays, left to right: About and Chapters only
    /// when the app gave them.
    pub(super) fn player_buttons(&self) -> Vec<PlayerButton> {
        let Some(now) = &self.player.now else {
            return vec![];
        };
        if self.music_look() {
            return self.music_buttons();
        }
        let mut out = Vec::new();
        // Behind live: back to it, first.
        if self.live_span().is_some_and(|(at, len)| at < len) {
            out.push(PlayerButton::Live);
        }
        if now.about.is_some() {
            out.push(PlayerButton::About);
        }
        out.extend([PlayerButton::Subtitles, PlayerButton::Audio]);
        if !now.chapters.is_empty() {
            out.push(PlayerButton::Chapters);
        }
        out.push(PlayerButton::Info);
        out
    }

    /// Music's: the keys of a music player, then the panels.
    fn music_buttons(&self) -> Vec<PlayerButton> {
        let mut out = Vec::new();
        let now = self.music.now_playing();
        if let Some(np) = &now {
            for (can, b) in [
                (np.can.previous, PlayerButton::Previous),
                (np.can.next, PlayerButton::Next),
                (np.can.shuffle, PlayerButton::Shuffle),
                (np.can.repeat, PlayerButton::Repeat),
            ] {
                if can {
                    out.push(b);
                }
            }
        }
        if now.as_ref().is_some_and(|np| np.liked.is_some()) {
            out.push(PlayerButton::Like);
        }
        if self.player.now.as_ref().is_some_and(|n| n.about.is_some()) {
            out.push(PlayerButton::About);
        }
        if now.is_some_and(|np| np.queue.len() > 1) {
            out.push(PlayerButton::Queue);
        }
        if !self.music.lyrics.is_empty() {
            out.push(PlayerButton::Lyrics);
        }
        if self
            .player
            .info
            .as_ref()
            .is_some_and(|i| i.audio_tracks.len() > 1)
        {
            out.push(PlayerButton::Audio);
        }
        // What the player knows of the title: an app's own music is none.
        if self.music.app().is_none() {
            out.push(PlayerButton::Info);
        }
        out
    }

    /// The rows of a list panel.
    pub(super) fn panel_lines(&self, b: PlayerButton) -> Vec<PanelLine> {
        let (audio, sub) = self.player.tracks;
        let info = self.player.info.as_ref();
        match b {
            PlayerButton::Audio => info
                .map(|i| {
                    i.audio_tracks
                        .iter()
                        .enumerate()
                        .map(|(n, t)| PanelLine {
                            label: track_label(t, n + 1),
                            detail: track_detail(t, true),
                            selected: audio == Some(t.index),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            PlayerButton::Subtitles => {
                let mut out = vec![PanelLine {
                    label: "Off".into(),
                    detail: String::new(),
                    selected: sub.is_none(),
                }];
                for (n, t) in info
                    .map(|i| i.subtitle_tracks.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                {
                    out.push(PanelLine {
                        label: track_label(t, n + 1),
                        detail: track_detail(t, false),
                        selected: sub == Some(t.index),
                    });
                }
                out
            }
            PlayerButton::Chapters => {
                let Some(now) = &self.player.now else {
                    return vec![];
                };
                let at = chapter_at(&now.chapters, self.player.position_ms);
                now.chapters
                    .iter()
                    .enumerate()
                    .map(|(n, c)| PanelLine {
                        label: chapter_name(c, n + 1),
                        detail: data::fmt_duration(c.start_ms),
                        selected: at == Some(n),
                    })
                    .collect()
            }
            PlayerButton::Queue => self
                .music
                .now_playing()
                .map(|np| np.queue)
                .unwrap_or_default()
                .into_iter()
                .scan(String::new(), |section, (item, on)| {
                    // A heading where the app's section changes, first.
                    let heading = (item.section != *section).then(|| item.section.clone());
                    *section = item.section.clone();
                    Some((item, on, heading.filter(|h| !h.is_empty())))
                })
                .map(|(item, on, heading)| {
                    // The length first: a long name is what gets cut.
                    let mut detail = Vec::from_iter(heading);
                    if item.duration_ms > 0 {
                        detail.push(data::fmt_duration(item.duration_ms));
                    }
                    if !item.tags.artists.is_empty() {
                        detail.push(item.tags.artists.join(", "));
                    }
                    PanelLine {
                        label: super::music::name(&item.tags, &item.url),
                        detail: detail.join(" · "),
                        selected: on,
                    }
                })
                .collect(),
            PlayerButton::About
            | PlayerButton::Info
            | PlayerButton::Live
            | PlayerButton::Previous
            | PlayerButton::Next
            | PlayerButton::Shuffle
            | PlayerButton::Repeat
            | PlayerButton::Like
            | PlayerButton::Lyrics => vec![],
        }
    }

    /// Open a button's panel: a list on the row in use, the others at the
    /// top.
    pub(super) fn open_panel(&mut self, b: PlayerButton) {
        match b {
            PlayerButton::Live => return self.go_live(),
            PlayerButton::Previous => {
                self.music_control(MusicControl::Skip(-1));
                return;
            }
            PlayerButton::Next => {
                self.music_control(MusicControl::Skip(1));
                return;
            }
            PlayerButton::Shuffle => {
                self.music_control(MusicControl::Shuffle);
                return;
            }
            PlayerButton::Repeat => {
                self.music_control(MusicControl::Repeat);
                return;
            }
            PlayerButton::Lyrics => return self.lyrics_toggle(),
            PlayerButton::Like => {
                self.music_control(MusicControl::Like);
                return;
            }
            _ => {}
        }
        let row = self
            .panel_lines(b)
            .iter()
            .position(|l| l.selected)
            .unwrap_or(0);
        self.nav.open_player_panel(b, row);
        // Hidden before, they stay once the panel closes.
        self.show_controls();
    }

    /// OK on a row of a list panel.
    pub(super) fn pick(&mut self, b: PlayerButton, row: usize) {
        match b {
            PlayerButton::Audio => {
                let Some(t) = self
                    .player
                    .info
                    .as_ref()
                    .and_then(|i| i.audio_tracks.get(row))
                else {
                    return;
                };
                let index = t.index;
                if self.player.tracks.0 != Some(index) {
                    self.player.tracks.0 = Some(index);
                    self.services.player(PlayerCommand::SelectAudio { index });
                }
            }
            PlayerButton::Subtitles => {
                let index = match row {
                    0 => None,
                    r => match self
                        .player
                        .info
                        .as_ref()
                        .and_then(|i| i.subtitle_tracks.get(r - 1))
                    {
                        Some(t) => Some(t.index),
                        None => return,
                    },
                };
                if self.player.tracks.1 != index {
                    self.player.tracks.1 = index;
                    self.services
                        .player(PlayerCommand::SelectSubtitle { index });
                }
            }
            // Playback goes there; the panel closes on the way.
            PlayerButton::Chapters => {
                let Some(start) = self
                    .player
                    .now
                    .as_ref()
                    .and_then(|n| n.chapters.get(row))
                    .map(|c| c.start_ms)
                else {
                    return;
                };
                self.seek_to(start);
                self.nav.close_player_panel();
            }
            PlayerButton::Queue => {
                self.music_control(MusicControl::Jump(row));
            }
            PlayerButton::Lyrics => self.lyrics_pick(row),
            PlayerButton::About
            | PlayerButton::Info
            | PlayerButton::Live
            | PlayerButton::Previous
            | PlayerButton::Next
            | PlayerButton::Shuffle
            | PlayerButton::Repeat
            | PlayerButton::Like => {}
        }
    }

    /// The subtitle track in use, in words, for the Info panel.
    pub(super) fn subtitle_summary(&self) -> Option<String> {
        let info = self.player.info.as_ref()?;
        if info.subtitle_tracks.is_empty() {
            return None;
        }
        let shown = self
            .player
            .tracks
            .1
            .and_then(|i| info.subtitle_tracks.iter().position(|t| t.index == i));
        Some(match shown {
            Some(n) => {
                let t = &info.subtitle_tracks[n];
                format!(
                    "{} · {} of {}",
                    track_label(t, n + 1),
                    n + 1,
                    info.subtitle_tracks.len()
                )
            }
            None => format!("Off · {} available", info.subtitle_tracks.len()),
        })
    }

    /// The audio track in use: its label and number, for the Info panel.
    pub(super) fn audio_track_summary(&self) -> Option<String> {
        let info = self.player.info.as_ref()?;
        let n = self
            .player
            .tracks
            .0
            .and_then(|i| info.audio_tracks.iter().position(|t| t.index == i))?;
        Some(format!(
            "{} · {} of {}",
            track_label(&info.audio_tracks[n], n + 1),
            n + 1,
            info.audio_tracks.len()
        ))
    }

    /// The badges over the title: the picture's size, its HDR, the
    /// sound of the audio track in use.
    pub(super) fn player_badges(&self) -> Vec<String> {
        let explicit = self.music.now_playing().is_some_and(|n| n.explicit);
        let Some(info) = &self.player.info else {
            return explicit.then(|| "E".to_string()).into_iter().collect();
        };
        let mut out = Vec::new();
        if info.width > 0 {
            out.push(
                if info.width >= 3200 || info.height >= 1800 {
                    "4K"
                } else if info.width >= 1200 || info.height >= 700 {
                    "HD"
                } else {
                    "SD"
                }
                .to_string(),
            );
        }
        match info.dynamic_range {
            DynamicRange::Hdr10 => out.push("HDR10".into()),
            DynamicRange::Hlg => out.push("HLG".into()),
            DynamicRange::Sdr => {}
        }
        let track = self
            .player
            .tracks
            .0
            .and_then(|i| info.audio_tracks.iter().find(|t| t.index == i));
        if self.music_look() {
            return explicit
                .then(|| "E".to_string())
                .into_iter()
                .chain(
                    track
                        .map(|t| super::music::badges(info, &t.codec, t.channels))
                        .unwrap_or_default(),
                )
                .collect();
        }
        if let Some(t) = track {
            let title = t.title.as_deref().unwrap_or_default().to_ascii_lowercase();
            if title.contains("atmos") {
                out.push("DOLBY ATMOS".into());
            } else if title.contains("dts:x") || title.contains("dts-x") {
                out.push("DTS:X".into());
            } else {
                match t.channels {
                    Some(6) => out.push("5.1".into()),
                    Some(8) => out.push("7.1".into()),
                    _ => {}
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(lang: Option<&str>, forced: bool, sdh: bool) -> Track {
        Track {
            index: 3,
            codec: "hdmv_pgs_subtitle".into(),
            language: lang.map(str::to_string),
            channels: None,
            title: None,
            default: false,
            forced,
            hearing_impaired: sdh,
            bitmap: true,
        }
    }

    #[test]
    fn labels() {
        assert_eq!(
            track_label(&track(Some("fre"), true, false), 1),
            "French · Forced"
        );
        assert_eq!(
            track_label(&track(Some("eng"), false, true), 2),
            "English · SDH"
        );
        assert_eq!(track_label(&track(None, false, false), 3), "Track 3");
        let a = Track {
            codec: "dts".into(),
            channels: Some(6),
            title: Some("Commentary".into()),
            ..track(Some("eng"), false, false)
        };
        assert_eq!(track_detail(&a, true), "DTS · 5.1 · Commentary");
        let s = Track {
            codec: "subrip".into(),
            title: Some("Signs".into()),
            ..track(Some("fr"), false, false)
        };
        assert_eq!(track_detail(&s, false), "SRT · Signs");
    }

    fn ch(title: &str, start_ms: u64) -> Chapter {
        Chapter {
            title: title.into(),
            start_ms,
        }
    }

    #[test]
    fn chapters_cut_the_bar_and_say_where_playback_is() {
        let c = [
            ch("Previously on", 0),
            ch("Intro", 15_000),
            ch("", 40_000),
            ch("Credits", 95_000),
        ];
        assert_eq!(
            bar_segments(&c, 120_000),
            [
                (0.0, 0.125),
                (0.125, 1.0 / 3.0),
                (1.0 / 3.0, 95.0 / 120.0),
                (95.0 / 120.0, 1.0)
            ]
        );
        assert_eq!(bar_segments(&[], 120_000), [(0.0, 1.0)]);
        assert_eq!(
            bar_segments(&c, 0),
            [(0.0, 1.0)],
            "a stream: no length to cut"
        );
        assert_eq!(
            bar_segments(&[ch("", 0), ch("Past the end", 200_000)], 120_000),
            [(0.0, 1.0)]
        );
        assert_eq!(chapter_at(&c, 53_000), Some(2));
        assert_eq!(chapter_at(&c, 0), Some(0));
        assert_eq!(chapter_name(&c[2], 3), "Chapter 3");
    }

    #[test]
    fn about_line() {
        let a = PlayAbout {
            year: Some(2008),
            runtime_min: Some(10),
            score: Some(6.8),
            genres: vec!["Animation".into(), "Short".into(), "Comedy".into()],
            ..Default::default()
        };
        assert_eq!(
            about_details(&a),
            "2008 · 10 min · ★ 6.8 · Animation, Short, Comedy"
        );
        let b = PlayAbout {
            runtime_min: Some(152),
            rating: Some("12".into()),
            ..Default::default()
        };
        assert_eq!(about_details(&b), "2h 32m · 12");
        assert_eq!(about_details(&PlayAbout::default()), "");
    }
}
