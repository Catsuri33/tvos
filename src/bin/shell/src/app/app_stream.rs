//! Video and sound a sandboxed app feeds,
//! played by the system player under the app's UI (Starboard's punch-out).
//!
//! The app downloads and demuxes; it writes compressed video (IVF, or raw
//! H.264, HEVC, AV1) and sound (ADTS, WAV) into pipes
//! (`org.matte.player.v1.OpenStream`). A realtime one (a game, decision
//! 0066) shows its newest picture at once and reports its latency. The shell
//! opens the player on them as a live custom input and shows its frames
//! under the UI the way the player screen does (a display plane, or drawn
//! by the GPU), with the app's screen left transparent: the app's own
//! frame shows the video wherever it is transparent. The app drives it
//! (play, pause, a new stream to seek) and hears where it is.
//!
//! Like an app's audio stream (decision 0041), it belongs to the app on
//! top: it ends when that app stops it, closes its pipes, leaves the top,
//! or when anything else plays.

use super::*;
use crate::apps::stream_pipes;
use matte_ipc::app::{PlaybackProgress, PlaybackResult, StreamRequest};

/// The stream that plays, if any.
#[derive(Debug)]
pub(super) struct AppStream {
    /// The app's run.
    generation: u64,
    /// The player's title id for it.
    title: u64,
    /// Its named pipes.
    paths: Vec<String>,
    /// The app asked to play.
    playing: bool,
    /// The player can play it (`DisplayPlan`).
    opened: bool,
    /// Its frames are under the UI.
    video: bool,
    bounds: Option<[u32; 4]>,
    position_ms: u64,
    /// Made as it is watched: its progress carries latency and drops.
    realtime: bool,
}

/// What an app asks for: how its pipes are framed (`OpenStream`'s names),
/// where the sound starts on the video's timeline, and whether it is made
/// as it is watched.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct StreamSpec<'a> {
    pub video: Option<&'a str>,
    pub audio: Option<&'a str>,
    pub video_format: Option<&'a str>,
    pub audio_format: Option<&'a str>,
    pub audio_offset_ms: i64,
    pub realtime: bool,
}

/// The FFmpeg demuxer for an `OpenStream` video format.
fn video_demuxer(format: Option<&str>) -> &'static str {
    match format {
        Some("h264") => "h264",
        Some("hevc") => "hevc",
        // The low overhead OBU format; FFmpeg's "av1" is Annex B.
        Some("av1") => "obu",
        _ => "ivf",
    }
}

/// The FFmpeg demuxer for an `OpenStream` sound format.
fn audio_demuxer(format: Option<&str>) -> &'static str {
    match format {
        Some("wav") => "wav",
        _ => "aac",
    }
}

/// Whether the TV is told a game plays (decision 0068): a realtime stream,
/// with TV game mode on, on a TV that has a game mode the driver can ask
/// for.
fn tv_game(realtime: bool, setting: bool, display: Option<&DisplayState>) -> bool {
    realtime && setting && display.is_some_and(|d| d.game_content)
}

/// The player's input for an app's stream.
pub(super) fn stream_input(spec: &StreamSpec) -> PlayerInput {
    PlayerInput::Custom(CustomInput {
        live: true,
        realtime: spec.realtime,
        video: spec.video.map(|v| SourceSpec {
            format: Some(video_demuxer(spec.video_format).into()),
            ..SourceSpec::new(v)
        }),
        audio: spec
            .audio
            .map(|a| AudioSpec {
                source: SourceSpec {
                    format: Some(audio_demuxer(spec.audio_format).into()),
                    offset_ms: spec.audio_offset_ms,
                    ..SourceSpec::new(a)
                },
                language: None,
                title: None,
                default: true,
            })
            .into_iter()
            .collect(),
        ..Default::default()
    })
}

impl Shell {
    /// What an app asks of its stream.
    pub(super) fn app_stream(&mut self, generation: u64, top: bool, req: StreamRequest) {
        let mine = self
            .app_stream
            .as_ref()
            .is_some_and(|s| s.generation == generation);
        match req {
            StreamRequest::Start {
                video,
                audio,
                audio_offset_ms,
                video_format,
                audio_format,
                realtime,
            } => {
                let spec = StreamSpec {
                    video: video.as_deref(),
                    audio: audio.as_deref(),
                    video_format: video_format.as_deref(),
                    audio_format: audio_format.as_deref(),
                    audio_offset_ms,
                    realtime,
                };
                self.stream_start(generation, top, &spec)
            }
            StreamRequest::Bounds { rect } => {
                if let Some(s) = self
                    .app_stream
                    .as_mut()
                    .filter(|s| s.generation == generation && top)
                {
                    s.bounds = Some(rect);
                    if s.video {
                        self.host.stream_bounds(rect);
                    }
                }
            }
            StreamRequest::Play if mine => {
                let opened = self.app_stream.as_mut().map(|s| {
                    s.playing = true;
                    s.opened
                });
                if opened == Some(true) {
                    self.services.player(PlayerCommand::Play);
                }
            }
            StreamRequest::Pause if mine => {
                if let Some(s) = self.app_stream.as_mut() {
                    s.playing = false;
                }
                self.services.player(PlayerCommand::Pause);
            }
            StreamRequest::Stop if mine => self.stream_stop(None, false),
            StreamRequest::Play | StreamRequest::Pause | StreamRequest::Stop => {}
        }
    }

    fn stream_refused(&mut self, generation: u64, paths: &[&str], why: &str) {
        log::info!("stream: refused: {why}");
        stream_pipes::remove(paths);
        if let Some(r) = self.running(generation) {
            r.send(&AppEvent::PlaybackEnded(PlaybackResult {
                url: matte_api::player::STREAM_URL.into(),
                position_ms: 0,
                duration_ms: 0,
                finished: false,
                error: Some(why.to_string()),
            }));
        }
    }

    fn stream_start(&mut self, generation: u64, top: bool, spec: &StreamSpec) {
        let paths: Vec<String> = spec
            .video
            .iter()
            .chain(&spec.audio)
            .map(|p| p.to_string())
            .collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if !top || self.nav.screen != Screen::App {
            return self.stream_refused(generation, &refs, "Only the app on screen can play");
        }
        // On the app's screen nothing else plays full screen: a preview or
        // an app's sound stop below. (Not `player.state`: a stream that
        // ended leaves the player's last state there.)
        if !self.player.connected && !self.try_player() {
            return self.stream_refused(generation, &refs, "The player service isn't running");
        }
        // A new stream replaces the old one (a seek): its frames stay
        // under the UI until the new one's come.
        if self.app_stream.is_some() {
            self.stream_stop(None, true);
        }
        self.audio_stop(Some("Something else is playing".into()));
        self.preview_yield();
        self.player.title = self.player.title.wrapping_add(1).max(1);
        let title = self.player.title;
        log::info!(
            "stream: app run {generation}: video {:?}, sound {:?} (offset {} ms){}",
            spec.video.and(spec.video_format.or(Some("ivf"))),
            spec.audio.and(spec.audio_format.or(Some("adts"))),
            spec.audio_offset_ms,
            if spec.realtime { ", realtime" } else { "" }
        );
        // Full screen, as the player screen asks: planes or the GPU.
        self.send_output();
        self.services.player(PlayerCommand::Open {
            input: stream_input(spec),
            start_ms: 0,
            title,
            muted: false,
        });
        self.app_stream = Some(AppStream {
            generation,
            title,
            paths,
            playing: false,
            opened: false,
            video: false,
            bounds: None,
            position_ms: 0,
            realtime: spec.realtime,
        });
        self.stream_tv_game();
    }

    /// Tell the TV a game plays while a realtime stream does, as TV game
    /// mode says; nothing in particular otherwise.
    pub(super) fn stream_tv_game(&mut self) {
        let display = self.display();
        let on = self.app_stream.as_ref().is_some_and(|s| {
            tv_game(
                s.realtime,
                self.store.get().tv_game_mode,
                display.as_deref(),
            )
        });
        if on == self.tv_game {
            return;
        }
        self.tv_game = on;
        if let Err(e) = self.host.set_game(on) {
            log::warn!(
                "stream: the TV's game mode can't be {}: {e}",
                if on { "asked" } else { "left" }
            );
        }
    }

    /// End the stream, telling its app why (`error`) if it is still there.
    /// `replaced`: a new one follows at once (the video stays shown).
    pub(super) fn stream_stop(&mut self, error: Option<String>, replaced: bool) {
        let Some(s) = self.app_stream.take() else {
            return;
        };
        log::info!("stream: the stream of app run {} ends", s.generation);
        self.services.player(PlayerCommand::Stop);
        self.stream_left = Some(s.title);
        self.player.state = None;
        let refs: Vec<&str> = s.paths.iter().map(String::as_str).collect();
        stream_pipes::remove(&refs);
        if !replaced {
            self.host.video(None);
            if let Some(ui) = self.ui.upgrade() {
                ui.set_app_video(false);
            }
            // A new stream says for itself (a game seeking stays a game).
            self.stream_tv_game();
        }
        if let Some(r) = self.running(s.generation) {
            r.send(&AppEvent::PlaybackEnded(PlaybackResult {
                url: matte_api::player::STREAM_URL.into(),
                position_ms: s.position_ms,
                duration_ms: 0,
                finished: error.is_none() && !replaced,
                error,
            }));
        }
    }

    /// The player opened `title` after the shell left it. An app's stream
    /// can end while the player still opens it (an app closes a preview at
    /// once): the Stop sent then is lost and the player would go on with a
    /// dead stream, holding the screen's planes and the sound. Stopped
    /// unless something was opened since.
    pub(super) fn stream_opened_late(&mut self, title: u64) {
        if self.stream_left == Some(title)
            && self.player.title == title
            && self.app_stream.is_none()
        {
            log::info!("stream: the player opened an ended stream; stopping it");
            self.services.player(PlayerCommand::Stop);
            self.stream_left = None;
        }
    }

    /// The apps on screen changed: a stream whose app isn't on top ends.
    pub(super) fn stream_follow_top(&mut self) {
        let top = self.apps.running.last().map(|r| r.generation);
        if self
            .app_stream
            .as_ref()
            .is_some_and(|s| Some(s.generation) != top)
        {
            self.stream_stop(None, false);
        }
    }

    /// The player's news while a stream plays: whether it was the stream's.
    pub(super) fn stream_player_event(&mut self, ev: &PlayerEvent) -> bool {
        let Some(s) = self.app_stream.as_mut() else {
            return false;
        };
        match ev {
            PlayerEvent::DisplayPlan { title, .. } if *title == s.title => {
                // No mode switch, no HDR: it plays as the screen is.
                s.opened = true;
                if s.playing {
                    self.services.player(PlayerCommand::Play);
                }
            }
            PlayerEvent::Video { path, .. } => {
                s.video = true;
                self.host.video(Some(path));
                if let Some(rect) = s.bounds {
                    self.host.stream_bounds(rect);
                }
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_app_video(true);
                }
            }
            PlayerEvent::Progress {
                position_ms,
                duration_ms,
                paused,
                title,
            } if *title == s.title || *title == 0 => {
                s.position_ms = *position_ms;
                let generation = s.generation;
                // Only for streams that asked (bounds, realtime): older
                // apps refuse fields they don't know.
                let dropped_frames = if s.video && (s.bounds.is_some() || s.realtime) {
                    self.host.video_totals().map(|t| t.dropped)
                } else {
                    None
                };
                let latency_us = if s.video && s.realtime {
                    self.host.video_latency()
                } else {
                    None
                };
                let p = PlaybackProgress {
                    dropped_frames,
                    latency_us,
                    url: matte_api::player::STREAM_URL.into(),
                    position_ms: *position_ms,
                    duration_ms: *duration_ms,
                    paused: *paused,
                };
                if let Some(r) = self.running(generation) {
                    r.send(&AppEvent::PlaybackProgress(p));
                }
            }
            PlayerEvent::State {
                state: PlaybackState::Ended,
            } => self.stream_stop(None, false),
            PlayerEvent::Error { message, .. } => {
                log::warn!("stream: {message}");
                self.stream_stop(Some(message.clone()), false);
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_is_ivf_video_and_adts_sound_on_one_timeline() {
        let PlayerInput::Custom(c) = stream_input(&StreamSpec {
            video: Some("/run/matte/v.ivf"),
            audio: Some("/run/matte/a.aac"),
            audio_offset_ms: 40,
            ..Default::default()
        }) else {
            panic!("custom");
        };
        assert!(c.live && !c.realtime);
        let v = c.video.unwrap();
        assert_eq!(v.uri, "/run/matte/v.ivf");
        assert_eq!(v.format.as_deref(), Some("ivf"));
        assert_eq!(c.audio.len(), 1);
        assert_eq!(c.audio[0].source.format.as_deref(), Some("aac"));
        assert_eq!(c.audio[0].source.offset_ms, 40);
    }

    #[test]
    fn each_format_is_read_by_its_demuxer() {
        let demuxers = |v: &str, a: &str| {
            let PlayerInput::Custom(c) = stream_input(&StreamSpec {
                video: Some("/v"),
                audio: Some("/a"),
                video_format: Some(v),
                audio_format: Some(a),
                realtime: true,
                ..Default::default()
            }) else {
                panic!("custom");
            };
            assert!(c.live && c.realtime);
            (
                c.video.unwrap().format.unwrap(),
                c.audio[0].source.format.clone().unwrap(),
            )
        };
        assert_eq!(demuxers("h264", "wav"), ("h264".into(), "wav".into()));
        assert_eq!(demuxers("hevc", "adts"), ("hevc".into(), "aac".into()));
        // Low overhead OBUs: FFmpeg's "av1" demuxer reads Annex B.
        assert_eq!(demuxers("av1", "wav").0, "obu");
        assert_eq!(demuxers("ivf", "wav").0, "ivf");
    }

    #[test]
    fn sound_alone_has_no_video_source() {
        let PlayerInput::Custom(c) = stream_input(&StreamSpec {
            audio: Some("/a.aac"),
            ..Default::default()
        }) else {
            panic!("custom");
        };
        assert!(c.video.is_none());
        assert_eq!(c.audio.len(), 1);
    }

    #[test]
    fn only_a_realtime_stream_asks_for_the_game_mode_of_a_tv_that_has_one() {
        use crate::platform::headless::FakeTv;
        let tv = FakeTv::new("tv").display().unwrap();
        let basic = FakeTv::new("tv-basic").display().unwrap();
        assert!(tv_game(true, true, Some(&tv)));
        assert!(!tv_game(false, true, Some(&tv)), "a film");
        assert!(!tv_game(true, false, Some(&tv)), "TV game mode off");
        assert!(!tv_game(true, true, Some(&basic)), "no Game content type");
        assert!(!tv_game(true, true, None), "no display of our own");
    }
}
