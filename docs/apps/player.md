# Video player

Apps play with the system's player: the same screen, controls, audio and
subtitle tracks, information panel, refresh rate and HDR switching as
everywhere on TV OS ([decisions 0003, 0004, 0013](../decisions/)). The app
says what to play; the player takes the screen until the viewer stops.

```rust
app.play(PlayRequest {
    url: "file:///run/media/sda1/Holidays.mkv".into(),  // anything FFmpeg reads
    title: "Holidays".into(),
    subtitle: "MOVIES · 2024".into(),
    start_ms: 0,        // where the viewer stopped last time
    headers: vec![],    // sent to a server with every request (below)
});
```

Only the app on screen can play. While the player is up the app gets
`Visible(false)`; Back (or Stop) ends playback and the app is on screen
again, with:

```rust
Event::PlaybackEnded(PlaybackResult {
    url,            // what was played
    position_ms,    // where it stopped
    duration_ms,    // the title's length; 0 for a stream
    finished,       // played to the end
    error,          // it couldn't play: why (the viewer was told already)
})
```

Home during playback stops it too: the app gets `PlaybackEnded`, then
`Stop` (Home stops every app).

While it plays, the app that asked also hears where it is, for a server
that keeps the viewer's place itself:

```rust
Event::PlaybackProgress(PlaybackProgress {
    url,            // what plays
    position_ms,
    duration_ms,    // 0 for a stream
    paused,         // just opened, or paused
})
```

It comes when the title has opened (the first, at `start_ms`), whenever
it starts or pauses, and every 10 s while it plays.

## From a server

`http://` and `https://` URLs are read by the player itself (FFmpeg has no
network of its own): by byte range, read ahead, reconnecting after a stall
([decision 0024](../decisions/0024-jellyfin.md)). Credentials go in
`headers`, sent with every request for the title, never in the URL: the
URL is logged and shown on the player's information panel, the headers
never are.

```rust
headers: vec![("Authorization".into(), format!("MediaBrowser Token=\"{token}\""))],
```

Jellyfin (`src/apps/jellyfin`) plays this way, and tells its server where
the viewer is from `PlaybackProgress` and `PlaybackEnded`.

## Resuming

Keep `position_ms` per title in the app's data folder and give it back as
`start_ms`: the player seeks there before it starts. Files does this
(`src/apps/files/src/progress.rs`): under 30 s nothing is kept, near the
end the title counts as watched, and what is kept is also its Continue
watching row on Home ([content](content.md)).
