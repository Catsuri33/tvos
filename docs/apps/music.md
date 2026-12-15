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
    index,          // which piece: its place in `items`, then in those added
    id,             // its `id`, as the app gave it
    position_ms,
    duration_ms,    // 0 when unknown
    paused,
    shuffle,
    repeat,
})
Event::Music(MusicEvent::Like { index, id, on })   // the viewer pressed its heart
Event::Music(MusicEvent::NearEnd { index, id })    // the last piece started
Event::Music(MusicEvent::Ended { error })          // over; why, if it failed
```

`Progress` comes when a piece opens, when it starts or pauses, every 10 s
while it plays, and when the app comes back on screen while it plays.
`Ended` comes once: the queue ended, the viewer stopped it, or something
else plays. `NearEnd` lets a radio or a mix add what comes next.

### Driving the queue

After `play_music`, the app can still drive the music it started, while it
is the music on ([decision 0063](../decisions/0063-music-apps.md)):

```rust
app.music_control(NowPlayingCommand::Pause);           // its own buttons
app.music_control(NowPlayingCommand::Jump { index: 4 }); // a place in the items
app.music_add(more, true);   // "Play next" (true) or "Add to queue" (false)
app.music_change(MusicChange {
    index: 4,
    lyrics: Some(lrc),       // fetched when the piece started
    liked: Some(true),       // after the viewer liked it elsewhere
    ..Default::default()
});
```

A piece added takes the next place in the items, wherever it plays: an
index never changes. `MusicRequest` also takes `shuffle`, `repeat` and
`from` ("Road Trip": "Playing from Road Trip" over the title), and each
`MusicItem` an `id`, `explicit` (an E badge), `liked` (a heart, full or
empty; none: no heart) and `section` (a heading in the Queue panel where
it changes: "Next in queue", "Next from Road Trip").

### Off screen

A sandboxed app that listens to its music's events (`music_events`) keeps
running without a screen while its queue plays: Back and Home don't stop
it. It can control, add and change, and tell its server what was played.
Opened again, it comes back where it was. Once the music is over it hears
`ended`, then `Stop`. An app that doesn't listen is stopped as before; the
music goes on without it.

## Sandboxed apps

`org.matte.music.v1`, when the manifest's `min_api` has `"music": 1`
(`"music": 2` for `Control`, `Add`, `Change` and the fields after
`duration_ms`):

```rust
app.play_music(&music::Play {
    items: vec![music::Item {
        url: "https://example.org/album/1.flac".into(),
        title: Some("Harbour Lights".into()),
        cover: Some("/data/covers/1.jpg".into()),
        id: Some("a1b2".into()),             // given back in its events
        liked: Some(false),                  // a heart
        ..Default::default()
    }],
    headers: Some(vec![/* sent for every item */]),
    from: Some("Road Trip".into()),
    ..Default::default()
})?;
// Keep listening: the app goes on without a screen while its music plays.
for event in app.music_events()? { /* progress, like, near_end, ended */ }

app.music_control(&music::Control { kind: music::ControlKind::Next, ..ctl })?;
app.music_add(&music::Add { items: more, next: Some(true), headers: None })?;
app.music_change(&music::Change { index: 4, lyrics: Some(lrc), ..Default::default() })?;
```

`http` and `https` only. At most 500 items a call (2000 in the queue), 64
covers (4 MiB each, under `/data` or `/cache`, copied when the call comes),
32 KiB of lyrics a piece, and 64 KiB for the whole call. The first event of
`music_events` says where the app's music is, if it plays.

## How its screen looks

The system draws the music's screen, whichever app plays; the app picks
how it is laid out and its colour, with `look` on `Play` and on
`now_playing` ([decision 0064](../decisions/0064-music-screen-look.md)):

```rust
look: Some(music::Look {
    layout: Some(music::Layout::Side),  // centered (the default) or side
    tint: Some("#1DB954".into()),       // the backdrop and what is on
}),
```

- `centered`: the cover in the middle, what plays at the bottom with the
  buttons.
- `side`: the cover at the left, what plays large at its right.
- `tint`: `#RRGGBB`, else the theme's colours.

The buttons, keys, panels, Home's pill and Quick settings' card are the
same in every app.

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
            liked: Some(false),         // a heart; `explicit`, `id`, `section` too
            ..Default::default()        // `url` and `headers` are unused
        },
        queue: up_next,                 // the pieces in order, `item` at `index`
        index: 0,
        position_ms: 12_000,            // where it is now
        paused: false,
        shuffle: false,
        repeat: MusicRepeat::Off,
        can: MusicCan { previous: true, next: true, seek: true, ..Default::default() },
        from: "Road Trip".into(),       // "Playing from Road Trip"
        note: String::new(),            // a line for the viewer, in the warning colour
        buffering: false,               // loading: the spinner, the position held
        look: MusicLook::default(),     // its screen's layout and tint: below
    });
    app.now_playing_open();             // its screen, from the app's own button
}
```

- Send `now_playing` again **when something changes**: another piece,
  pause, a seek, shuffle or repeat. The system moves the position on by
  itself while it isn't paused.
- What `can` leaves out has no button, and its key does nothing.
- The first call must come from the app on screen; it ends any other
  music. Later calls may come from off screen.
- **It goes on without the screen**: when the app leaves the stack (Back
  on its first screen, Home), it keeps running without a screen while its
  music plays ([decision 0063](../decisions/0063-music-apps.md)), and comes
  back where it was when opened again. Once the music is over it hears
  `Stop`. `now_playing_clear()` ends the music; if the app stops, its music
  goes with it.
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
    // The viewer pressed the heart of the `index`th piece: it shows `on`
    // already.
    NowPlayingCommand::Like { index, id, on } => { /* ... */ }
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
