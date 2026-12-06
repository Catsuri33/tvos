# 0028: A minimal system, and a Catalogue for the rest

**Decision.** The system comes with what every box needs: Files, Settings
and the Catalogue. Every other app lives in its own repository, with its
own releases, and the viewer installs the ones they want from the
Catalogue, a system app (`src/apps/catalog`). Jellyfin is the first: it
moved out of this repository to
[DimMarr/tvos-jellyfin](https://github.com/DimMarr/tvos-jellyfin).

**What it offers is `policy/catalog.toml`.** Each entry pins one release of
an app: its package's URL (HTTPS), size and SHA-256, its id and version,
and what to show before it is installed (name, summary, description,
publisher, licence, tile). The file is on the read-only root, so what can
be installed on a box is what that version of TV OS names: a new version of
an app comes with a new version of the system, like a fix to a system app.
There is no remote index to trust, and nothing to sign yet; HTTPS and the
pinned hash are the whole chain.

**A package** is a tar.gz with the app's folder at its root (`app.toml`,
its program, its files): what goes into `/data/apps/<id>`
([docs/apps/catalog.md](../apps/catalog.md)). The Catalogue downloads it
whole (it is checked before anything is written), checks the size and the
SHA-256, and unpacks it into a hidden folder next to where it goes:
folders and regular files only, each inside, 0644 or 0755, at most 1 GiB.
The manifest must be the catalogue's id at its version, with its program
inside the folder. Then one rename puts it in place (an update keeps the
old folder until the new one is there). Anything that fails leaves
`/data/apps` as it was.

**Then the shell reads the apps' folders again** (`SystemRequest::ReloadApps`):
Home shows the new app at once, and the `Apps` news tells Settings. An
installed app is like one copied by hand (decision 0022): no system API,
can't take a system app's id. `/data` is mounted `noexec`; `/data/apps`
alone is mounted again on itself without it (still `nosuid,nodev`), so
installed programs can run and nothing else on the data partition can.

**Removing** an app takes its folder, its data folder
(`/data/app-data/<id>`: sign-ins, tokens) and its channels on Home, after
OK is pressed twice. The Catalogue only ever touches folders right inside
the installed apps' folder, never a system app, and leaves an app that is
running alone ("Close it first").

**Building one.** An app's own repository builds its package for the box
(x86-64, glibc, nothing linked but glibc and `libgcc_s`), publishes it with
its SHA-256 as a release, and asks for its entry here.
`tvos-app` loads fontconfig at run time for this: within this workspace
the shell had turned that on for every app, an app built elsewhere linked
it, and the box has none.

**Not yet.** A first-boot screen offering the Catalogue's apps; updates
without a new system version (a signed index); other architectures than
x86-64; sandboxing installed apps; progress while a package downloads.
