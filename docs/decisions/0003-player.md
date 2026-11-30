# 0003: One player, built from libraries

**Decision.** The OS has one media player: the `tvos-player` service, with
the shell's single player screen. Everything that plays goes through it:
the Files app's videos and music today, and any app later. Decoding is FFmpeg (libavformat, libavcodec, VA-API on the GPU when
it can, dav1d for AV1); sound is alsa-lib. The clock, A/V sync, frame
pacing, letterboxing decisions and track choice are our own code. libmpv
was rejected: its sync and presentation logic would be mpv's, which is
exactly the part we want to own.

## How it fits together

- **`tvos-av`** (`src/lib/av`): a small C layer (`csrc/tav.c`) over FFmpeg
  and alsa-lib, so Rust sees plain functions and buffers, never FFmpeg's
  struct layouts (the image has FFmpeg 6.1, desktops newer). Mechanics
  only: demux, decode, scale to the screen with black bars, convert audio
  to interleaved S16 in ALSA's channel order, seek, ALSA writes.
- **The player** (`src/bin/player`): a decode thread fills the video frame
  ring and an audio queue (2 s ahead at most); the audio thread writes to
  the active output's ALSA device (from audiod) and is the master clock:
  the media time heard now is what was written minus what the device still
  holds, shifted by the device's lip-sync delay. Without sound (no stream,
  no output) the clock is the system's. Pause and resume go through a seek
  to the exact position, so sound and picture restart together.
- **The frame ring** (`tvos_media::video`): a memory-mapped file of frames
  at the screen's size (BGRX), each with its presentation time, plus the
  clock. The player writes frames, the shell shows them; slots change
  hands with atomics, a seek bumps a generation so old frames are never
  shown.
- **The shell** owns the display (decision 0002), so it presents: at each
  refresh it takes the frame due by the clock half a refresh ahead, drops
  late ones, and draws the UI over it. While video plays, Slint renders
  the UI into a transparent overlay (still only what changed), blended
  only on rows where the UI paints something (`platform/video.rs`).
  Nothing is composed when neither the frame nor the UI changed.
- **Tracks**: every audio and subtitle track of the file, plus subtitle
  files next to it (`Movie.srt`, `Movie.fr.srt`, `.ass`, `.vtt`; the
  language comes from the name). The player screen's Menu key (or a
  remote's Subtitle / Audio key) opens "Audio & subtitles". A switch is a
  seek to the current position, so the new sound starts where the picture
  is. Audio starts on FFmpeg's choice (the file's default); subtitles start
  off, except a forced track (flagged so, or named so: discs often only say
  "forcés" in the title) in the sound's language.
- **Subtitles are drawn into the frames** by the player, at the frame's
  time, so they are exactly in sync and cost the shell nothing. Text
  (SRT, ASS, WebVTT) is laid out by libass in the UI's font (Inter,
  installed in /usr/share/tvos/fonts), with the fonts the file carries;
  it may use the black bars below a wide film. Pictures (PGS, DVD, DVB)
  are scaled from the disc's frame onto the picture.

## Limits of this version

- Frames are copied by the CPU (decode, convert, copy, blend): fine at
  1080p, heavy at 2160p. The next step is putting the decoded frames on a
  KMS overlay plane (no copy, no conversion), with the UI on the primary
  plane.
- HDR video is converted to SDR without tone mapping (colours look flat);
  HDR output and tone mapping come with the plane path (libplacebo).
- Sound is always decoded to PCM (2, 6 or 8 channels as the output and
  its Surround setting allow). Bitstream passthrough (IEC 61937) to a
  receiver is not done yet, although audiod already reports which formats
  each device would take.
- Picture subtitle files (`.sup`, `.idx/.sub`) next to the video aren't
  read; picture subtitles inside the file are. No language preference
  yet (each title starts on its own defaults).
- The output keeps its channel count if the active device changes during
  playback; a device that can't take it plays nothing until the next title.
