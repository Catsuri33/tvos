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

- **Subtitle files next to the video** (`Movie.srt`, `Movie.fr.srt`...) are
  no longer read, and `Track::external` is gone from the wire. (`tvos-av`
  can still add a subtitle file to a title; nothing uses it.)

## Why

The decoding and sync code had grown to be most of a 2000-line binary with
the connection handling in the middle, and the display policy lived in the
shell next to the screens. Split, the engine can be tested and reused
without a socket or a UI, and a user of it gets the right refresh rate and
HDR without copying the shell's logic.
