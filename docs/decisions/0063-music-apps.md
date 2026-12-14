# 0063: An app's music goes on without its screen, and apps drive it fully

**Decision.** The app whose music plays **keeps running without a
screen** while its music plays, one app at a time. And the two music APIs
give apps what a music service needs:

- `org.matte.music.v1` (level 2): control the queue after `Play`, add to
  it, tell more of a piece; events with the app's ids;
- both APIs: a heart, an explicit mark, what the music is played from and
  headings in the queue;
- `org.matte.nowplaying.v1`: a line for the viewer, and that the music is
  loading.

## Why

Decision 0062 put an app's music on the system's screens. Two music apps
then needed more:

- **Encore** (Spotify, decision 0041) makes its sound itself. Under
  decision 0022, leaving it stopped the music: a music service that only
  plays while its screen is up isn't one. Spotify also has a heart, an
  explicit mark, "Playing from" and a queue in two parts (the viewer's,
  then the playlist's).
- **Jellyfin's music** uses the system's queue. The music goes on once
  Jellyfin is left (decision 0061), but Jellyfin no longer hears of it, so
  it can't tell its server what was played. It also needs to pause, skip
  and add to the queue from its own pages ("Play next", "Add to queue",
  an instant mix), lyrics, and favourites.

## The app whose music plays keeps running

- **Which app.**
  - Music an app plays itself (`nowplaying`): always, since it makes the
    sound.
  - The shell's queue: its app, if it listens to its news
    (`org.matte.music.v1.Events`). A native app, or one that doesn't
    listen, is stopped as before, and the queue goes on without it.
- **When.** When it leaves the stack (Back on its first screen, Home,
  another app opened over the stack), it isn't stopped:
  - it is kept and told it isn't seen (`Visible`);
  - its frames aren't shown and it gets no keys;
  - it can still use `nowplaying`, `music`, `audio`, `notify` and
    `content`, and nothing else.
- **One at a time.** Another app's music ends the first app's music, and
  that app is stopped.
- **Back on screen.** Opened again (Home, a link), the same run comes back
  where it was, without starting again. An app whose queue plays hears
  where it is (a `progress`) when it comes back on screen, and first of
  all when it listens again.
- **The end.** The music ends when it plays out, the viewer stops it,
  something else plays (a video, a channel, other music), or the app says
  `Clear`. The app hears that first (`stop`, `ended`), then `Stop`, and
  has `stop_timeout_ms` to tell its server before it is killed.
- **If the app dies,** its own music ends with it. The shell's queue goes
  on without it.

This is a second exception to decision 0022's "nothing runs in the
background", after decision 0034's channel providers. Memory isn't at
risk: no video plays while the app's music does.

## `org.matte.music.v1`, level 2

`min_api` `"music": 2`. The interface is still `v1`, as its additions are
optional: level 1 apps work as before.

- **`Play`** takes `shuffle`, `repeat` and `from`.
- **`Control(kind, …)`** is the viewer's buttons, from the app's own:
  `play`, `pause`, `next`, `previous`, `seek`, `jump` (a place in the
  queue's items), `shuffle`, `repeat`, `stop`.
- **`Add(items, next)`** adds pieces right after the one on (`next`, in
  shuffle too) or at the end. They take the next places in the queue's
  items, so a piece's index never changes. That is the index of every
  event and call. A queue holds 2000 pieces at most; 500 come in one
  call.
- **`Change(index, lyrics, cover, liked)`** tells more of a piece after
  `Play`, such as lyrics fetched when it starts, instead of for 500
  pieces at once.
- **`Events`** carry the piece's `id` (the app's), shuffle and repeat. Two
  new events:
  - `like`: the viewer pressed the heart;
  - `near_end`: the last piece started and nothing plays after it, so the
    app may `Add` more (a radio, a mix).

  Calls from an app whose music isn't the one on are ignored, as calls
  from an app not on screen are (decision 0062).

## On both APIs

- `Item`:
  - `id`: given back with the piece's news;
  - `explicit`: an E badge;
  - `liked`: a heart, full or empty. Left out, there is no heart;
  - `section`: a heading shown in the Queue panel where it changes
    ("Next in queue", "Next from Road Trip").
- `from`: "Playing from …", above the title.
- Pressing the heart fills or empties it at once; the app hears `like`
  with the piece and the new state.
- `nowplaying` only:
  - `note` is a line for the viewer, in the warning colour ("Your key
    expires in 3 days");
  - `buffering` shows the loading spinner and holds the position.
  - `Set` from the app whose music is on is taken off screen too. Only the
    first `Set` must come from the app on screen.

## Not now

- An action of the app's own beyond the heart ("Go to album", "Start
  radio"): the app keeps it on its own screen.
- Removing or moving pieces of the queue, by the viewer or the app.
- Keeping a native app for its queue: native system apps (Files, Discs)
  don't need it.
