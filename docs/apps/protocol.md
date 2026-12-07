# Protocol

What `tvos-app` speaks with the shell, for whoever writes an app without
it. The types are in `tvos_ipc::app` (`src/lib/ipc/src/app.rs`);
`APP_PROTOCOL` is their version.

## File descriptors

The shell starts the program with:

- **fd 3**: one end of a Unix stream socket pair. One JSON document per
  line, both ways. The app sends `AppRequest`s, the shell `AppEvent`s; both
  are tagged with `type` (`{"type":"close"}`).
- **fd 4**: a memfd, the *surface*, `Welcome::surface_bytes` long (a
  2160p frame: pages are only allocated as they are written).

## Start

1. App: `{"type":"hello","protocol":1}`.
2. Shell: `{"type":"welcome","protocol":1,"app_id":...,"width":1920,"height":1080,"scale":1.0,"surface_bytes":...,"data_dir":...,"cache_dir":...,"preferences":{...}}`.
   Another protocol version: the shell answers, then closes.
3. Shell: `{"type":"open","uri":null}` and whatever else is due.

## Frames

The app draws `width` x `height` premultiplied RGBA pixels into the
surface (`stride` pixels per row), then sends
`{"type":"frame","width":1920,"height":1080,"stride":1920,"damage":[{"x":0,"y":0,"w":1920,"h":1080}]}`
with the rectangles that changed (everything, the first time). It
doesn't touch the surface again until `{"type":"frame-done"}`. On
`{"type":"resize",...}` it draws at the new size from the next frame on.

## The rest

Requests: `close`, `open-uri`, `play`, `publish`, `unpublish`, `notify`,
`text-input`, `system` (a `SystemRequest`, tagged `call`), and for
channel providers `publish-lineup`, `publish-guide`, `channel-resolved`,
`lineup-refreshed`. Events: `action`, `visible`, `preferences`,
`playback-progress`, `playback-ended`, `text-entered`, `system` (a
`SystemEvent`, tagged `news`), `stop`, and for channel providers
`resolve-channel` and `refresh-lineup` ([Live TV](live-tv.md)).

Fields added since protocol 1 came out are optional, so an app built
before them still speaks it: `play`'s `headers` (pairs of strings, left
out when there are none; never logged by the shell) and `text-input`'s
`layout` (`"text"`, the default, or `"address"`). An event the app doesn't
know (`playback-progress` came later too) is skipped, not an error: the
SDK reads on.

The shell gives up on an app that doesn't read what it sends within half
a second: it is killed.
