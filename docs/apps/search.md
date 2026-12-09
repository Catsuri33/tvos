# Answering the search

The system has one search for the whole box
([decision 0047](../decisions/0047-search.md)). It finds an app by its name
and the titles it [publishes for Home](content.md) without the app doing
anything. An app with more titles than that (a server's library, files)
can answer it.

## Being a search provider

In the [manifest](manifest.md):

```toml
provides = ["search"]
```

Systems older than the search refuse a manifest that has it.

## Answering

```rust
Event::Search { id, query, limit } => {
    let handle = handle.clone();
    // From a thread if it takes a request; then, on the UI thread:
    handle.search_results(id, Ok(vec![ContentItem {
        id: "1003596".into(),
        title: "Avengers: Doomsday".into(),
        subtitle: "2026 · Film".into(),
        uri: "myapp://film/1003596".into(),          // opened on OK
        image: Some("/data/app-data/org.example/posters/1003596.jpg".into()),
        ..Default::default()
    }]));
}
```

- `query` is what the viewer typed, trimmed: accents and capitals as they
  were typed. Servers usually compare them their own way. To look through
  titles of your own, use `tvos_app::search`: `fold` both texts, then
  `matches` says how well one answers the other.
- Give the best first, `limit` at most: the rest is dropped.
- `uri` should be one the app itself [handles](uri.md). It gets
  `Event::Open(Some(uri))`.
- Items have the limits of [Home's](content.md#limits): texts of 500 bytes,
  pictures as absolute paths. An answer with one item over them is refused
  whole.
- Nothing found, nobody signed in: `Ok(vec![])`. `Err("no connection")` is
  for a failure the viewer should know of: the search shows it after the
  app's name ("Films: no connection").

## In time

- The app has 5 s. After that it is left out, and its answer ignored.
- The viewer types on: another `Search` comes, with another `id`. Only the
  last one needs an answer. Drop the requests made for the others.
- Pictures take time: answer without those the app doesn't have yet, and
  download them for the next time.

## Runs without a screen

An app that isn't open is started for the search *without a screen*: it gets
`Event::Search` instead of `Event::Open`, as
[channel providers](live-tv.md#runs-without-a-screen) do. It runs while the
search is on screen, then gets `Event::Stop`. What it loads once (a list, a
session) serves every letter typed. Keep its start light: don't fetch what
the screen would show before `Open`.

The viewer can take an app out of the search in Settings > Apps.
