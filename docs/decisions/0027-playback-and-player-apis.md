# 0027: Two APIs: Video Playback and Video Player

**Decision.** What was "the player" is two layers.

## The Video Playback API (`tvos-playback`, `src/lib/playback`)

An internal Rust library, with no user interface. `Playback` plays whatever
it is told: commands in (`PlayerCommand::Open`, `Play`, `Pause`, `Seek`,
`SelectAudio`, `SelectSubtitle`, `Output`, `Display`, `Volume`, `Stop`),
events out (`PlayerEvent`). The `tvos-player` service (`src/bin/player`) is
only the socket around it (and the ptrace permission the shell's video
plane needs).

It owns:

- **The protocol and the pipeline**: files and `http(s)` servers with
  headers (`tvos-http`), FFmpeg, GPU or software decoding, passthrough or
  PCM, the clock and A/V sync (decision 0003).
- **Tracks**: listing them, switching them, the default choice (forced
  subtitles in the sound's language), and drawing subtitles into the
  frames.
- **Sound**: following audiod's active output, per-output volume
  (`Volume`, decision 0015).
- **Stats and info**: `MediaInfo`, `PlaybackStats` (the Info panel's
  player half).
- **Start position and progress**: `Open { start_ms }` seeks before
  anything is reported; `Progress` says where it is once opened, whenever
  it plays or pauses, and every 10 s while it plays.
- **What the display should do**: the refresh-rate choice (decision 0004:
  exact rate, multiples, seamless VRR, the user's setting), the HDR choice
  (decision 0013) and how long to stay in the playback mode (`linger_secs`).
  It decides, it switches nothing: the shell owns the display (decision
  0002). The shell tells it what the display can do (`Display { caps }`:
  offered modes, VRR, HDR support); after `Opened` the playback sends
  `Display { plan }` (a mode, VRR, an HDR signal, and the notes that say why
  nothing was switched); the shell does it, sends `Output` with the signal
  it got, then `Play`, so the TV is switched before sound starts.

Not in it: any screen, controls, panel, About, chapters, or what an app is.

### Two kinds of input

`PlayerCommand::Open { input, start_ms }` takes a `PlayerInput`:

- **`Container`**: a classic container (Matroska, MP4, MPEG-TS...) from
  wherever it comes (a file, an `http(s)` server, HLS). The file says what is
  in it; the tracks are its own. This is what the player screen uses.
- **`Custom`**: the consumer says where everything comes from. A
  `CustomInput` has an optional **video** source, an ordered list of
  **audio** sources (a track's `index` is its place in the list; the first
  `default`, else the first, plays first) and a list of **subtitle** sources.
  A source (`SourceSpec`) is a URI (path, `file://`, `http(s)` with headers)
  that is a container or a raw stream (`.hevc`, `.ac3`, `.srt`), with an
  optional `format` hint for what the bytes don't say, an `offset_ms`, and a
  `frame_rate` for raw video. Sources are separate files, or the same one
  used for different streams.

How a custom input is played (`engine/pipeline.rs`): each source is its own
demuxer, read in turn, whichever is behind. Each starts at 0 on its own,
shifted by its offset, so all are on one timeline. Only the video source and
the audio track in use are open; the other audio sources are opened once to
be listed (codec, channels) and again when chosen. A switch of audio is a seek
like any track switch.

**Subtitles change while it plays.** `SetSubtitles { subtitles }` replaces the
list: sources no longer in it go, new ones are read, the others stay (same
id), and nothing seeks. A subtitle lists the audio tracks it goes with
(`audio`, empty: all): the list on offer is those of the audio in use, so a
switch of audio swaps the list, and the track shown goes off if it doesn't go
with the new sound. Every change of the list is told whole
(`PlayerEvent::Subtitles`). A subtitle marked `default` starts shown.

Limits: subtitle sources are text (SRT, ASS, WebVTT, or a container with such
a stream), read whole when added; picture subtitles (`.sup`) aren't read.
Raw video has no timestamps: its frames are timed from the frame rate (25 if
none is given), it has no length (give `duration_ms`) and a seek starts over
from the beginning, decoding and dropping up to the target.

## The Video Player API (the shell's player screen and `app.play`)

What uses the Video Playback API and adds the rest, as before
(decision 0026, `docs/apps/player.md`): the controls and panels, the track
menus, About and Chapters, the Info panel, the keys; the apps' `play`,
`PlaybackProgress` and `PlaybackEnded`. It owns the display's side of
playback: it does the switch the plan asks for (and the VRR, HDR and
plane details), reverts the mode after the linger, and tells the playback
about the output (`Output`). It forwards `Progress` to the app that asked
and sends `PlaybackEnded` when the viewer stops.

## Removed

- **Subtitle files discovered next to the video** (`Movie.srt`, `Movie.fr.srt`...) are
  no longer looked for, and `Track::external` is gone from the wire. A
  consumer that wants a subtitle file gives it as a custom input's subtitle
  source.

## Why

The decoding and sync code had grown to be most of a 2000-line binary with
the connection handling in the middle, and the display policy lived in the
shell next to the screens. Split, the engine can be tested and reused
without a socket or a UI, and a user of it gets the right refresh rate and
HDR without copying the shell's logic.
