# 0029: App packages, and installing them

**Superseded** for installing by [decision 0060](0060-installing-apps.md):
the system installs apps, signed OCI artifacts only; the App Store no
longer downloads or unpacks packages, and a repository entry with
`source = "github:…"` is listed, its page saying it can't be installed.

**Decision.** This is the package half of [decision 0028](0028-app-store-repositories.md):
what an app's release publishes, and how the App Store (`matte.store`,
`src/apps/store`) installs, updates and removes it. The system comes with
Files, Settings and the App Store; every other app lives in its own
repository with its own releases. Jellyfin is the first: it moved out of
this repository to [DimMarr/tvos-jellyfin](https://github.com/DimMarr/tvos-jellyfin),
and the official repository (`matte-repo.toml`) lists it.

**A release publishes `matte-package.toml`.** A fixed name, so the latest
release is found through `https://github.com/<owner>/<repo>/releases/latest/download/matte-package.toml`
without the API (decision 0028). It says the app's id and version, and for
each architecture the package's file (an asset of the same release, by
name), its size and its SHA-256 ([docs/apps/package.md](../apps/package.md)).
`format = 1`; a newer one is refused with why, as a repository's is. The
package is fetched the same way (`releases/latest/download/<file>`): if a
release lands between the two requests, the size or the hash no longer
match and the App Store says so; trying again picks the new one up. The
`prerelease` channel reads the release list through the API instead: one
call, and the files are that release's assets.

**What is checked.** The index's id, `matte-package.toml`'s and the
package's `app.toml` must be the same; the release's version and
`app.toml`'s too. The hash proves the download is the file its release
announced, not that the app is safe: as decision 0028 says, trust is the
repository and the app's author. The App Store says so on the page of
every app not installed yet ("Matte doesn't review the apps of
repositories, and doesn't keep them apart from the rest of the box").

**A package** is a tar.gz with the app's folder at its root (`app.toml`,
its program, its files): what goes into `/data/apps/<id>`. The App Store
downloads it whole, with a progress bar, checks the size and the SHA-256
before anything is written, and unpacks it into a hidden folder next to
where it goes: folders and regular files only, each inside, 0644 or 0755,
at most 1 GiB in all, at most 256 MiB downloaded. `app.toml`'s program must
be inside the folder. Then one rename puts it in place (an update keeps
the old folder until the new one is there). Anything that fails leaves
`/data/apps` as it was.

**Then the shell reads the apps' folders again** (`SystemRequest::ReloadApps`):
Home shows the new app at once, and the `Apps` news tells Settings and the
App Store. An installed app is like one copied by hand (decision 0022): no
system API, can't take a system app's id. `/data` is mounted `noexec`;
`/data/apps` alone is mounted again on itself without it (still
`nosuid,nodev`), so installed programs can run and nothing else on the
data partition can.

**An installed app remembers its repository** (`installed.json` in the App
Store's data folder), so its updates never come from another one. An app
already in `/data/apps` that the App Store didn't install (copied by hand)
shows as installed in every repository that lists it, and belongs to the
first one it is updated from. When the latest
release is newer than what is installed (by its numbers: `0.10` after
`0.9`), its card says *Update available* and its page offers *Update*.

**Removing** an app takes its folder, its data folder
(`/data/app-data/<id>`: sign-ins, tokens) and its channels on Home. It is
in the page's bin button, behind an "Uninstall <app>?" dialog where Cancel has
the focus: the first button of an installed app's page is *Open*
(`SystemRequest::OpenApp`), so OK never removes anything by accident. The App Store only ever touches folders right inside
the installed apps' folder, never a system app, and leaves an app that is
running alone ("Close it first"). An app whose repository stops listing it
stays, with *Remove* only.

**The App Store's screens.** A grid of cards like All apps: each app's
tile (the repository's picture), name, summary and a word on where it
stands (*Installed*, *Update available*, the progress while it
downloads; nothing for an app not installed); a gear right of the search
bar opens the store's *Settings*. An app's page has its tile
large, its version, size, categories and repository (a blue seal by its
name instead for the repositories that come with Matte), its buttons in a row,
its description and two screenshots. An installed app's buttons are
*Open*, *Update* when there is one, and a bin (*Uninstall*). A
sandboxed app's page lists its permissions, each with what it allows. The
warning that Matte doesn't review an app isn't shown for the apps of the
repositories that come with Matte (`policy/store.toml`). *Settings* lists the repositories, each with what
it holds or why it fails, adds one with the system keyboard, and removes
the ones the viewer added (OK twice).

**Building one.** An app's own repository builds its package for the box
(x86-64, glibc, nothing linked but glibc and `libgcc_s`), and publishes it
with its `matte-package.toml` as a release. `matte-app` loads fontconfig at
run time for this: within this workspace the shell had turned that on for
every app, an app built elsewhere linked it, and the box has none.

**Not yet.** Signatures (decision 0028); a first-boot screen offering the
official repository's apps; other architectures than x86-64 in practice
(the format has them); sandboxing installed apps; more than two
screenshots, and moving through them.
