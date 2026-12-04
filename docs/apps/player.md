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

## Resuming

Keep `position_ms` per title in the app's data folder and give it back as
`start_ms`: the player seeks there before it starts. Files does this
(`src/apps/files/src/progress.rs`): under 30 s nothing is kept, near the
end the title counts as watched, and what is kept is also its Continue
watching row on Home ([content](content.md)).
