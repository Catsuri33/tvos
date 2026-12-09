# 0024: Jellyfin

> Jellyfin is no longer a system app: it moved to its own repository,
> [DimMarr/tvos-jellyfin](https://github.com/DimMarr/tvos-jellyfin), and is
> installed from the App Store ([decisions 0028](0028-app-store-repositories.md) and [0029](0029-app-packages.md)).
> What follows still describes how it works; `src/apps/jellyfin` paths are
> its repository's `src/`.

## Decision

Jellyfin is a system app that browses a Jellyfin server and plays its
films and shows with the system's player.

- **The app** is `tvos-jellyfin` (`src/apps/jellyfin`), a process of its
  own drawing its own UI (decision 0022): the focus rules (`nav`), the
  server's API (`api`) and the saved session (`session`). It runs its
  requests on worker threads; an answer to a question that is no longer
  asked is dropped.
- **Direct play only.** The player gets the original file
  (`/Videos/<id>/stream?static=true`). What the box can't decode is
  refused with the player's usual message; nothing is transcoded.
- **`matte-http`** is the one HTTP client: `ureq` with rustls and the Mozilla
  roots compiled in. FFmpeg stays built without network and reads
  through our own AVIO (`tav_io`), with no protocol allowed behind it, so a
  playlist served as a film can't open local files or other hosts.
- **The stream** is read ahead by a thread (24 MiB ahead, 8 MiB kept
  behind) and reconnects where it was after a stall. Stopping cancels it at
  once, also while it waits for the network. It asks for byte ranges to
  seek, and a read that fails is an error, not the end of the film.
- **The token** travels in the `Authorization` header only, never in a
  URL: URIs are logged and shown in the information panel. The app hands
  it to the shell in `PlayRequest::headers`, which the shell passes to the
  player and never logs or shows; commands to the player are no longer
  logged, because they carry it. The session (`jellyfin.json` in the app's
  data folder) is mode 0600 and holds the token, never the password,
  which is typed on the system keyboard and only ever reaches the app.
  Signing out revokes the token on the server.
- **Addresses.** One typed without a scheme is tried with HTTPS first, then
  HTTP (8096 when no port was given), but HTTP only for a host of the home
  network: elsewhere, blocking HTTPS would be enough to be sent the
  password in the clear, so it takes a typed `http://`. HTTP is allowed,
  since most home servers have nothing else, and the sign-in page says
  "Not encrypted".
  The system keyboard offers its address keys (`.`, `:`, `/`, `_`) for it.
- **Signing in** is two steps, with the next thing to do focused. Where the
  server has Quick Connect on, "Use your phone" shows a code to enter there
  (asked about every 2 s, for 10 minutes at most) and nothing is typed on
  the TV; cancelled late, the session made for it is revoked. An address or
  a name that failed is corrected, not typed again; a local one on another
  port offers 8096. An address copied from a browser works as it is.
- **Several servers** are kept, each with its own sign-in (one user each).
  Changing server signs out of nothing, and one being added replaces the
  one in use only once it answers. Signing out and removing a server ask
  first, with Cancel focused: the app asks on a screen of its own, since
  an app has no system dialog to ask with.
- **The logo** is adapted from Jellyfin's (CC BY-SA 4.0, see
  `assets/apps/README.md`). It fills the app's tile (the manifest's
  `icon_file`, decision 0022) and heads the app's own screens.
- **Resuming** uses the server's position. The shell tells the app where
  playback is (`PlaybackProgress`: opened, played, paused, every 10 s) and
  where it stopped (`PlaybackEnded`); the app reports start, progress and
  stop to the server in order, from one thread. Until the player has
  reached the resume point, that point is what is reported, so stopping
  early doesn't lose the place. A title played to its end is reported at
  its full length and becomes watched.
- **Search** is the server's, so it finds titles not loaded yet. Its section
  has a bar that opens the system's keyboard; the films and shows found
  share one grid, best match first. It asks once the text is confirmed,
  since the keyboard covers the screen, and is forgotten when the app is
  opened again.
- **Memory.** Libraries load 100 items at a time as focus nears the end;
  posters load for what is on screen, decode under limits and 80 are kept.

## Not done

Transcoding, searching episodes or people, server discovery, several users of one server,
external subtitle files, music and live TV, choosing between versions of a
film, next-episode autoplay. HTTPS certificates are checked against the
box's clock, which the network sets (decision 0035): until it has, a box whose
clock is wrong can only use HTTP. A certificate signed by a private authority
is refused. Either way the app says the certificate isn't accepted, and doesn't advise
typing `http://`.

**Next up on Home.** The server's Next up list (the next episode of each
show being watched) is published as Home's Up next row (decision 0022),
ten cards at most, each episode's still kept in the app's data folder for
Home to read. It is fetched again when the app starts signed in, after
signing in and a few seconds after playback stops (the server has then
heard where it stopped); signing out takes it off Home. A card opens
`jellyfin://item/<id>`, which plays the episode from where it was left.
