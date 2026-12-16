# 0066: Realtime streams: a game's picture as soon as it is decoded

**Decision.** `org.matte.player.v1.OpenStream` (decision 0040) takes three
more optional parameters, so an app can stream a game or a desktop from a
PC (Moonlight now, Kyber later) through the system player:

- `video_format`: `ivf` (the default), or raw `h264`, `hevc` (Annex B) or
  `av1` (low overhead OBUs). IVF carries VP9, AV1, H.264 and HEVC, by the
  fourcc of its header.
- `audio_format`: `adts` (the default, AAC) or `wav` (PCM S16LE, the header
  `org.matte.audio.v1` takes). A Moonlight or Kyber client decodes its Opus
  itself (libopus in its image, decision 0035) and writes PCM.
- `realtime`: the stream is made as it is watched.

A call without them reads as before. Progress events get `latency_us`, for
realtime streams only, and `dropped_frames` for realtime streams as for
positioned ones: older apps refuse fields they don't know.

**Why.** The stream path was made for a film an app demuxes itself. It probes
the format in full, decodes with frame threads, shows each picture at its
time on a clock the sound drives, and keeps 200 ms in the sound device. For
a film that is right: the picture must match the sound, and a few hundred
milliseconds of buffer cost nothing. For a game every one of those is
latency between the controller and the screen, and nothing has to match:
the PC sends a picture when it has drawn one.

**What realtime changes.**

- **Opening.** `probesize` 32, `analyzeduration` 1 µs (0 would mean FFmpeg's
  5 s): the format is given and the parameters are in the
  first packets, so looking further only waits for the stream. WAV packets
  are 1024 bytes (5 ms of 48 kHz stereo), not 4096.
- **Decoding.** `AV_CODEC_FLAG_LOW_DELAY` and slice threads only: a frame
  comes out as soon as its packet is in, none held back for reordering or by
  a frame thread. A game stream has no B-frames; one that has them comes out
  in the wrong order.
- **Showing.** Each video packet is timed by the monotonic clock when its
  bytes have all been read, and the time rides with it into its frame
  (`AV_CODEC_FLAG_COPY_OPAQUE`). The frame goes into the frame ring shared
  with the shell at that time, and the ring's clock is the monotonic clock itself
  (`Ring::set_realtime`, `Shared::ring_clock`). So the newest frame decoded
  is always due: the shell shows it at the next refresh and drops the older
  ones it never showed, with no change to `Ring::pick`. Frames are never
  skipped as late before conversion. Paused, the ring's clock stops, and
  nothing newer shows.
- **Sound.** 40 ms in the device, 30 ms decoded ahead and gathered in 5 ms
  chunks. Beyond 30 ms the oldest sound goes: when the app's clock runs ahead
  of the output's, or after a stall, it is heard as it comes rather than late
  from then on. The sound still runs the player's clock (the position), but
  it no longer holds the picture, and the picture no longer holds it.
- **Reading.** Video and sound are two pipes. The player read the source
  whose last frame was earliest, blocking on its pipe; raw video has no times
  of its own (made from a frame rate), and even with times it would wait on
  the sound pipe while a picture is in the other one. A realtime source is
  watched through a second, non-blocking descriptor of its pipe, and the
  player reads the one whose bytes are in (in the pipe, or already in
  FFmpeg's buffer), the one that waited longest first.
- **Progress** every second rather than every 10 s, with `latency_us`: the
  median, over the frames shown since the last report, of the time from a
  frame's bytes reaching the player to the refresh that shows it.

**Limits.**

- A raw format costs a frame: a parser knows a picture is whole only when
  the next one starts. IVF says each frame's length, so the frame is decoded
  as soon as its bytes are in; it is the one to use for latency. Likewise
  ADTS is split by a parser: WAV is the sound to use.
- FFmpeg's WAV demuxer reads 64 KiB as it opens, looking for S/PDIF data in
  PCM (340 ms of 48 kHz stereo): the stream starts once that much sound has
  come, then plays 30 ms behind, the rest dropped. Raw `s16le` has no such
  wait but makes packets of 16 KiB (85 ms), each waited for whole: worse
  for the whole stream than once at its start. An app avoids the wait by
  writing 64 KiB of silence first: what is more than 30 ms ahead is
  dropped (docs/apps/game-streaming.md).
- `fflags nobuffer` is not used: it drops the packets read while probing,
  the first of which holds the parameters and the first picture.
- `latency_us` starts when the player has read the bytes: the app's own
  work (network, reassembly, Opus) and the shell's copy into the named pipe
  (`apps/stream_pipes.rs`) are not in it. The copy is kept: it moves bytes
  as they come, and the player is handed the app's descriptors only if a
  measure shows it costs.
- The TV's own processing is outside the box: while a realtime stream
  plays, the TV is told it is a game, for its game mode (decision 0068).

**Not chosen.** Synchronising picture and sound by their times, as a film
does: the PC already sends them together, and a late picture is worse than a
few milliseconds between the two. A thread per source: the decode loop owns
the video source's frames until they are in the ring, and the readiness
check gets the same result without it.
