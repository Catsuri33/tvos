# 0035: Apps are OCI artifacts; the manifest is the config blob

**Decision.** A sandboxed app is published as an OCI artifact
(`artifactType: application/vnd.tvos.app.v1`) in any OCI registry, ghcr.io
for the official repository. It replaces the GitHub release tarball and
`tvos-package.toml` of decision 0029 for apps that run in the new sandbox
(decision 0037). This is the first decision of the new app system planned
in `tvos-app-system-migration-plan.md`; `docs/legacy-app-system.md` says
what it replaces.

```
manifest  application/vnd.oci.image.manifest.v1+json
  config  application/vnd.tvos.app.config.v1+json     the app manifest
  layers  application/vnd.tvos.app.payload.v1.tar+zstd  exactly one
```

**The manifest is the config blob, not a layer.** It is small (64 KiB at
most) and comes with the OCI manifest in two requests, so `tvos-appctl
inspect` and the App Store can show an app's permissions and check its
signature (decision 0036) before a byte of the payload is downloaded. A
layer would have to be found by media type and fetched like any other
blob, for nothing.

**The app manifest** (JSON, `tvos-app-manifest`, `src/lib/app-manifest`,
JSON Schema in `docs/apps/oci-manifest.schema.json`), v1:

| Key | | |
|---|---|---|
| `schemaVersion` | required | `1`. Another one is refused with why. |
| `id` | required | As `app.toml`'s: lowercase reverse domain, 3 to 128 bytes. |
| `version` | required | `MAJOR.MINOR.PATCH`, numbers only: updates compare them. |
| `name` | required | 1 to 64 characters. |
| `entrypoint` | required | Absolute path inside the payload, then its arguments. At most 64 entries. |
| `env` | | At most 64 variables; names `[A-Z_][A-Z0-9_]*`, never `TVOS_*`, `LD_*` or `PATH`: the system sets those. |
| `arch` | required | `x86_64` or `aarch64` (Rust's names, as 0029). |
| `min_api` | required | The lowest version of each API it needs (`ui`, `lifecycle`, `storage`). An API the box doesn't serve at that version fails the install. |
| `permissions` | | A closed list (below). An unknown one fails the install. |
| `limits` | required | `memory_mib` (16 to 2048), `pids` (8 to 1024). |
| `color`, `mono`, `banner`, `icon`, `handles` | | As `app.toml` (decision 0022): Home's tile. `banner` and `icon` are paths in the payload. |

Unknown keys are refused at every level (`deny_unknown_fields`), as every
format of TV OS.

**Permissions v1:** `storage.shared.media:ro`, `storage.shared.media:rw`
(the viewer's drives, through the storage API), `network`. `ui`,
`lifecycle`, the private data and cache folders are every app's and are not
written. The plan's example lists `"ui"`; it is accepted and means nothing,
so a manifest written from it still installs.

**The payload** is one tar, zstd-compressed, whose root is the container's
`/`. Regular files, folders and symlinks (relative or absolute, resolved
inside the image by the kernel). Hard links, devices, FIFOs and sockets
are refused; modes are normalized to `0644`/`0755` (no setuid, nothing
writable), owner root. It must be
self-contained (glibc or static), as 0029 already asked. The system adds
the folders the sandbox mounts over (`/data`, `/cache`, `/tmp`, `/proc`,
`/dev`, `/run`, `/sys`, `/.tvos`) at conversion, and refuses a payload that brings any of them (decision 0038), so the app doesn't need to.

**Why not keep app.toml.** The OCI config blob is JSON by the spec's
tooling, and `oras push --config` takes it as is. The two formats live side
by side until the old system goes (phase 6). System apps keep `app.toml`:
they are not OCI artifacts (decision 0037).

**Publishing:** `docs/apps/oci-publishing.md` (`oras push` + `cosign sign
--key`).
