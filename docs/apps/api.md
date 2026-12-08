# System APIs of sandboxed apps (Varlink)

A sandboxed app reaches the system through Varlink interfaces, one Unix
socket each in `/run/tvos/` inside its container ([decision
0039](../decisions/0039-varlink-system-apis.md)). A permission it doesn't
have is a socket that isn't there. The system knows which app is calling
by the socket; an app never sends its id. The IDL files in
[`api/`](../../api) are the reference; `varlinkctl introspect
unix:/run/tvos/ui.sock org.tvos.ui.v1` prints one from inside an app.

Use [`tvos-sdk`](sdk-quickstart.md) rather than the protocol by hand.

| Socket | Interface | Who has it |
|---|---|---|
| `lifecycle.sock` | `org.tvos.lifecycle.v1` | every app |
| `ui.sock` | `org.tvos.ui.v1` | every app |
| `storage.sock` | `org.tvos.storage.v1` | `storage.shared.media:ro` / `:rw` |

The protocol: JSON objects ended by a NUL byte. File descriptors travel
with the message they belong to (`SCM_RIGHTS`). Bounds, per connection: a
message is at most 64 KiB and carries at most 4 fds. Past either, the
connection is closed. An `Events` call with `"more": true` turns its
connection into an event stream: make calls on another connection.

## org.tvos.lifecycle.v1

| Method | |
|---|---|
| `Ready()` | The first frame is coming. An update's first launch must call it within 15 s, or it is rolled back. |
| `Events()` (more) | `open` (with `uri`, or none for the start screen), `suspend`, `resume`, `stop` (save and exit). One stream per app. |
| `RequestQuit()` | Leave, as Back on the first screen. |
| `OpenUrl(uri)` | Open a link with whichever app handles it. |

## org.tvos.ui.v1

The app draws into its own buffers: memfds sized for the surface,
sealed with `F_SEAL_SHRINK | F_SEAL_GROW` (an unsealed one is refused), in
`rgba8888-premultiplied` (bytes R, G, B, A). The shell maps them
read-only and copies each committed frame at once, so `released` follows
each commit. `frame` comes once that frame is on screen (after the
display's refresh): draw one frame per `frame` event, and an app draws at
the refresh rate at most, not at all while the screen is off.

| Method | |
|---|---|
| `CreateSurface(width, height, format, scale_hint)` | One surface, at most 3840x2160. Smaller ones are scaled to the screen. |
| `AttachBuffer(surface, buffer_index, buffer_fd, offset, stride, width, height)` | Up to 3 buffers, once each. `stride` in bytes, `offset + stride * height` within the memfd. |
| `Commit(surface, buffer_index, damage)` | Show it. `damage` is the changed rectangles (empty: all). |
| `RequestText(title, max_length, secret)` | The system keyboard. The text comes back as a `text` event; keys never reach the app. |
| `Events()` (more) | `resize` (first), `frame` (draw now), `released` (buffer free again), `action` (`up`, `ok`, `back`, ...), `text`, `visible`. |

Errors are typed: `TooLarge`, `BadFormat`, `BadBuffer` (with the reason),
`NoSuchSurface`, `NoSuchBuffer`, `TooManyBuffers`, `Busy`.

## org.tvos.storage.v1

The viewer's drives, by opaque handles: never paths.

| Method | |
|---|---|
| `Locations()` | The root handles (`media`: the drives). |
| `List(handle, offset)` | Up to 1000 entries (files and folders; links aren't shown), and whether there are more. |
| `Open(handle, write)` | The file's fd comes with the reply. `write` needs `:rw`. |
| `Create(directory, name)` | A new file (`:rw`), its fd with the reply. |

## Not in v1

The video player, content for Home, notifications, live TV providers and
the system API of the old protocol (`docs/apps/protocol.md`) have no
Varlink interface yet. Apps that need them (Jellyfin) stay on the old
system until they do.
