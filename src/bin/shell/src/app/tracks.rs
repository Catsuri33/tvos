//! The player's audio and subtitle list: what the file carries (and the
//! subtitle files next to it), the tracks in use, and switching them.

use super::*;

/// What a row of the list switches to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TrackPick {
    Audio(usize),
    Subtitle(Option<usize>),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrackLine {
    /// Starts a section ("AUDIO", "SUBTITLES") when not empty.
    pub(super) header: &'static str,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) selected: bool,
    pub(super) pick: TrackPick,
}

/// "French", "French · Forced", "English · SDH"; "Track 2" without a
/// language.
pub(super) fn track_label(t: &Track, n: usize) -> String {
    let mut parts = vec![t.language.as_deref().and_then(tvos_media::lang::name).unwrap_or_else(|| format!("Track {n}"))];
    if t.forced {
        parts.push("Forced".into());
    }
    if t.hearing_impaired {
        parts.push("SDH".into());
    }
    parts.join(" · ")
}

/// What kind of track: "DTS · 5.1", "PGS", "SRT file", and the file's own
/// name for it.
pub(super) fn track_detail(t: &Track, audio: bool) -> String {
    let mut parts = vec![codec_name(&t.codec)];
    if audio {
        if let Some(ch) = t.channels {
            parts.push(
                match ch {
                    1 => "Mono".into(),
                    2 => "Stereo".into(),
                    6 => "5.1".into(),
                    8 => "7.1".into(),
                    n => format!("{n} ch"),
                },
            );
        }
    } else if t.external {
        parts[0].push_str(" file");
    }
    if let Some(title) = t.title.as_deref().filter(|s| !s.is_empty()) {
        parts.push(title.to_string());
    }
    parts.join(" · ")
}

impl Shell {
    pub(super) fn track_lines(&self) -> Vec<TrackLine> {
        let Some(info) = &self.player.info else { return vec![] };
        let (audio, sub) = self.player.tracks;
        let mut out = Vec::new();
        for (n, t) in info.audio_tracks.iter().enumerate() {
            out.push(TrackLine {
                header: if n == 0 { "AUDIO" } else { "" },
                label: track_label(t, n + 1),
                detail: track_detail(t, true),
                selected: audio == Some(t.index),
                pick: TrackPick::Audio(t.index),
            });
        }
        out.push(TrackLine {
            header: "SUBTITLES",
            label: "Off".into(),
            detail: String::new(),
            selected: sub.is_none(),
            pick: TrackPick::Subtitle(None),
        });
        for (n, t) in info.subtitle_tracks.iter().enumerate() {
            out.push(TrackLine {
                header: "",
                label: track_label(t, n + 1),
                detail: track_detail(t, false),
                selected: sub == Some(t.index),
                pick: TrackPick::Subtitle(Some(t.index)),
            });
        }
        out
    }

    /// Open the list on the audio track in use.
    pub(super) fn open_tracks(&mut self) {
        let lines = self.track_lines();
        if lines.is_empty() {
            return;
        }
        let focus = lines.iter().position(|l| l.selected).unwrap_or(0);
        self.nav.open_player_tracks(focus);
    }

    pub(super) fn pick_track(&mut self, row: usize) {
        let Some(line) = self.track_lines().into_iter().nth(row) else { return };
        if line.selected {
            return;
        }
        match line.pick {
            TrackPick::Audio(index) => {
                self.player.tracks.0 = Some(index);
                self.services.player(PlayerCommand::SelectAudio { index });
            }
            TrackPick::Subtitle(index) => {
                self.player.tracks.1 = index;
                self.services.player(PlayerCommand::SelectSubtitle { index });
            }
        }
    }

    /// The subtitle track in use, in words, for the information panel.
    pub(super) fn subtitle_summary(&self) -> Option<String> {
        let info = self.player.info.as_ref()?;
        if info.subtitle_tracks.is_empty() {
            return None;
        }
        let shown = self.player.tracks.1.and_then(|i| info.subtitle_tracks.iter().position(|t| t.index == i));
        Some(match shown {
            Some(n) => {
                let t = &info.subtitle_tracks[n];
                format!("{} · {} of {}", track_label(t, n + 1), n + 1, info.subtitle_tracks.len())
            }
            None => format!("Off · {} available", info.subtitle_tracks.len()),
        })
    }

    /// The audio track in use: its label and number, for the information
    /// panel.
    pub(super) fn audio_track_summary(&self) -> Option<String> {
        let info = self.player.info.as_ref()?;
        let n = self.player.tracks.0.and_then(|i| info.audio_tracks.iter().position(|t| t.index == i))?;
        Some(format!("{} · {} of {}", track_label(&info.audio_tracks[n], n + 1), n + 1, info.audio_tracks.len()))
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
            external: false,
        }
    }

    #[test]
    fn labels() {
        assert_eq!(track_label(&track(Some("fre"), true, false), 1), "French · Forced");
        assert_eq!(track_label(&track(Some("eng"), false, true), 2), "English · SDH");
        assert_eq!(track_label(&track(None, false, false), 3), "Track 3");
        let a = Track { codec: "dts".into(), channels: Some(6), title: Some("Commentary".into()), ..track(Some("eng"), false, false) };
        assert_eq!(track_detail(&a, true), "DTS · 5.1 · Commentary");
        let f = Track { codec: "subrip".into(), external: true, title: Some("Movie.fr.srt".into()), ..track(Some("fr"), false, false) };
        assert_eq!(track_detail(&f, false), "SRT file · Movie.fr.srt");
    }
}
