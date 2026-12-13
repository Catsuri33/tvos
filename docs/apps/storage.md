# Storing data

Two system APIs keep an app's data, by key
([decision 0031](../decisions/0031-app-storage.md)):

- **LocalStorage**: what the app must keep, such as a sign-in, settings or
  where the viewer stopped. It survives restarts, reboots and updates,
  and goes only when the app is removed.
- **CacheStorage**: what the app can fetch or make again, such as posters,
  trickplay pictures or a page of a catalogue. The system takes values
  away when it needs the room, the least recently used first. Any value
  read back may be gone.

```rust
let local = app.local_storage();
local.set("server", "https://nas:8096")?;
local.set_json("session", &Session { user, token })?;
let session: Option<Session> = local.get_json("session")?;

let cache = app.cache_storage();
if cache.get("poster/1234")?.is_none() {
    // A download, written as it comes, without holding it in memory.
    cache.set_from("poster/1234", &mut response.into_reader())?;
}
```

Both have the same methods:

| Method | What it does |
|---|---|
| `set(key, value)` | Give `key` this value (bytes or text), replacing any before |
| `set_json(key, &value)` | The same, written as JSON |
| `set_from(key, &mut reader)` | The same, from a reader (a download, a large file) |
| `get(key)`, `get_string(key)`, `get_json::<T>(key)` | The value, or `None` |
| `open(key)` | The value as a `File`, to read bit by bit |
| `path(key)` | Where the value is, for the system to read (below) |
| `contains(key)`, `remove(key)`, `keys()`, `clear()`, `size()` | What their names say |

Every call returns an `io::Result`: the disk can be full, and a value that
isn't text or JSON when read as such is an error. A key is any non-empty
text: `poster/1234` and `page?sort=name` are fine. It can be about 80
characters long (240 bytes once escaped).

**Written whole.** A value is replaced all at once. A reader sees the old
value or the new one, never half of it, even if the app dies while it
writes or the system empties the cache meanwhile. A LocalStorage write
is on the disk when `set` returns. A CacheStorage write isn't flushed to
the disk, so it is quicker; a power cut may lose it.

**Calls touch the disk.** Small values are quick enough for the UI thread.
Downloads and large values go on a thread, as everything slow does: both
stores are `Clone + Send`.

## Values the system reads

The player's About poster and trickplay pictures, and Home's pictures, are
paths ([player](player.md), [content](content.md)). Keep them in a store
and hand over `path(key)`:

```rust
cache.set_from("trickplay/1234/0", &mut sheet)?;
let tile = TrickplayImage {
    start_ms: 0,
    path: cache.path("trickplay/1234/0")?.unwrap().to_string_lossy().into(),
    crop: Some([0, 0, 320, 180]),
};
```

Reading `path` marks a cache value as just used. Something the system shows
can still be taken away later, and then the system shows nothing for it
(the player skips a missing trickplay picture). A picture Home must keep
showing while the app isn't running belongs in LocalStorage.

## When the cache is emptied

The shell looks at startup and then every 5 minutes (`policy/apps.toml`,
`[cache]`):

- An app whose cache holds more than its share (1 GiB) loses its own least
  recently used values until it fits.
- When the data partition has less than 512 MiB free, every app's cache
  loses its least recently used values until 1 GiB is free.

"Used" means written, or read with `get`, `open` or `path`. LocalStorage
is never touched by the system. Removing an app removes both of its stores.

## What the viewer can do

Settings > Apps > the app shows what it takes on the disk: the app
itself, its local storage (the whole data folder, LocalStorage and the
app's own files in it) and its cache. Two buttons empty them:

- **Clear cache** empties CacheStorage, as the system would.
- **Clear local storage** empties the whole data folder after a second OK:
  the app starts again as if just installed, signed out.

Neither is offered while the app is open (under Settings): it would find
its files gone under it. A sandboxed app can also be **uninstalled**
there, after a second OK, open or not (it is stopped first), with both of
its stores ([decision 0060](../decisions/0060-installing-apps.md)). An app must therefore cope with an empty store at
start, as it does on its first run.

## Where they are

LocalStorage is `local-storage/` in the app's data folder
(`app.data_dir()`, `/data/app-data/<id>`). CacheStorage is
`/data/app-cache/<id>`. Each value is a file named after its key. The rest
of `app.data_dir()` is still the app's to use as it likes, and is kept
like LocalStorage. A headless run ([testing](testing.md)) keeps its cache
next to its data folder: `<data>-cache`.
