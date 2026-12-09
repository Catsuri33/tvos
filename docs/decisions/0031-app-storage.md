# 0031: LocalStorage and CacheStorage

**Decision.** Apps keep data through two system APIs, values by key
(`matte-storage`, `src/lib/storage`; in the SDK `app.local_storage()` and
`app.cache_storage()`, [docs/apps/storage.md](../apps/storage.md)):

- **LocalStorage** (`/data/app-data/<id>/local-storage`): kept until the
  app is removed. Every write is flushed to the disk (the file, then its
  folder) before it returns.
- **CacheStorage** (`/data/app-cache/<id>`): the system may take any value
  away. Writes aren't flushed; reads mark a value as used.

Both write a value whole: into a file of its own, then renamed over the
old one. A reader, a crash or the system emptying the cache never sees
half a value. Each value is one file, named after its key (letters,
digits, `-`, `_` and `.` as they are, other bytes `%XX`), so a value the
system reads (a poster, trickplay pictures) is handed over by its path.

**Emptying the cache.** The shell (`src/bin/shell/src/apps/cache.rs`)
looks on a thread of its own at startup and every `check_secs`. Values are
taken least recently used first, with recency read from the file's
modification time, which a read updates. They go in two cases:

- an app's cache holds more than `max_per_app_mb`: that app's values;
- the data partition has less than `min_free_mb` free: every app's values,
  until `target_free_mb` is free.

The numbers are in `policy/apps.toml`, `[cache]`: 1 GiB an app, emptied
below 512 MiB free until 1 GiB is. Writes an app left half done (it died
during one) are cleared after an hour. LocalStorage is never touched.
Removing an app (the App Store) removes both stores.

**The viewer's say.** Settings > Apps opens a page per app: what it is
(version, where it comes from, its id, the links it opens, its rows on
Home) and what it takes on the disk (the app, its local storage, its
cache, the total), measured on a thread. Clear cache empties its cache.
Clear local storage empties its whole data folder, the app's own files
with its LocalStorage, and asks for a second OK first. Neither is offered
while the app is open.

The shell tells the app where its cache is (`Welcome::cache_dir`). From a
shell older than this, the SDK works it out from `data_dir`.

**What stays as it was.** `app.data_dir()` is still the app's own folder,
kept like LocalStorage: apps that wrote their own files there keep working.
Apps aren't confined to their folders yet (decision 0022): these APIs are
where data belongs, not a wall.

**Why.** Apps were storing everything in `data_dir`. That includes what
they can fetch again: Jellyfin's posters, and soon trickplay sheets that
run to tens of megabytes a title. The system couldn't tell that data
from a sign-in, so it could never make room on a small USB stick. Two
stores with different promises let it make room without losing anything
that matters. A key-value API with whole writes saves each app from
writing its own temp-file-and-rename code, and from getting it wrong.
Files rather than a database keep large values (pictures) cheap to
stream in and to hand to the system by path.
