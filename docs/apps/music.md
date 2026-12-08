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
