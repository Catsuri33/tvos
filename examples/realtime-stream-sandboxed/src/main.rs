//! A realtime stream (decision 0066), fed the way a game streaming client
//! (Moonlight, Kyber) feeds one: each picture written into the player's
//! video pipe as soon as it is "made", in IVF; the sound as PCM in WAV, a
//! few milliseconds at a time. The player shows the newest picture at the
//! next refresh and says, every second, how long a picture took from its
//! bytes reaching it to the screen (`latency_us`) and how many were never
//! shown (`dropped_frames`): shown here over the picture.
//!
//! The pictures come from `/app/share/clip.h264` (make-clip.sh), sent at
//! 60 per second, the clip over and over; a beep plays each second, when
//! the picture counter does. A real client gets both from the network.

mod platform;

slint::include_modules!();

use matte_sdk::{player, App, AudioWriter, Event, StreamOptions};
use slint::ComponentHandle;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CLIP: &str = "/app/share/clip.h264";
const FPS: u32 = 60;
/// The clip's size (make-clip.sh), for the IVF header: the decoder reads
/// the real one from the stream.
const SIZE: (u16, u16) = (1280, 720);
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// Sound is written 5 ms at a time, as a client writes what it decodes.
const CHUNK_MS: u32 = 5;

/// Pictures written since the stream started.
static SENT: AtomicU64 = AtomicU64::new(0);

/// The pictures of an Annex B stream: each runs from its access unit
/// delimiter (NAL type 9) to the next one.
fn pictures(data: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 4 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] && data[i + 3] & 0x1f == 9 {
            // A 4-byte start code begins one byte earlier.
            starts.push(if i > 0 && data[i - 1] == 0 { i - 1 } else { i });
            i += 4;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([data.len()]);
    starts.iter().zip(ends).map(|(&s, e)| s..e).collect()
}

/// IVF's file header: H.264 at `FPS` frames per second.
fn ivf_header() -> [u8; 32] {
    let mut h = [0u8; 32];
    h[0..4].copy_from_slice(b"DKIF");
    h[6..8].copy_from_slice(&32u16.to_le_bytes());
    h[8..12].copy_from_slice(b"H264");
    h[12..14].copy_from_slice(&SIZE.0.to_le_bytes());
    h[14..16].copy_from_slice(&SIZE.1.to_le_bytes());
    // The time base, 1/FPS: denominator, then numerator.
    h[16..20].copy_from_slice(&FPS.to_le_bytes());
    h[20..24].copy_from_slice(&1u32.to_le_bytes());
    h
}

/// Write a picture every 1/FPS s, as a game host sends them. A write that
/// fails: the stream is over.
fn send_video(pipe: OwnedFd, clip: Arc<Vec<u8>>, start: Instant) -> std::io::Result<()> {
    let mut pipe = std::fs::File::from(pipe);
    pipe.write_all(&ivf_header())?;
    let pics = pictures(&clip);
    let period = Duration::from_secs(1) / FPS;
    let mut due = start;
    for n in 0u64.. {
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        } else if now - due > period {
            // Held back (paused, or the player was slow to read): a game
            // goes on from now, it doesn't catch up.
            due = now;
        }
        let pic = &clip[pics[n as usize % pics.len()].clone()];
        let mut frame = Vec::with_capacity(12 + pic.len());
        frame.extend_from_slice(&(pic.len() as u32).to_le_bytes());
        frame.extend_from_slice(&n.to_le_bytes());
        frame.extend_from_slice(pic);
        pipe.write_all(&frame)?;
        SENT.store(n + 1, Ordering::Relaxed);
        due += period;
    }
    Ok(())
}

/// Write the sound `CHUNK_MS` at a time: silence, with a 1 kHz beep for
/// the first 60 ms of each second.
fn send_audio(pipe: OwnedFd, start: Instant) -> std::io::Result<()> {
    let mut out = AudioWriter::new(std::fs::File::from(pipe), RATE, CHANNELS)?;
    // FFmpeg's WAV reader takes 64 KiB before the stream starts (decision
    // 0066): give it silence now rather than wait 340 ms for the sound.
    // The player keeps 30 ms of what is ahead and drops the rest.
    out.write_bytes(&[0; 64 * 1024])?;
    let frames = (RATE * CHUNK_MS / 1000) as u64;
    let mut written = 0u64;
    loop {
        let due = start + Duration::from_micros(written * 1_000_000 / RATE as u64);
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        let mut chunk = Vec::with_capacity(frames as usize * CHANNELS as usize);
        for i in written..written + frames {
            let t = i % RATE as u64;
            let s = if t < RATE as u64 * 60 / 1000 {
                let phase = (t as f32 * 1000.0 / RATE as f32) * std::f32::consts::TAU;
                (phase.sin() * 8000.0) as i16
            } else {
                0
            };
            chunk.extend([s; CHANNELS as usize]);
        }
        out.write(&chunk)?;
        written += frames;
    }
}

/// Open a realtime stream and start writing it.
fn start(app: &App) -> Result<(), String> {
    let clip = std::fs::read(CLIP).map_err(|e| format!("{CLIP}: {e}"))?;
    if pictures(&clip).is_empty() {
        return Err(format!(
            "{CLIP} has no access unit delimiters (make-clip.sh)"
        ));
    }
    let (video_read, video_write) = std::io::pipe().map_err(|e| e.to_string())?;
    let (audio_read, audio_write) = std::io::pipe().map_err(|e| e.to_string())?;
    let options = StreamOptions {
        video_format: player::VideoFormat::Ivf,
        audio_format: player::AudioFormat::Wav,
        audio_offset_ms: 0,
        realtime: true,
    };
    app.open_stream_with(Some(video_read.as_fd()), Some(audio_read.as_fd()), &options)
        .map_err(|e| e.to_string())?;
    // The player has its own copies of the read ends.
    drop((video_read, audio_read));
    app.stream_play().map_err(|e| e.to_string())?;
    SENT.store(0, Ordering::Relaxed);
    let started = Instant::now();
    let clip = Arc::new(clip);
    std::thread::spawn(move || send_video(video_write.into(), clip, started));
    std::thread::spawn(move || send_audio(audio_write.into(), started));
    Ok(())
}

fn main() {
    let app = Box::leak(Box::new(
        matte_sdk::App::connect().expect("started by Matte in its sandbox"),
    ));
    platform::install(app);

    let ui = StreamWindow::new().unwrap();
    ui.set_note("Back leaves".into());

    // The player's news: latency and drops every second, and the end.
    match app.player_events() {
        Ok(events) => {
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                for e in events.filter(|e| e.url == player::STREAM_URL) {
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = weak.upgrade() else { return };
                        match e.kind {
                            player::EventKind::Progress => {
                                if let Some(us) = e.latency_us {
                                    ui.set_latency(format!("{:.1} ms", us as f64 / 1000.0).into());
                                }
                                if let Some(n) = e.dropped_frames {
                                    ui.set_dropped(n.to_string().into());
                                }
                            }
                            player::EventKind::Ended => ui.set_note(
                                format!(
                                    "Ended{} · OK starts again · Back leaves",
                                    e.error.map(|why| format!(": {why}")).unwrap_or_default()
                                )
                                .into(),
                            ),
                        }
                    });
                }
            });
        }
        Err(e) => ui.set_note(format!("No player events: {e}").into()),
    }

    let weak = ui.as_weak();
    let begin = move || {
        let ui = weak.unwrap();
        match start(platform::app()) {
            Ok(()) => ui.set_note("Back leaves".into()),
            Err(e) => ui.set_note(format!("Can't stream: {e} · OK tries again").into()),
        }
    };
    let sent = slint::Timer::default();
    let weak = ui.as_weak();
    sent.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_sent(SENT.load(Ordering::Relaxed).to_string().into());
            }
        },
    );
    platform::on_event(move |event| match event {
        // Started from its tile: the app is on screen, which a stream needs.
        Event::Open(_) => begin(),
        Event::Action(a) => match a.as_str() {
            "ok" => begin(),
            "back" => {
                let _ = platform::app().request_quit();
            }
            _ => {}
        },
        _ => {}
    });
    ui.run().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_run_from_one_delimiter_to_the_next() {
        let aud = [0, 0, 0, 1, 9, 0xf0];
        let slice = [0, 0, 1, 0x65, 1, 2, 3];
        let data: Vec<u8> = [&aud[..], &slice, &aud, &slice].concat();
        let pics = pictures(&data);
        assert_eq!(pics, vec![0..13, 13..26]);
        assert_eq!(&data[pics[1].clone()][..5], &aud[..5]);
    }

    #[test]
    fn the_ivf_header_says_h264_at_60_fps() {
        let h = ivf_header();
        assert_eq!(&h[0..4], b"DKIF");
        assert_eq!(&h[8..12], b"H264");
        assert_eq!(u16::from_le_bytes([h[6], h[7]]), 32);
        assert_eq!(u32::from_le_bytes(h[16..20].try_into().unwrap()), 60);
    }
}
