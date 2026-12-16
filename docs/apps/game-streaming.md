# Streaming a game

A game streaming client (Moonlight, Kyber) or a remote desktop gets
pictures and sound from a PC over the network and must show them as soon
as they come: every millisecond is between the controller and the screen.
A sandboxed app does not decode them itself. It writes them into the system
player's pipes as a **realtime stream** ([decision 0066](../decisions/0066-realtime-streams.md)),
and the player shows the newest picture at the next refresh, with the TV in
its game mode ([decision 0068](../decisions/0068-tv-game-mode.md)).

[examples/realtime-stream-sandboxed](../../examples/realtime-stream-sandboxed)
does all of this with a clip in place of the network.

## The manifest

`min_api` names `player` (with `ui` and `lifecycle`); a real client also
has the `network` permission. Only the app on screen can play: open the
stream once the app has had `Event::Open`.

## Opening the stream

Two pipes, video and sound; the player gets their read ends, the app keeps
the write ends.

```rust
use matte_sdk::{player, StreamOptions};
use std::os::fd::AsFd;

let (video_read, video_write) = std::io::pipe()?;
let (audio_read, audio_write) = std::io::pipe()?;
app.open_stream_with(
    Some(video_read.as_fd()),
    Some(audio_read.as_fd()),
    &StreamOptions {
        video_format: player::VideoFormat::Ivf,
        audio_format: player::AudioFormat::Wav,
        audio_offset_ms: 0,
        realtime: true,
    },
)?;
drop((video_read, audio_read)); // the player has its own
app.stream_play()?; // it opens paused
```

The video shows under the app's UI, full screen: the app draws nothing
(transparent pixels) where it should be seen, and its menus or measures
over it. `stream_bounds` puts it in a part of the screen instead.

## The formats

| | Use | Why |
|---|---|---|
| Video | `Ivf` | Each picture says its length: it is decoded as soon as its bytes are in. IVF carries H.264 (`H264`), HEVC (`HEVC`), AV1 (`AV01`) and VP9 (`VP90`), by the fourcc of its header. |
| Sound | `Wav` | PCM S16LE, the header `org.matte.audio.v1` takes (`matte_sdk::AudioWriter` writes it). The client decodes Opus itself (libopus in its image). |

Raw `H264`, `Hevc` (Annex B) and `Av1` (OBUs) are taken too, but cost a
picture: the player knows a picture is whole only when the next one starts.
`Adts` (AAC) is split the same way.

**IVF.** A 32-byte header, then each picture with a 12-byte header:

| Bytes | File header | | Bytes | Picture header |
|---|---|---|---|---|
| 0–3 | `DKIF` | | 0–3 | the picture's length (u32 LE) |
| 4–5 | 0 (version) | | 4–11 | its number (u64 LE) |
| 6–7 | 32 (header length, u16 LE) | | | |
| 8–11 | the fourcc | | | |
| 12–15 | width, height (u16 LE each) | | | |
| 16–23 | time base: rate, scale (u32 LE each, 60 and 1) | | | |
| 24–31 | 0 | | | |

A picture is everything the host sent for it (all its slices, and the
parameter sets before a key frame), as it came out of the depacketizer.

**WAV.** FFmpeg's WAV reader takes 64 KiB before the stream starts
(340 ms of 48 kHz stereo). Write 64 KiB of silence after the header: the
stream starts at once, and the player drops what is more than 30 ms ahead.

## Writing

Write each picture as soon as it is whole, and the sound as it is decoded
(a few milliseconds at a time): the player reads both pipes as their bytes
come, and neither waits for the other. Don't pace, buffer or reorder on
the app's side, and don't catch up after a stall: a picture late is a
picture to skip, the newest one is what matters. A write blocks while the
stream is paused; a write that fails means the stream is over.

Pictures must come in decoding order with no B-frames, as game streaming
hosts send them. A lost picture is the host's business (ask it for a key
frame): the decoder shows what it can until one comes.

## Measuring

`player_events` brings, every second, a `Progress` event with url
`"stream"`:

- `latency_us`: the median, over the pictures shown in that second, of the
  time from the player having a picture's bytes to the refresh that shows
  it. The network, the app's own work and the TV are not in it.
- `dropped_frames`: pictures decoded but never shown (a newer one came
  before the refresh), since the stream started.

A client shows them in its statistics overlay, and can lower its bitrate or
frame rate when the drops climb.

## The TV's game mode

While a realtime stream plays, the box tells the TV that the picture is a
game (HDMI content type Game), and a TV with a game mode switches to it:
its motion smoothing and other processing, often 50 ms or more, are
skipped. The app has nothing to do. The viewer can turn it off in
Settings > Display > TV game mode, and a TV that declares no game mode
gets nothing (Settings says so).

## Ending

`close_stream`, or closing the write ends, ends the stream; so does the
app leaving the screen, or something else playing. The app hears
`Ended` on `player_events`, and opens a new stream to start again (a new
session, or after a seek in a desktop recording).

## Trying it

```sh
tools/make-oci-sample.sh                # builds and signs the samples (needs ffmpeg with libx264)
matte-appctl install oci:output/oci-sample/realtime-stream-sandboxed:1.0.0 \
    --repo output/oci-sample/matte-repo.toml   # on the box, with output/oci-sample on it
```

It streams a 720p60 test pattern with a beep each second, the latency
and the drops over it. `tools/qemu-apps.py` runs it in QEMU.
