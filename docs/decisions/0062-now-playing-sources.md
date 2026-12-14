# 0062: Music an app plays itself, on the system's music screens

**Decision.** The music player's screens (decision 0061) are split from
what plays the music. They show a **source**: the shell's queue, which the
player plays (`play_music`, `org.matte.music.v1`), or **an app that plays
its own music** and says what is on (`now_playing`,
`org.matte.nowplaying.v1`). The viewer gets one music screen, one Home
pill, one Quick settings card and the same keys, whoever plays.

## Why

- A music service whose sound the app makes itself (Encore and Spotify's
  Soloist, decision 0041) can't hand the player a queue of URLs. It drew
  its own Now Playing screen, which looked and worked unlike the system's,
  and the media keys, Home and Quick settings knew nothing of it.
- An app that streams files (a Jellyfin library's music) needs the player
  and the queue: `org.matte.music.v1` is still for that. The split lets
  both kinds show the same screens.

| The app has | It uses | Who keeps the queue | After the app is left |
|---|---|---|---|
| URLs of music files or streams | `org.matte.music.v1` (0061) | the shell | goes on |
| sound it makes itself | `org.matte.audio.v1` (0041) for the sound, `org.matte.nowplaying.v1` for the screens | the app | ends with the app |

## In the shell

- `MusicSource::Queue` (decision 0061's queue) or `MusicSource::App`. The
  screens read a `NowPlayingView` of it: the queue in order, shuffle,
  repeat, and what the viewer can ask (`Can`). Buttons, media keys, seeking
  and the lyrics' lines go through `music_control`: the queue does what it
  did, an app gets a command.
- For an app's music the player plays no title: `player.now`,
  `player.state` and the position say what the screens show. The app says
  where the piece was when it called `Set`; the shell moves it on by itself
  while it isn't paused (4 times a second, only while a screen shows it),
  so `Set` is sent when something changes, not every second.
- A command is shown at once (paused, the playhead where the viewer took
  it, shuffle and repeat); the app's next `Set` says how it really is.
- What `Can` leaves out isn't shown and its keys do nothing. Info isn't
  offered: the player knows nothing of the title. About is the tags the
  app gave; Lyrics, when it gave some (plain, or timed LRC).

## Whose it is, and when it ends

- **The app on top's.** A `Set` from an app that isn't on screen is
  ignored. The first `Set` ends any other music, and anything that plays
  then ends it: a video, a channel, the shell's queue, another app's own
  sound. The app hears `stop`.
- **Its own audio stream goes with it.** A stream from the app whose music
  is shown neither ends it nor is refused while its screen is up.
- **It ends with the app.** Apps run only while on screen (decision 0022):
  when the app leaves the top (Back on its first screen, Home, another
  app), its music and its screens go. The viewer may leave the music's
  screen, back to the app, without ending it. `Clear` ends it without a
  command back.
- **After `stop`, the app's `Set`s wait for the viewer.** A `Set` the app
  sent before it heard `stop` may come after it: until the viewer acts in
  the app again (a key) or the app sends `Clear`, its `Set`s are ignored,
  so stopped music doesn't come back nor end what plays since. An app
  sends no `Set` after `stop` until the viewer plays again.

## For apps

- Native apps: `App::now_playing(NowPlayingState)`, `now_playing_open`,
  `now_playing_clear`, and `Event::NowPlaying(NowPlayingCommand)`, when
  `Welcome::features` has `"now-playing"`.
- Sandboxed apps: `/run/matte/nowplaying.sock`, `org.matte.nowplaying.v1`,
  when `min_api` names `"nowplaying"`. `Set`, `Open`, `Clear`, and
  `Commands` (more): `play`, `pause`, `next`, `previous`, `seek`, `jump`,
  `shuffle`, `repeat` (the mode to go to), `stop`. Decision 0040's rules:
  the cover of the piece on is copied when the call comes (the queue's list
  shows names only), 500 pieces and 32 KiB of lyrics at most, in a message
  of 64 KiB. An app with every shell API now has 8 sockets from appd: the
  most a message carries.
- Like `music.v1`, a call while the app isn't on screen is ignored rather
  than refused: the shell can't answer it from the socket's thread.

## Not now

- **Music after leaving the app.** It needs apps that run in the
  background, still decision 0041's "Not now". The source keeps the
  screens apart from the app's life, so it won't change them.
- An action of the app's own on the screen (Spotify's Like): the app keeps
  it on its own screen for now.
