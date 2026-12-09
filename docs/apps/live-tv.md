# Live TV: channel providers

Live TV (`matte.tv`) shows and plays the channels *channel providers*
publish: IPTV's playlists, and any app that says it is one
([decision 0034](../decisions/0034-live-tv.md)). The viewer sees them all
in one guide, with one player, favourites and Home's On now row.

## Being a provider

In the [manifest](manifest.md):

```toml
provides = ["live-tv"]
```

An app without it that publishes channels is refused (the shell's log says
so).

## Publishing

```rust
use matte_app::{ChannelSource, LiveChannel, LiveStream, Programme};

app.publish_lineup(vec![LiveChannel {
    id: "news24".into(),                     // stable: favourites keep it
    number: "2".into(),                      // listed by it; empty: by name, after
    name: "News 24".into(),
    logo: Some(format!("{}/logos/news24.png", app.data_dir().display())),
    groups: vec!["News".into()],             // Live TV's filters
    source: ChannelSource::Stream(LiveStream {
        url: "https://example.com/live/news24.ts".into(),
        headers: vec![("Authorization".into(), format!("Bearer {token}"))],
    }),
}]);

app.publish_guide("news24", vec![Programme {
    start: 1_765_135_800,                    // seconds since 1970, UTC
    end: 1_765_139_400,
    title: "News at Seven".into(),
    subtitle: "Evening edition".into(),      // the episode's own name
    description: "…".into(),
    categories: vec!["News".into()],
    episode: "S3 E12".into(),
    rating: "12".into(),
    image: None,                             // 16:9, an absolute path
}]);
```

- `publish_lineup` replaces everything the app published before. Channels
  no longer listed go, with their guides.
- `publish_guide` replaces one channel's guide. Publish the lineup first.
  Programmes that have ended, and those starting more than 7 days ahead,
  are dropped. Overlaps are cut where the next programme starts.
- The shell keeps them on the data partition, whether the app runs or not,
  until the app publishes again or is removed. The same again changes
  nothing.
- Logos and pictures are absolute paths the shell can read (PNG, JPEG,
  WebP): download them into the app's folder (`app.data_dir()`). A logo
  is drawn on a dark plate, fitted, never cut.

**Limits:** 3,000 channels, 2,000 programmes a channel, ids of 200 bytes,
texts of 500 bytes (descriptions 4,000). Streams are `http://` or
`https://`. A lineup over the limits, with a channel id twice, a relative
picture path or another kind of stream is refused whole, and Live TV keeps
what it had.

## Where a channel plays

A channel's `source` is either:

- `ChannelSource::Stream(LiveStream { url, headers })`: always there.
  Credentials go in `headers`, never in the URL, which is logged and shown
  in the player's Info panel.
- `ChannelSource::Resolve`: asked each time the channel is tuned to. Use
  it for a token that expires, or an address handed out at the last
  moment.

```rust
app.on_event(move |e| match e {
    Event::ResolveChannel { id, channel } => {
        // Answer within 10 s, from a thread if it takes a request.
        let r = fetch_stream(&channel);       // Result<LiveStream, String>
        handle.channel_resolved(id, r);       // Err: said to the viewer
    }
    _ => {}
});
```

What plays now is MPEG-TS over HTTP(S), as an endless stream: what IPTV
services, HDHomeRun and tvheadend serve, or HLS (its playlist's address,
whatever its extension; AES-128 segments are decrypted). DASH doesn't play.

## Publishing again

The app doesn't run in the background. The shell asks it to publish again
when Live TV opens and what it published is 12 hours old or more (or it
never published):

```rust
Event::RefreshLineup { id } => {
    // Fetch, publish_lineup, publish_guide…, then within 60 s:
    handle.lineup_refreshed(id, Ok(()));
}
```

Publish also whenever the app runs anyway (when the viewer opens it, or
signs in).

## Runs without a screen

For `ResolveChannel` and `RefreshLineup`, the shell starts the app if it
isn't running, *without a screen*. It is the same program, started the
same way, but it gets the event instead of `Event::Open`, and nothing it
draws is shown. Once it has answered, it gets `Event::Stop` as usual.
While it runs so, it may publish and answer, and nothing else: playing,
opening links or asking for text are ignored. Keep its start light: don't
fetch what the screen would show before `Open`.

If the viewer opens the app meanwhile, that run comes on screen and gets
`Event::Open`.

## What the viewer gets

- Live TV's guide, its filters (each provider when there are several,
  each of the channels' `groups`), favourites, On now.
- The system player: Channel +/− zap through the list the
  viewer tuned from, OK and Guide open a channel list over the picture,
  and the banner shows the channel, the programme and what is next.
  Play/Pause pauses a channel; from then on the box keeps it (in memory,
  or on disk where the box's policy says, up to 30 minutes), and Left and
  Right rewind and fast-forward in it; Right past the end, or Go to live,
  goes back to live. Providers have nothing to do for it.
- Home's On now row, with what is on the channels watched last.
- `tv://channel/<provider>/<channel>` links (`matte_live::uri`) open the
  channel in Live TV: from Home, or from the app itself with
  `app.open_uri`.

## For system apps

Live TV itself uses the [system API](system.md): `Watch`, `SetFavourite`,
`Preview`
and `RefreshLive`, and the `LiveTv` news. It reads what was published
with `matte_live::Store`.
