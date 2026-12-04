# The manifest: app.toml

Every app is a folder with an `app.toml`. The shell reads it when it
starts; one that can't be read is listed in Settings > Apps with why.

```toml
id = "org.example.hello"
name = "Hello"
version = "0.1.0"
exec = "bin/hello"
args = []
color = "#6A4BC4"
mono = "He"
icon_file = "icon.png"
handles = ["hello", "https://example.com/watch"]
```

| Key | | |
|---|---|---|
| `id` | required | Unique on the system: lowercase letters, digits, dots and dashes, reverse domain style. An id already taken by an app in an earlier folder of `apps.toml` (a system app) is refused. |
| `name` | required | On the tile and in Settings > Apps. |
| `version` | required | Shown in Settings > Apps. |
| `exec` | required | The program. With a slash: a path inside the app's folder (`bin/hello`; never absolute, never `..`). Without: a program next to the shell (`/usr/bin`) or in `PATH`, for the system's apps. |
| `args` | | Its arguments. |
| `color` | required | The tile's colour, `#RRGGBB`. Also behind its cards on Home and on its launch screen. |
| `mono` | | Two letters on the tile when there's no icon; the name's first two by default. |
| `icon` | | One of the design system's icons by name (`folder`, `gear`, ...): for system apps. |
| `icon_file` | | A picture in the app's folder (PNG, JPEG, WebP) filling the tile, 16:9. |
| `handles` | | The [URIs](uri.md) it opens. |

Unknown keys are refused: a typo doesn't go unnoticed.

The program starts in the app's folder (its working directory), with
`TVOS_APP_ID` set. Its own data goes in `app.data_dir()`
(`/data/app-data/<id>`), made for it.

## Where Home shows it

`policy/apps.toml`'s `order` lists the apps shown first, in that order;
the others follow by name. The viewer can then move an app along Home's
row or take it off Home by holding OK on its tile; a new app goes at the
end of the row ([decision 0023](../decisions/0023-home-apps-arranged.md)).
All apps always lists every app.
