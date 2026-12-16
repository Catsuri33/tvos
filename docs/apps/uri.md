# URIs

## Opening one

```rust
app.open_uri("tmdb://movie/1003596");
app.open_uri("settings:network");
```

The shell finds the app that handles it and opens it with
`Event::Open(Some(uri))`. An app already open is brought back (whatever was
opened over it closes) and gets the event again; otherwise it starts. No app
for it: the viewer is told, nothing opens.

Home's cards open their URI the same way.

## Handling some

In the [manifest](manifest.md):

```toml
handles = ["hello", "tmdb://movie", "https://www.example.com/watch"]
```

A pattern is `scheme`, `scheme://host` or `scheme://host/path`:

| Pattern | Matches | Doesn't match |
|---|---|---|
| `tmdb` | `tmdb://movie/1003596`, `tmdb://show/1396/1/1` | `http://x` |
| `tmdb://movie` | `tmdb://movie/1003596` | `tmdb://show/1396` |
| `https://example.com/watch` | `https://example.com/watch?v=3`, `https://user@Example.com:443/watch/x` | `https://example.com/watchlist` |
| `settings` | `settings:network` | |

Scheme and host ignore case; the path matches whole segments; query and
fragment don't count.

## When several apps handle it

1. `policy/apps.toml`, `[uri]`: the most specific pattern there that matches
   names the app (if that app handles the URI).
2. Else the app whose own matching pattern is the most specific.
3. Then a system app before an installed one, then the first by id.

## The system's

| URI | Opens |
|---|---|
| `file:///…` | Files: the file's folder on its drive, and plays it from where the viewer stopped. |
| `jellyfin://item/<id>` | Jellyfin, once installed from the App Store: plays that film or episode from where it was left (its Next up row on Home). |
| `tv://channel/<provider>/<channel>` | Live TV: plays that channel, Home's Live tab behind it (the shell opens them). `matte_live::uri` makes them. |
| `settings:` | Settings. `settings:network`, `display`, `sound`, `devices`, `accessibility`, `apps`, `system`, `diagnostics` open that category; `settings:setup` is the first setup, which the shell opens (decision 0045). |

`matte_app::uri` has `file_uri(path)` and `file_path(uri)` for `file://`
URIs with any character in them, and `Pattern` and `Uri` to match like the
shell does.
