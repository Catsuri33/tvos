# Content for Home

Apps put titles on Home by publishing *channels*. The shell keeps them
(`/data/content/<app id>.json`), so Home shows them whether the app runs
or not, until the app replaces or removes them.

```rust
app.publish(Channel {
    id: "continue".into(),                  // unique within the app
    kind: ChannelKind::ContinueWatching,
    title: "Continue watching".into(),
    items: vec![ContentItem {
        id: "holidays".into(),
        title: "Holidays".into(),
        subtitle: "MOVIES".into(),
        uri: "file:///run/media/sda1/Holidays.mkv".into(),   // opened on OK
        image: Some("/data/app-data/org.example/posters/holidays.jpg".into()),
        progress: Some(0.4),
        ..Default::default()
    }],
});
app.unpublish("continue");
```

Publishing the same channel id again replaces it; the same content again
changes nothing.

## Kinds

| `ChannelKind` | On Home |
|---|---|
| `Featured` | Full screen, in turn with the other featured titles, before the system's stand-ins ([decision 0016](../decisions/0016-home-featured.md)). Each item needs `featured`. Its Watch button opens the item's `uri`. |
| `ContinueWatching` | The first rows under the apps. `progress` draws a bar. |
| `UpNext` | Next. |
| `Trending` | Then. |
| `Other` | Last, under its `title`. |

Within a kind, rows follow the apps' order on Home; an app the viewer took
off Home shows none (decision 0023). Down from the apps
scrolls the rows up; OK on a card opens its `uri` with the app that
handles it ([URIs](uri.md)): usually the app itself, which gets
`Event::Open(Some(uri))`.

## Items

- `title`, `subtitle`: under the card (on it, when there's no picture).
- `image`: a 16:9 picture, an absolute path the shell can read (PNG, JPEG,
  WebP): in the app's data folder or its own folder. Without one the card
  shows the title on the app's colour.
- `progress`: 0 to 1.
- `featured` (`FeaturedDetails`): `kind` ("movie" or "series"), `year`,
  `genres`, `runtime_min` or `seasons`, `rating`, `overview`, `backdrop`
  (absolute path, full screen) and `logo` (the title as a picture with a
  transparent background).

## Limits

At most 8 channels per app and 40 items per channel; texts of 500 bytes.
A channel over the limits, with a relative picture path or a featured item
without its details is refused (the shell's log says why) and Home keeps
what it had.
