# The Catalogue

The Catalogue installs, updates and removes the apps the system doesn't
come with ([decision 0028](../decisions/0028-app-catalogue.md)). It offers
the apps of `policy/catalog.toml`, each at one release.
[Jellyfin](https://github.com/DimMarr/tvos-jellyfin) is one, and its
repository is a complete example of what follows.

## The package

A `.tar.gz` holding, at its root, what goes into `/data/apps/<id>/`:

```
app.toml             id and version as in catalog.toml, exec = "bin/<program>"
bin/<program>        built for the box: x86_64-unknown-linux-gnu
<files>              its tile's picture (icon_file), anything else it reads
```

- Folders and regular files only: no links. Files are installed 0644, or
  0755 when executable in the archive.
- `exec` must be a path inside the folder (`bin/...`): an installed app's
  program isn't in `/usr/bin`.
- The program may need no shared library but glibc's (`libc`, `libm`) and
  `libgcc_s`: the box has nothing else. `tvos-app` loads fontconfig at run
  time for this; check with `objdump -p <program> | grep NEEDED`. Build on a
  glibc no newer than the box's (2.41): Ubuntu 24.04 is fine.

```sh
cargo build --release --locked --target x86_64-unknown-linux-gnu
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -C <staging> -czf <name>.tar.gz app.toml bin <files>
sha256sum <name>.tar.gz
```

## Releasing it

Publish the package where it stays: a GitHub release asset is the usual
place (`https://github.com/<you>/<app>/releases/download/v<version>/...`).
Never replace an asset once its entry is in `catalog.toml`: the SHA-256
would no longer match, and the Catalogue refuses it.

## Getting it into the Catalogue

A pull request adding (or bumping) its entry in `policy/catalog.toml`:

```toml
[[app]]
id = "org.example.movies"        # as in its app.toml
name = "Movies"
summary = "One line, under the name"
description = "A paragraph on its page."
publisher = "Example"
homepage = "github.com/example/movies"
license = "GPL-3.0-or-later"
version = "1.2.0"                # as in its app.toml
url = "https://github.com/example/movies/releases/download/v1.2.0/movies-1.2.0-x86_64-linux-gnu.tar.gz"
sha256 = "…"                     # 64 lowercase hex digits
size = 5341021                   # bytes
color = "#336699"                # the tile shown before it is installed
mono = "Mo"
icon = "film"                    # optional: film, tv, music, photos, gamepad, folder, search
```

The box offers the new version from the next system version on.

## Trying it

`just run-desktop` installs into `target-data/apps`. Headless, the
Catalogue never downloads: `installed:<id>@<version>` and `busy:<id>` fake
what the shell would say ([Testing](testing.md)).
