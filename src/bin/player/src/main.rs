//! tvos-player: the playback process.
//!
//! Runs separately from the shell so a crash on a bad file never takes the
//! launcher down. It owns the media clock and reports position.
//!
//! This build has no decoder yet: `demo://` URIs (and local files, probed
//! with ffprobe in desktop builds) play as a *simulated* stream: the clock,
//! state machine and IPC are real, no frames are decoded. The FFmpeg/VA-API
//! decoder plugs in behind the same commands (docs/decisions/0003-player.md).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tvos_ipc::*;
use tvos_media::Clock;

struct Session {
    info: Option<MediaInfo>,
    clock: Clock,
    state: PlaybackState,
}

impl Session {
    fn new() -> Self {
        Self {
            info: None,
            clock: Clock::new(),
            state: PlaybackState::Idle,
        }
    }
}

/// `demo://name?fps=24000/1001&duration_ms=5040000`
fn demo_info(uri: &str) -> Result<MediaInfo, String> {
    let rest = uri.strip_prefix("demo://").ok_or("not a demo uri")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut fps = (24000, 1001);
    let mut duration_ms = 30 * 60_000;
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        match kv.split_once('=') {
            Some(("fps", v)) => {
                let (n, d) = v.split_once('/').unwrap_or((v, "1"));
                fps = (
                    n.parse().map_err(|_| "bad fps")?,
                    d.parse().map_err(|_| "bad fps")?,
                );
            }
            Some(("duration_ms", v)) => duration_ms = v.parse().map_err(|_| "bad duration")?,
            _ => return Err(format!("unknown parameter `{kv}`")),
        }
    }
    Ok(MediaInfo {
        uri: uri.into(),
        title: path.split('/').next().unwrap_or(path).replace('-', " "),
        duration_ms,
        width: 3840,
        height: 2160,
        frame_rate_num: fps.0,
        frame_rate_den: fps.1,
        dynamic_range: DynamicRange::Sdr,
        audio_tracks: vec![Track {
            index: 0,
            codec: "eac3".into(),
            language: Some("eng".into()),
            channels: Some(6),
        }],
        subtitle_tracks: vec![],
    })
}

fn open(uri: &str) -> Result<MediaInfo, String> {
    if uri.starts_with("demo://") {
        demo_info(uri)
    } else {
        tvos_media::probe::probe(uri.strip_prefix("file://").unwrap_or(uri))
    }
}

fn handle(conn: Connection) {
    let session = Arc::new(Mutex::new(Session::new()));
    let writer = Arc::new(Mutex::new(match conn.try_clone() {
        Ok(w) => w,
        Err(e) => return log::error!("{e}"),
    }));
    let send = {
        let writer = writer.clone();
        move |ev: PlayerEvent| {
            let _ = writer.lock().unwrap().send(&ev);
        }
    };

    // Position reporter: 4 Hz while playing, and end-of-stream detection.
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    {
        let (session, send, alive) = (session.clone(), send.clone(), alive.clone());
        std::thread::spawn(move || {
            while alive.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                let mut s = session.lock().unwrap();
                if s.state != PlaybackState::Playing {
                    continue;
                }
                let now = Instant::now();
                let pos = s.clock.now(now).as_millis() as u64;
                let dur = s.info.as_ref().map(|i| i.duration_ms).unwrap_or(0);
                if dur > 0 && pos >= dur {
                    s.clock.pause(now);
                    s.state = PlaybackState::Ended;
                    drop(s);
                    send(PlayerEvent::Position { position_ms: dur });
                    send(PlayerEvent::State {
                        state: PlaybackState::Ended,
                    });
                } else {
                    drop(s);
                    send(PlayerEvent::Position { position_ms: pos });
                }
            }
        });
    }

    let mut conn = conn;
    while let Ok(Some(cmd)) = conn.recv::<PlayerCommand>() {
        let now = Instant::now();
        let mut s = session.lock().unwrap();
        log::debug!("{cmd:?}");
        match cmd {
            PlayerCommand::Open { uri } => {
                s.state = PlaybackState::Opening;
                match open(&uri) {
                    Ok(info) => {
                        log::info!(
                            "opened {} ({}x{}, {:.3} fps, {} ms, {:?})",
                            info.title,
                            info.width,
                            info.height,
                            info.frame_rate(),
                            info.duration_ms,
                            info.dynamic_range
                        );
                        s.clock = Clock::new();
                        s.info = Some(info.clone());
                        s.state = PlaybackState::Paused;
                        drop(s);
                        send(PlayerEvent::Opened { info });
                        send(PlayerEvent::State {
                            state: PlaybackState::Paused,
                        });
                    }
                    Err(message) => {
                        s.state = PlaybackState::Idle;
                        drop(s);
                        log::warn!("cannot open {uri}: {message}");
                        send(PlayerEvent::Error {
                            message: format!("Can't play this: {message}"),
                        });
                    }
                }
            }
            PlayerCommand::Play if s.info.is_some() && s.state != PlaybackState::Playing => {
                s.clock.play(now);
                s.state = PlaybackState::Playing;
                drop(s);
                send(PlayerEvent::State {
                    state: PlaybackState::Playing,
                });
            }
            PlayerCommand::Pause if s.state == PlaybackState::Playing => {
                s.clock.pause(now);
                s.state = PlaybackState::Paused;
                let pos = s.clock.now(now).as_millis() as u64;
                drop(s);
                send(PlayerEvent::State {
                    state: PlaybackState::Paused,
                });
                send(PlayerEvent::Position { position_ms: pos });
            }
            PlayerCommand::Seek { position_ms } => {
                let dur = s.info.as_ref().map(|i| i.duration_ms).unwrap_or(0);
                let to = position_ms.min(dur);
                s.clock.seek(Duration::from_millis(to), now);
                drop(s);
                send(PlayerEvent::Position { position_ms: to });
            }
            PlayerCommand::Stop => {
                *s = Session::new();
                drop(s);
                send(PlayerEvent::State {
                    state: PlaybackState::Idle,
                });
            }
            PlayerCommand::SelectAudio { .. } | PlayerCommand::SelectSubtitle { .. } => {
                drop(s);
                send(PlayerEvent::Error {
                    message: "Track selection isn't available in this build".into(),
                });
            }
            _ => {}
        }
    }
    alive.store(false, std::sync::atomic::Ordering::Relaxed);
    log::info!("client disconnected");
}

fn main() {
    tvos_ipc::logger::init("player");
    let server = match Server::bind("player") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    log::info!("listening on {}", server.path().display());
    server.serve(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_uri() {
        let i =
            demo_info("demo://the-long-field/s01e05?fps=24000/1001&duration_ms=5040000").unwrap();
        assert_eq!(
            (i.frame_rate_num, i.frame_rate_den, i.duration_ms),
            (24000, 1001, 5_040_000)
        );
        assert_eq!(i.title, "the long field");
        assert!(demo_info("demo://x?bogus=1").is_err());
    }
}
