# Music player

Apps play music with the system's player: a queue, with its own screen
([decision 0061](../decisions/0061-music-player.md)). Use it for music
files and streams; use [`play`](player.md) for a film, and an
[audio stream](audio.md) for sound the app makes itself.

```rust
if app.has_feature(matte_app::MUSIC_FEATURE) {
    app.play_music(MusicRequest {
        items: vec![
            MusicItem {
                url: "https://example.org/album/1.flac".into(),
                tags: MusicTags {
                    title: "Harbour Lights".into(),
                    artists: vec!["Mara Quist".into()],
                    album: "Copper Coast".into(),
                    track: Some(1),
                    ..Default::default()
                },
                cover: Some(path),      // square; a file in the app's data folder
                headers: vec![],        // sent to the server with every request
                duration_ms: 214_000,   // for the queue's list, until it plays
            },
            // ...
        ],
        start: 0,       // the one it starts with
        start_ms: 0,    // and where in it
    });
}
```

- `url` is `file:///…`, `http(s)://…`, or an audio CD's track,
  `cdda:///dev/sr0?track=3` (`matte_cdda::Location` makes these).
- Every tag is optional. What the app leaves out comes from the file's own
  tags, the cover too. 2000 pieces at most.
- The player takes the screen, in place of whatever plays. Only the app on
  screen can ask.
- **The music goes on** when the viewer leaves the player, and when the app
  is closed. The app doesn't need to run for the next piece to play.
- Credentials go in `headers`, never in the URL: the URL is logged and
  shown on the Info panel, the headers never are.

While the app runs, it hears how it goes:

```rust
Event::Music(MusicEvent::Progress {
    index,          // which piece, its place in `items`
    position_ms,
    duration_ms,    // 0 when unknown
    paused,
})
Event::Music(MusicEvent::Ended { error })   // over; why, if it failed
```

`Progress` comes when a piece opens, when it starts or pauses, and every
10 s while it plays. `Ended` comes once: the queue ended, the viewer stopped
it, or something else plays.

## Sandboxed apps

`org.matte.music.v1`, when the manifest's `min_api` has `"music": 1`:

```rust
app.play_music(&music::Play {
    items: vec![music::Item {
        url: "https://example.org/album/1.flac".into(),
        title: Some("Harbour Lights".into()),
        cover: Some("/data/covers/1.jpg".into()),
        ..Default::default()
    }],
    headers: Some(vec![/* sent for every item */]),
    ..Default::default()
})?;
for event in app.music_events()? { /* progress, then ended */ }
```

`http` and `https` only. At most 500 items, 64 covers (4 MiB each, under
`/data` or `/cache`, copied when the call comes), and 64 KiB for the whole
call.

## Music the app plays itself

An app that makes the sound itself (a music service's own player, through
an [audio stream](audio.md)) shows it on the same screens: the player's
screen, Home's pill, Quick settings' card, and the media keys
([decision 0062](../decisions/0062-now-playing-sources.md)). The app plays;
the system shows what it says and sends back what the viewer asks.

```rust
if app.has_feature(matte_app::NOW_PLAYING_FEATURE) {
    app.now_playing(NowPlayingState {
        item: MusicItem {
            tags: MusicTags {
                title: "Harbour Lights".into(),
                artists: vec!["Mara Quist".into()],
                album: "Copper Coast".into(),
                lyrics: lrc,            // plain, or timed LRC: the Lyrics button
                ..Default::default()
            },
            cover: Some(path),          // square; a file in the app's data folder
            duration_ms: 214_000,
            ..Default::default()        // `url` and `headers` are unused
        },
        queue: up_next,                 // the pieces in order, `item` at `index`
        index: 0,
        position_ms: 12_000,            // where it is now
        paused: false,
        shuffle: false,
        repeat: MusicRepeat::Off,
        can: MusicCan { previous: true, next: true, seek: true, ..Default::default() },
    });
    app.now_playing_open();             // its screen, from the app's own button
}
```

- Send `now_playing` again **when something changes**: another piece,
  pause, a seek, shuffle or repeat. The system moves the position on by
  itself while it isn't paused.
- What `can` leaves out has no button, and its key does nothing.
- Only the app on screen can call it. The first call ends any other music.
- **It ends with the app**: when the app leaves the top (Back on its first
  screen, Home, another app). The viewer can go back from the music's
  screen to the app and the music goes on. `now_playing_clear()` ends it.
- The app's own audio stream doesn't end it, and may start while its
  screen is up.

What the viewer asks comes as an event. Do it, then send `now_playing`:

```rust
Event::NowPlaying(c) => match c {
    NowPlayingCommand::Play | NowPlayingCommand::Pause => { /* ... */ }
    NowPlayingCommand::Next | NowPlayingCommand::Previous => { /* ... */ }
    NowPlayingCommand::Seek { position_ms } => { /* ... */ }
    NowPlayingCommand::Jump { index } => { /* its place in `queue` */ }
    NowPlayingCommand::Shuffle { on } => { /* ... */ }
    NowPlayingCommand::Repeat { mode } => { /* the mode to go to */ }
    // The viewer stopped it, or something else plays: stop playing. Its
    // screens are gone already.
    NowPlayingCommand::Stop => { /* ... */ }
}
```

Sandboxed apps: `org.matte.nowplaying.v1`, when the manifest's `min_api`
has `"nowplaying": 1`:

```rust
app.now_playing(&nowplaying::Set {
    item: nowplaying::Item {
        title: Some("Harbour Lights".into()),
        cover: Some("/cache/covers/1.jpg".into()),
        duration_ms: Some(214_000),
        ..Default::default()
    },
    position_ms: Some(12_000),
    paused: false,
    can: nowplaying::Can { next: true, seek: true, ..Default::default() },
    ..Default::default()
})?;
app.now_playing_open()?;
for command in app.now_playing_commands()? { /* play, pause, next, ... */ }
```

The cover of the piece on is copied when the call comes (the queue's list
shows names only). At most 500 pieces in `queue` and 32 KiB of lyrics, in a
call of 64 KiB: send the pieces around the one on, not a whole library.
