# The app system as it was (phase 0 of the migration)

Phase 0 of `matte-app-system-migration-plan.md` (the plan): what the app
system does today, who uses it, and where the plan doesn't match the code.
No behaviour changes. Written 2026-12-08 from `main` at `a2eb959`. The
decisions it relies on are 0022 (apps), 0028 (repositories), 0029 (packages)
and 0031 (storage).

## 1. Inventory

**Packaging.** An app is a folder with `app.toml` (TOML, unknown keys
refused, `docs/apps/manifest.md`), its program and its pictures. An
installed app comes as a `.tar.gz` of that folder, published as a GitHub
release asset next to a `matte-package.toml` that gives id, version, and per
architecture the file, size and SHA-256 (`docs/apps/package.md`).

**Repositories.** `matte-repo.toml` (format 1) is a static TOML catalog:
name, summary, colour and pictures for each app, plus `source =
"github:owner/repo"`. It has no versions, keys or signatures. The official
one is `matte-repo.toml` at the root of this repository. `policy/store.toml`
lists the ones the system ships with. Viewer-added repositories live in
`/data/app-data/matte.store/`.

**Install, update, remove.** The App Store (`matte.store`,
`src/apps/store`) does all of it from inside the app. It downloads into
memory (256 MiB cap), checks size and SHA-256, unpacks folders and regular
files (1 GiB cap) into a hidden folder in `/data/apps`, then renames it into
place. Then it asks the shell to `ReloadApps`. `installed.json` in the store's
data folder remembers which repository each app came from. Remove deletes
`/data/apps/<id>`, `/data/app-data/<id>`, `/data/app-cache/<id>` and the
app's content on Home. Rollback doesn't exist: an update replaces the old
folder once the new one is in place.

**Start and stop.** The shell (`src/bin/shell/src/apps/process.rs`) starts an
app with:
- `fork`/`exec` of `exec`;
- fd 3: one end of a socket pair carrying JSON lines (`matte_ipc::app`,
  `APP_PROTOCOL = 1`);
- fd 4: a memfd the shell creates at 3840x2160x4 and seals
  (`F_SEAL_SHRINK|GROW|SEAL`).

The app sends `Frame { width, height, stride, damage }`. A shell thread
copies the damaged rectangles into its own buffer and answers `FrameDone`.
An app lives while it is on the stack, gets `Stop` when the viewer leaves
it, and is killed after `stop_timeout_ms`. Nothing runs in the background,
except a channel provider started screenless (decision 0034).

**Where state lives.**
- `/usr/share/matte/apps/<app>/`: system apps' manifests (read-only root). Their programs are in `/usr/bin`.
- `/data/apps/<id>/`: installed apps. `/data` is `noexec`; this folder alone is re-mounted exec, `nosuid,nodev`.
- `/data/app-data/<id>/`: data dir and LocalStorage.
- `/data/app-cache/<id>/`: CacheStorage, emptied by the shell (`apps/cache.rs`, `policy/apps.toml [cache]`).
- `/data/content/<id>.json`: what an app published for Home.

**Privilege.** `matte-init` starts every service as **root**, with no user,
namespace, cgroup or seccomp. The shell is root, so **every app, installed
or system, runs as root**, in the shell's mount namespace, with the whole
filesystem, every device node and the network. 0022 and 0029 say so ("not
sandboxed").

**Permissions.** Only one exists: the system API (`SystemRequest`), allowed
only to apps from the first folder of `apps.toml`. An installed app that
sends one is killed. Everything else (player, content, notify, text input,
URIs, live TV) is open to every app. In practice a root process has no
permissions to withhold: an installed app can read `settings.toml`, the
Wi-Fi keys in `/data/iwd`, the WireGuard keys, other apps' tokens, and talk
to every service socket in `/run/matte`.

**Kernel.** The QEMU, Intel and AMD kernels have no `CONFIG_NAMESPACES`,
`CONFIG_CGROUPS`, `CONFIG_SECCOMP`, `CONFIG_EROFS_FS`, `CONFIG_BLK_DEV_LOOP`,
`CONFIG_FS_VERITY`, `CONFIG_DM_VERITY`, `CONFIG_SECURITY_LANDLOCK`,
`CONFIG_BPF_SYSCALL` or `CONFIG_QUOTA` (checked in
`external/board/qemu/linux.config`). They do have `CONFIG_MEMFD_CREATE`.
None of the sandbox can run on today's image without kernel changes.

## 2. The app repository and keys

The plan says "each app's public key is stored in the app repository that
already exists in the OS". **No key storage exists.** `matte-repo.toml`
format 1 has no keys, and decision 0028 says "No signatures yet … Keys can
come with a later `format`". Nothing on the box verifies a signature:
`matte-package.toml`'s SHA-256 only proves the download is what the release
announced. Whoever controls the GitHub repository (the release or the
`matte-repo.toml` file) controls what installs.

The user's decision (2026-12-08): apps are published to
`ghcr.io/<owner>/<app>`, and `matte-repo.toml` gets a `format = 2` where each
`[[apps]]` entry carries its OCI reference and a list of cosign public keys
(PEM, ECDSA P-256). See decision 0036.

## 3. Consumers of the old system

| Consumer | What it uses |
|---|---|
| Shell, `src/bin/shell/src/apps/*` | Reads `apps.toml` dirs and `app.toml`, starts and stops apps, the fd 3/fd 4 protocol, frames, actions, the stack, URI routing, content on Home, cache eviction, `SystemRequest` handling |
| Shell, Home and All apps | `Apps` news, tiles from `banner`/`icon`/`color`/`mono`, `order` |
| `matte-app` SDK (`src/lib/app`) | `start()`, `run()`, `Event`, frames, every `AppRequest` |
| `matte-app-build` | Slint build with the design system |
| App Store (`src/apps/store`) | Repository and package formats, install, update, remove, `ReloadApps`, `OpenApp` |
| Settings (`src/apps/settings`, `app_page.rs`) | `Apps` news, per-app pages, clear cache, clear local storage, disk use |
| `matte-storage` (`src/lib/storage`) | LocalStorage and CacheStorage under `/data/app-data`, `/data/app-cache` |
| Live TV (`matte.tv`, `matte-live`) | Channel providers (`provides = ["live-tv"]`), `Watch`, `Preview` |
| init, `services.toml` | Bind mount of `/data/apps` without `noexec` |
| Buildroot `matte.mk` | Installs system apps' `app.toml` and pictures |
| `examples/hello`, `docs/apps/*` | SDK docs and sample |

Nothing else (update service, launcher) exists separately: the shell is
the launcher, and there's no OS update service yet.

## 4. Apps shipped today

| App | Kind | Needs |
|---|---|---|
| `matte.files` | system | User drives under `/run/media` (read), player, `file` URIs |
| `matte.settings` | system | System API, every service socket, `settings.toml` |
| `matte.store` | system | Network (GitHub), writes `/data/apps`, `ReloadApps`, `OpenApp` |
| `matte.discs` | system | Optical drive device nodes (libdvdread/libbluray), player |
| `matte.tv` | system | Live TV store, `Watch`, `Preview`, `tv` URIs |
| `matte.iptv` | system | Network (M3U/XMLTV), live-tv provider |
| `dev.dimmarr.jellyfin` | installed, from the official repository | Network, player (with headers), content for Home, text input, notifications, LocalStorage and CacheStorage |
| `examples/hello` | sample | UI only |

Every app Matte ships is a system app. **Jellyfin is the only installed
app**, and it has its own developer (DimMarr/tvos-jellyfin). The plan says
no external developers exist. The user's answer: Jellyfin stays in the
official repository as a non-system app, breaking changes are fine, and the
user tells its developer.

## 5. What the compositor accepts

The shell is the compositor (decision 0002, the only process with KMS).
For apps it accepts one surface per app, **created and sealed by the shell**
(`memfd` fd 4, 3840x2160 RGBA, `F_SEAL_SHRINK|F_SEAL_GROW|F_SEAL_SEAL`),
mapped read-only. Frames are premultiplied RGBA with a stride and damage
rectangles, copied into a Slint image (`copy_frame` checks the frame fits
the mapping). The player's video goes through separate frame rings and
DMA-BUF planes (decisions 0003, 0017), not through apps. Input and focus
belong to the shell, which sends *actions*, never key codes (decision 0022).

O3 is answered: yes, shm-style buffers are accepted, and the shell owns
input routing and focus.

## 6. What to keep, and what the "poorly written" parts are

Keep. These were deliberate and work:
- The shell as the only display owner, actions instead of keys, text
  through the system keyboard (passwords never reach the app as keys).
- Identity from the socket (fd 3 is per app), not from a field.
- Sealed memfd surfaces, damage rectangles, copy on a non-UI thread.
- The 0.5 s write timeout: a stuck app can't stall the UI.
- Strict formats (unknown keys refused, versioned).
- No background apps, cold starts.
- LocalStorage and CacheStorage semantics, whole-value writes, LRU eviction.
- The repository-as-static-file model, offline browsing with ETags.

Weak points, which the new system must not reproduce:
1. **Everything runs as root**, with no isolation (section 1). This is the
   main defect.
2. **No signatures**: trust is HTTPS and a GitHub account.
3. **The installer is an app.** The App Store writes `/data/apps` itself,
   with root, from code that also renders UI and parses network data. An
   install belongs in a privileged daemon with a narrow API.
4. **One monolithic, unversioned-per-feature channel.** Every capability
   (player, content, system) goes through one socket, with permission
   checks inline in the shell (`system` → kill). Adding a permission means
   editing the shell's dispatch.
5. **No rollback**, no integrity at rest: files in `/data/apps` can be
   changed after install and the system wouldn't notice.
6. **Unpacked tar on flash**: a 1 GiB folder of files, slow to delete or
   check, with permissions trusted from the archive.
7. **Downloads in memory** (256 MiB buffer in the store process).

## 7. Where the plan meets this code: conflicts and how they were settled

| # | The plan says | The code / repository says | Settled |
|---|---|---|---|
| C1 | crun supervised by systemd transient units; system apps as hardened systemd units | Decision 0006: no systemd, `matte-init` supervises | **Keep matte-init** (user, 2026-12-08). appd runs crun itself and does the cgroup setup. Decision 0037 |
| C2 | No external app developers | Jellyfin has its own developer | Jellyfin stays, as a non-system app; breaking changes are fine (user) |
| C3 | Public keys in the existing app repository | No keys anywhere | `matte-repo.toml` format 2 carries keys (user). Decision 0036 |
| C4 | Pull from an OCI registry | GitHub releases | ghcr.io (user). Decision 0035 |
| C5 | `/var/lib/matte/apps` | Root is read-only; state lives on `/data` | `/data/appd`. Decision 0038 |
| C6 | ADRs in `docs/adr/` | Decisions in `docs/decisions/NNNN-*.md` | Follow the repository's convention |
| C7 | Separate `ui` and `lifecycle` services | The shell owns display, input, stack and lifecycle (0002, 0022) | The shell serves `org.matte.ui.v1` and `org.matte.lifecycle.v1`. Decision 0039 |
| C8 | APIs v1: `lifecycle`, `ui`, `storage` | Jellyfin (the one sandboxed app) also needs player, content, text input, notifications | Phases 1 to 4 deliver the plan's three; Jellyfin needs player/content/notify APIs before it can move (risk R2) |
| C9 | App sends memfd (`AttachBuffer`), ARGB8888 | Shell creates and seals the surface; frames are RGBA bytes | `ui.v1` follows the plan (app-sent, seals required). Format is `rgba8888-premultiplied`, not ARGB: what Slint draws and the shell composes, so frames are copied, never converted |
| C10 | SQLite metadata | JSON state files everywhere, no SQLite in the image | One JSON database written atomically. Decision 0038 |
| C11 | Kernel features | None of them configured (section 1) | `linux.fragment` additions plus `tools/check-kernel.sh` |
| C12 | `storage` API: shared/user files by handle | Files app reads `/run/media` directly; app storage is LocalStorage/CacheStorage files | `storage.v1` covers shared locations (`media` = user drives) by handle. Private data stays on the `/data` bind |
| C14 | One uid per app, mapped alone | Runtimes (runc, and crun for its setup) need container root mapped | Two host uids per app: the app's (1000 inside) and an unused one for root inside (decision 0037) |
| C15 | A container init of ours (Landlock) | Payloads are static/self-contained; a binary of ours inside would need to be static too | appd scopes crun itself with Landlock before exec; the domain is inherited (decision 0037) |
| C16 | Mask `/proc/net` | `/proc/net` → `/proc/self/net`: masking hides it for the container's pid 1 only | Known v1 hole, documented and reported by the escape probes as *known* (decision 0037) |
| C13 | Generated Varlink bindings | Sync, thread-based daemons (0020); zlink is async-only | Own small sync Varlink implementation; IDL files stay the source of truth, checked by tests. Decision 0039 |

## 8. Compatibility matrix

| | Old system | New system v1 |
|---|---|---|
| Package | tar.gz + `matte-package.toml` on GitHub releases | OCI artifact on ghcr.io, cosign-signed |
| Manifest | `app.toml` (TOML) | Config blob (JSON, `application/vnd.matte.app.config.v1+json`) |
| Trust | HTTPS + SHA-256 | cosign ECDSA P-256 against keys in `matte-repo.toml` format 2 |
| On disk | Unpacked folder in `/data/apps` | `payload.erofs` + dm-verity root hash, `/data/appd/apps/<id>` |
| Runs as | root, no isolation | Per-app UID, user/mount/pid/ipc/uts/cgroup namespaces, seccomp, no caps |
| API | JSON lines on fd 3, memfd on fd 4 | Varlink, one socket per API in `/run/matte/` |
| System apps | Same as installed apps, plus the system API | Unchanged process model (unsandboxed); `class: system` in appd's registry |
| Install | App Store process (root) | appd (root daemon), App Store and `matte-appctl` are clients |

## 9. Risks

- **R1, kernel:** containers need namespaces, cgroups, seccomp, erofs, loop
  and dm-verity. Vendor ARM kernels may lack erofs or Landlock 6.12+.
  `tools/check-kernel.sh` records it; the fallback per feature is in
  decision 0037.
- **R2, Jellyfin's APIs:** the new system's v1 APIs don't include player,
  content or notifications. Until they exist as Varlink interfaces,
  Jellyfin has to stay on the old system, which blocks phase 6.
- **R3, frame cost:** app-sent buffers mean the shell must check seals and
  sizes on each `AttachBuffer`. It already copies damaged regions, so the
  per-frame cost doesn't change.
- **R4, no cosign in this environment:** the cosign/oras/zot container
  images couldn't be pulled during the unattended run. Tests produce
  cosign's on-disk format themselves (simple signing payload, ECDSA P-256),
  so interop with the real `cosign sign --key` output must be checked by
  hand once (`tools/cosign-interop.sh`).
- **R5, crun on Buildroot:** crun is in Buildroot; its seccomp and cgroup
  features depend on libseccomp and the kernel options above.
- **R6, one-way data migration:** `/data/app-data/<id>` and
  `/data/app-cache/<id>` move under the new layout in phase 6 (O5).

## 10. Open questions and owners

All owned by the user (single maintainer).
- O1 network: settled for v1 (host network). Revisit before third-party developers.
- O2 quotas: proposed in decision 0038 (size-limited ext4 image per app is not used; project quotas need `CONFIG_QUOTA` + ext4 `quota,project` features). Needs the user's confirmation.
- O3 compositor: answered (section 5).
- O4 keys: settled for format and location (decision 0036). Still open: who holds the first-party signing key in CI.
- O5 migration of user data: proposed one-way move in phase 6. Needs confirmation.
