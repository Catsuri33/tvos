# Releasing an app: matte-package.toml

> **No longer installed** ([decision 0060](../decisions/0060-installing-apps.md)):
> the system installs signed OCI artifacts only. Publish a sandboxed app
> instead ([Publishing a sandboxed app](oci-publishing.md)). This page
> describes the old format, for the apps still released with it.

The App Store installs an app from its GitHub repository's latest release
([decision 0029](../decisions/0029-app-packages.md)), once a repository
lists it ([The repository](repository.md)). A release holds the package
and a `matte-package.toml` that describes it.
[Jellyfin](https://github.com/DimMarr/matte-jellyfin) is a complete example
(`tools/package.sh`, `.github/workflows/release.yml`, `matte-repo.toml`).

## The package

A `.tar.gz` holding, at its root, what goes into `/data/apps/<id>/`:

```
app.toml             id and version as in matte-package.toml, exec = "bin/<program>"
bin/<program>        built for the box: x86_64-unknown-linux-gnu
<files>              its banner and icon (app.toml), anything else it reads
```

- Folders and regular files only: no links. Files are installed 0644, or
  0755 when executable in the archive.
- `exec` must be a path inside the folder (`bin/...`): an installed app's
  program isn't in `/usr/bin`.
- The program may need no shared library but glibc's (`libc`, `libm`) and
  `libgcc_s`: the box has nothing else. `matte-app` loads fontconfig at run
  time for this; check with `objdump -p <program> | grep NEEDED`. Build on a
  glibc no newer than the box's (2.41): Ubuntu 24.04 is fine.
- At most 256 MiB, and 1 GiB unpacked.

```sh
cargo build --release --locked --target x86_64-unknown-linux-gnu
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -C <staging> -czf <name>.tar.gz app.toml bin <files>
sha256sum <name>.tar.gz
```

## matte-package.toml

Published in the same release, under that exact name:

```toml
format = 1
id = "org.example.movies"          # as in app.toml and the repository
version = "1.2.0"                  # as in app.toml

[[packages]]
arch = "x86_64"                    # Rust's name for it: x86_64, aarch64...
file = "movies-1.2.0-x86_64-linux-gnu.tar.gz"   # an asset of this release
size = 5341021                     # bytes
sha256 = "…"                       # 64 hex digits
```

Unknown keys are refused. `file` is a file name, never a path or a URL:
the App Store downloads it from the same release. A box takes the
`[[packages]]` of its own architecture, and says so if there is none.

## Releasing

Publish the package and `matte-package.toml` as assets of a GitHub
release. The App Store reads the latest one (or the latest prerelease, for
`channel = "prerelease"` in the repository): boxes see the new version as
soon as it is out, and say *Update available*. Never replace an asset of a
published release: boxes that already read its `matte-package.toml` would
refuse the new file.

## Trying it

`just run-desktop` installs into `target-data/apps`. Headless, the App
Store never uses the network: `index:<file>` reads a repository file from
disk, `installed:<id>@<version>`, `release:<id>@<version>` and
`busy:<id>@<percent>` fake what the shell and GitHub would say, and
`typed:<text>` adds a repository ([Testing](testing.md)).
