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
banner = "banner.png"
icon = "icon.png"
handles = ["hello", "https://example.com/watch"]
provides = ["live-tv"]
```

| Key | | |
|---|---|---|
| `id` | required | Unique on the system: lowercase letters, digits, dots and dashes, reverse domain style. An id already taken by an app in an earlier folder of `apps.toml` (a system app) is refused. |
| `name` | required | On the tile and in Settings > Apps. |
| `version` | required | Shown in Settings > Apps. |
| `exec` | required | The program. With a slash: a path inside the app's folder (`bin/hello`; never absolute, never `..`). Without: a program next to the shell (`/usr/bin`) or in `PATH`, for the system's apps. |
| `args` | | Its arguments. |
| `color` | required | The app's colour, `#RRGGBB`: behind its cards on Home and on its launch screen. |
| `banner` | required | Its banner: a 16:9 picture in the app's folder (PNG, JPEG, WebP) filling its tile on Home, in All apps and in the App Store. 1280x720 shows sharp on a 4K screen. |
| `icon` | required | Its icon: a square picture in the app's folder, beside its [toasts and notifications](notifications.md) and in Settings > Apps. 512x512 is plenty. |
| `mono` | | Two letters on its colour, on the tile, if the banner can't be shown; the name's first two by default. |
| `handles` | | The [URIs](uri.md) it opens. |
| `provides` | | What it offers the system: `"live-tv"`, live channels and their guide for Live TV ([Live TV](live-tv.md)); `"search"`, answers to the system's search ([Search](search.md)). One the system doesn't know is left out (systems before the search refuse the manifest). |

Unknown keys are refused: a typo doesn't go unnoticed. The system makes
each picture at the size it is drawn at, so any size works; it fills its
place, cut in the middle if its shape differs.

`icon_file`, the banner's old name, is still read as `banner`. An `icon`
naming one of the design system's icons (`icon = "film"`), as manifests
did before icons, is refused: it must be a picture.

The program starts in the app's folder (its working directory), with
`TVOS_APP_ID` set. Its own data goes in `app.data_dir()`
(`/data/app-data/<id>`), made for it.

## Where Home shows it

`policy/apps.toml`'s `order` lists the apps shown first, in that order;
the others follow by name. The viewer can then move an app along Home's
row or take it off Home by holding OK on its tile; a new app goes at the
end of the row ([decision 0023](../decisions/0023-home-apps-arranged.md)).
All apps always lists every app.
