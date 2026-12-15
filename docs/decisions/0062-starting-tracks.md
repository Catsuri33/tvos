# 0062: An app chooses the audio and subtitle track a title starts with

**Decision.** An app's `PlayRequest` (system and native apps) can say, besides
`url`:

- `audio_stream`: the file's own stream to play as sound first, by its index
  in the container, as FFmpeg numbers the streams. None: the player's own
  pick.
- `subtitle_stream`: a `SubtitleChoice`. `Auto` (the default): the player's
  own pick. `Off`: no subtitles, even a default or forced one. `Stream(n)`: a
  subtitle stream of the file, by its container index. `External(i)`: the
  `i`th of `PlayRequest::subtitles`.

Both are optional and absent from the wire when unset, so a request from before
them reads as before.

**Why.** A server knows what the viewer prefers (Jellyfin keeps an audio and a
subtitle language per user, and numbers a file's streams by their container
index): the app can say which track to start with. Until now it could only mark
a subtitle `default` among the ones at URLs of their own, and had no say about
the sound inside the file, so a film opened in its first language whatever the
viewer asked for. Choosing afterwards (Audio and Subtitles panels) would start
the wrong track first, with a seek and a blip of the wrong language.

**How.** The choice goes to the playback with the input
(`PlayerInput::start`, `StartTracks`), and is applied while the title opens:
the sound before its output is chosen (the stream's channels and format are
the ones played), the subtitles where the player picks its own, so nothing
is switched while playing and no seek is needed. A custom input applies
`audio_stream` to the source playing sound: the file's own sound when the app
gave only `subtitles`.

**Invalid choices.** An index that names no stream of that kind (a video
stream, a stream the file doesn't have, a subtitle file's id), or an
`External` place past the list, is not an error: the player's own pick plays,
as with `Auto`. `audio_stream` is ignored when `audio` is not empty: the
sound tracks are then the app's own and a stream of `url` isn't played.

**Sandboxed apps.** `org.matte.player.v1`'s `Play` takes three optional
integers, as varlink has no variants: `audio_stream`; `subtitle_stream` (a
container index, or -1 for no subtitles); `subtitle_external` (a place in
`subtitles`, read only without `subtitle_stream`). A number that can't be a
track (negative, out of range) is ignored like any other that names none. They
are newer than the interface, like `audio` and `skip` (decision 0052): a
system older than them answers `InvalidParameter`, the app calls again without
them, and the viewer picks the tracks in the player.
