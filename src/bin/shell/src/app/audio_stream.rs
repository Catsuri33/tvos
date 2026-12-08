//! An app's own sound (decision 0041, docs/apps/audio.md): the system
//! player reads it from a pipe, without the player screen, while the app
//! stays on screen.
//!
//! The shell makes the pipe in its run folder, opens the player on it as a
//! sound-only custom input (a WAV header, then S16LE samples) and tells the
//! app where it is. The stream belongs to the app on top: it ends when that
//! app stops it, closes the pipe, leaves the top (Back, Home, another app)
//! or when anything else plays.

use super::*;
use std::path::PathBuf;
use tvos_ipc::app::{AudioEvent, AudioRequest};

/// The stream that plays, if any.
#[derive(Debug)]
pub(super) struct AudioStream {
    /// The app's run.
    pub(super) generation: u64,
    /// The player's title id for it.
    pub(super) title: u64,
    /// Its pipe.
    pub(super) path: PathBuf,
    /// The app asked to hold it.
    pub(super) paused: bool,
    /// The player said it can play (`DisplayPlan`).
    pub(super) opened: bool,
    /// The search is over the app: silent until it closes.
    pub(super) held: bool,
}

impl AudioStream {
    /// It is to be heard, as far as the app, the player and the search go.
    fn plays(&self) -> bool {
        self.opened && !self.paused && !self.held
    }
}

/// The player's input for a stream read from `path`.
pub(super) fn stream_input(path: &std::path::Path) -> PlayerInput {
    PlayerInput::Custom(CustomInput {
        live: true,
        audio: vec![AudioSpec {
            source: SourceSpec {
                format: Some("wav".into()),
                ..SourceSpec::new(path.to_string_lossy())
            },
            language: None,
            title: None,
            default: true,
        }],
        ..Default::default()
    })
}

/// Make the pipe at `path` (anything there before goes), for the shell's
/// user only.
pub(super) fn make_pipe(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let _ = std::fs::remove_file(path);
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other("a NUL in the path"))?;
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

impl Shell {
    /// What an app asks of its audio stream.
    pub(super) fn app_audio(&mut self, generation: u64, top: bool, req: AudioRequest) {
        let mine = self
            .app_audio
            .as_ref()
            .is_some_and(|a| a.generation == generation);
        match req {
            AudioRequest::Start { rate, channels } => {
                self.audio_start(generation, top, rate, channels)
            }
            AudioRequest::Pause if mine => {
                if let Some(a) = self.app_audio.as_mut() {
                    a.paused = true;
                }
                self.services.player(PlayerCommand::Pause);
            }
            AudioRequest::Resume if mine => {
                let plays = self.app_audio.as_mut().map(|a| {
                    a.paused = false;
                    a.plays()
                });
                if plays == Some(true) {
                    self.services.player(PlayerCommand::Play);
                }
            }
            AudioRequest::Stop if mine => self.audio_stop(None),
            AudioRequest::Pause | AudioRequest::Resume | AudioRequest::Stop => {}
        }
    }

    fn audio_refused(&mut self, generation: u64, why: &str) {
        log::info!("audio: refused: {why}");
        if let Some(r) = self.running(generation) {
            r.send(&AppEvent::Audio(AudioEvent::Ended {
                error: Some(why.to_string()),
            }));
        }
    }

    fn audio_start(&mut self, generation: u64, top: bool, rate: u32, channels: u16) {
        if !top {
            return self.audio_refused(generation, "Only the app on screen can play sound");
        }
        if !(8_000..=192_000).contains(&rate) || !(1..=8).contains(&channels) {
            return self.audio_refused(generation, "This sound format can't be played");
        }
        if self.nav.screen == Screen::Player {
            return self.audio_refused(generation, "Something else is playing");
        }
        if self.app_audio.is_some() {
            self.audio_stop(None);
        }
        if !self.player.connected && !self.try_player() {
            return self.audio_refused(generation, "The player service isn't running");
        }
        self.player.title = self.player.title.wrapping_add(1).max(1);
        let title = self.player.title;
        let path = tvos_ipc::run_dir().join(format!("audio-{generation}-{title}.wav"));
        if let Err(e) = make_pipe(&path) {
            log::warn!("audio: can't make {}: {e}", path.display());
            return self.audio_refused(generation, "The sound couldn't start");
        }
        log::info!("audio: a stream for app run {generation}, {rate} Hz, {channels} channels");
        self.services.player(PlayerCommand::Open {
            input: stream_input(&path),
            start_ms: 0,
            title,
            muted: false,
        });
        if let Some(r) = self.running(generation) {
            r.send(&AppEvent::Audio(AudioEvent::Started {
                path: path.to_string_lossy().into_owned(),
            }));
        }
        self.app_audio = Some(AudioStream {
            generation,
            title,
            path,
            paused: false,
            opened: false,
            held: self.nav.screen == Screen::Search,
        });
    }

    /// The search opened over the app, or closed: its sound waits meanwhile.
    /// Called on every sync.
    pub(super) fn audio_hold(&mut self, held: bool) {
        let Some(a) = self.app_audio.as_mut().filter(|a| a.held != held) else {
            return;
        };
        let played = a.plays();
        a.held = held;
        match (played, a.plays()) {
            (true, false) => self.services.player(PlayerCommand::Pause),
            (false, true) => self.services.player(PlayerCommand::Play),
            _ => {}
        }
    }

    /// End the stream, telling its app why (`error`) if it is still there.
    pub(super) fn audio_stop(&mut self, error: Option<String>) {
        let Some(a) = self.app_audio.take() else {
            return;
        };
        log::info!("audio: the stream of app run {} ends", a.generation);
        self.services.player(PlayerCommand::Stop);
        let _ = std::fs::remove_file(&a.path);
        if let Some(r) = self.running(a.generation) {
            r.send(&AppEvent::Audio(AudioEvent::Ended { error }));
        }
    }

    /// The apps on screen changed: a stream whose app isn't on top ends.
    pub(super) fn audio_follow_top(&mut self) {
        let top = self.apps.running.last().map(|r| r.generation);
        if self
            .app_audio
            .as_ref()
            .is_some_and(|a| Some(a.generation) != top)
        {
            self.audio_stop(None);
        }
    }

    /// The player's news while a stream plays (and nothing else does):
    /// whether it was the stream's.
    pub(super) fn audio_player_event(&mut self, ev: &PlayerEvent) -> bool {
        // Video stops the stream before it opens (`start_playback`): while
        // there is one, the player's news is its own.
        let Some(a) = self.app_audio.as_mut() else {
            return false;
        };
        match ev {
            PlayerEvent::DisplayPlan { title, .. } if *title == a.title => {
                // No display to switch for sound: it plays at once.
                a.opened = true;
                if a.plays() {
                    self.services.player(PlayerCommand::Play);
                }
            }
            PlayerEvent::State {
                state: PlaybackState::Ended,
            } => self.audio_stop(None),
            PlayerEvent::Error { message } => {
                log::warn!("audio: {message}");
                self.audio_stop(Some(message.clone()));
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
    fn the_stream_is_a_sound_only_wav_input() {
        let PlayerInput::Custom(c) = stream_input(std::path::Path::new("/run/tvos/a.wav")) else {
            panic!("custom");
        };
        assert!(c.video.is_none());
        assert!(c.live);
        assert_eq!(c.audio.len(), 1);
        assert_eq!(c.audio[0].source.uri, "/run/tvos/a.wav");
        assert_eq!(c.audio[0].source.format.as_deref(), Some("wav"));
    }

    #[test]
    fn a_stream_is_heard_unless_paused_or_under_the_search() {
        let stream = |paused, opened, held| AudioStream {
            generation: 1,
            title: 1,
            path: PathBuf::new(),
            paused,
            opened,
            held,
        };
        assert!(stream(false, true, false).plays());
        assert!(!stream(false, true, true).plays(), "under the search");
        assert!(!stream(true, true, false).plays(), "the app paused it");
        assert!(!stream(false, false, false).plays(), "not open yet");
    }

    #[test]
    fn a_pipe_is_made_in_place_of_what_was_there() {
        let dir = std::env::temp_dir().join(format!("tvos-shell-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.wav");
        std::fs::write(&path, b"old").unwrap();
        make_pipe(&path).unwrap();
        use std::os::unix::fs::FileTypeExt;
        assert!(std::fs::metadata(&path).unwrap().file_type().is_fifo());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
