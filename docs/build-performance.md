# Build performance: how Matte compiles, caches and links, and what to optimize

Status: December 2026. B1, B2, B3, B4, A2 and C2 are implemented (see
"Results" at the end); C1 and C3 were measured or weighed and dropped. A1
and D1 change documented behaviour and need their own decision record
before landing.

## How it works today

### Local development (`just build`, `just test`)

- One Cargo workspace (`src/`, 47 members, 707 crates in `Cargo.lock`, 701
  compilation units for a debug build).
- No `.cargo/config.toml` and no `[profile.dev]`, so defaults apply: full debug
  info, incremental, opt-level 0 for every crate. On x86_64 Linux rustc ≥ 1.90
  already links with `rust-lld`.
- `just build` and `just test` always build `--workspace`: 18 binaries, 14
  integration-test binaries, and every library's unit-test binary.
- The shell and the six apps each run `slint-build` in `build.rs` and include the
  generated Rust (`include_modules!`) in their **binary** crate. The shell's
  generated `app.rs` is 3.8 MB of Rust, and the settings app's is 1.1 MB.
- `matte-av` and `matte-disc` compile C (`cc`) and link FFmpeg, libass,
  alsa-lib, libva, libdvdread and libbluray dynamically.

### Image builds (Buildroot, `external/package/matte/matte.mk`)

- A `generic-package` with `SITE_METHOD = local`. Buildroot rsyncs the
  repository into `output/<board>/build/matte-0.0.0-dev`, then `MATTE_RSYNC_DELETE`
  rsyncs it again with `--delete`. The cargo target dir lives in that copy, so
  each board has its own and builds Rust from scratch the first time.
- `cargo build --release --locked --workspace --no-default-features` runs with
  `PKG_CARGO_ENV` from `buildroot/package/pkg-cargo.mk`, which **sets the release
  profile through the environment** (see A1).
- C and C++ code (kernel, FFmpeg, Mesa, and the `cc` builds inside our build
  scripts) goes through ccache only when `ccache.fragment` is used (CI). **Rust
  isn't cached anywhere.**
- Top-level Buildroot runs packages one after the other (no
  `BR2_PER_PACKAGE_DIRECTORIES`). Each package builds in parallel internally.

### CI (`.github/workflows`)

- `build.yml`: 7 board jobs (intel, amd, nvidia, qemu on x86_64; rpi3, rpi4, rpi5
  on aarch64), each a full Buildroot build. Caches: `dl/` (sources and crates,
  shared) and ccache (one per board). Each job rebuilds the whole Rust workspace
  with no cache.
- `apps.yml`: `cargo test` for 10 crates with no Rust cache. It runs
  `cargo install cargo-audit` and `cargo install cargo-fuzz` **from source** on
  every run.

### How the binaries load their dependencies at runtime

- Everything Rust is linked statically into each executable: Slint, femtovg,
  `image`, fonts, rustls, tokio and so on. Only libc, libm and libgcc_s are
  dynamic for most binaries.
- `matte-player` (a long-running service started once by init) links FFmpeg,
  libass, alsa-lib, libva, libdvdread and libbluray dynamically. The image's
  FFmpeg is already trimmed: no network, no filters, the `file` protocol only.
- `matte-gl` `dlopen`s EGL/GLES (`RTLD_NOW`). The settings app `dlopen`s libva
  to probe decoders. `fontique` uses `fontconfig-dlopen`.
- Consequence: the shell and the six apps each carry their own copy of the
  whole UI stack. The 7 GUI binaries take 87–94 MB out of 126–144 MB of Rust
  binaries. When the shell and an app run together, their identical code
  doesn't share pages.

## Baseline measurements

Machine: Intel Core Ultra 7 165U (14 threads), 30 GB RAM, rustc 1.97.1, clean
`CARGO_TARGET_DIR`. "Image settings" means the environment Buildroot actually
sets: `opt-level=2`, `lto=false`, `codegen-units=16`.

| Scenario | Wall time |
|---|---|
| Clean debug build, `--workspace` (CPU sum 1691 s) | **159 s** |
| No-op debug build | 1 s |
| Debug, `touch lib/ipc/src/lib.rs` (rebuilds almost every dependent and relinks 18 bins) | **46 s** |
| Debug, `touch bin/shell/src/main.rs`, shell only | **25 s** |
| Debug, `touch lib/app/ui/*.slint` | 30 s |
| Clean release build with image settings (CPU sum 2995 s) | **271 s** |
| Release with image settings, `touch lib/ipc` | **69–73 s** |
| Release with the profile in `Cargo.toml` (fat LTO, cgu=1, opt 3), `touch lib/ipc` | **356 s** |

| Disk / size | |
|---|---|
| `target/debug` after one workspace build | **11 GB** |
| `target/release` | 3.5 GB |
| Rust binaries, fat LTO (stripped) | 126.3 MB, of which the 7 GUI binaries take 86.7 MB |
| Rust binaries, image settings | 143.9 MB, of which the 7 GUI binaries take 93.9 MB |
| What Buildroot's rsync copies per board today | **1.92 GB, 13,661 files** |
| What it needs to copy | 7.9 MB, 764 files |

Slowest units in the release build (CPU seconds):

| Unit | s | Note |
|---|---|---|
| `aws-lc-sys` build script | **148** | a C crypto library; dev build 81 s |
| `i-slint-compiler` ×2 | 113 + 57 | built twice: for `slint-macros` and for `slint-build`, with different features |
| `i-slint-core` | 91 | |
| `matte-shell` (bin) | 88 | mostly the 3.8 MB of generated Slint code |
| `syn` 3, `image`, `read-fonts`, `matte-app` | 56–60 each | |
| `matte-settings` / `matte-store` / `matte-iptv` (bins) | 50 / 39 / 26 | generated Slint code |
| `ring` build script | 17 | a second crypto backend next to aws-lc |

Debug builds also spend about 100 s of CPU on the desktop backend
(`x11rb-protocol` 35 s, `winit`, `wayland-protocols`,
`i-slint-backend-winit`), which images never use.

## Optimizations

Ordered by value for the effort. **M** = measured here, **E** = estimate to
check after the change.

### A. Make the configuration say what it does

**A1. The workspace release profile doesn't apply to images (decide this first).**
`pkg-cargo.mk` exports `CARGO_PROFILE_RELEASE_LTO=false`,
`CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` and
`CARGO_PROFILE_RELEASE_OPT_LEVEL=2` (from `BR2_OPTIMIZE_2`, Buildroot's
default). Environment variables override `Cargo.toml`, so the
`lto = "fat"`, `codegen-units = 1` and `opt-level = 3` in `src/Cargo.toml`
only affect local `cargo build --release`. The comment on the per-package
`opt-level = "s"` ("with fat LTO the binary crate's level is the one the whole
program is optimized at") is false for shipped images: without LTO, `"s"`
only applies to the daemon's own crate. (`panic = "abort"` and `strip` do
apply, because Buildroot doesn't set them.)
Options:
- Use a dedicated profile that Buildroot's environment can't reach:
  `[profile.image] inherits = "release"`, with explicit `lto`,
  `codegen-units` and `opt-level`, built with `cargo build --profile image`.
  The install path becomes `target/<triple>/image/`.
- Or keep the image settings and fix `Cargo.toml` and its comments so they
  describe the real build.
Trade-off (**M**): fat LTO gives 12 % smaller binaries (126 vs 144 MB) but a
one-crate change rebuilds in 356 s instead of 69 s. A sensible split is
`lto = "thin"` or no LTO for CI and nightly images, and fat LTO for tagged
releases only (`release.yml` passes a profile name).

**A2. `matte-av`'s build script can keep a stale VA-API probe.** It emits
`rerun-if-changed` only for `csrc/*`. That turns off cargo's default "rerun on
any change", and the script doesn't declare the environment that `pkg-config`
reads either. A `matte-rebuild` after `libva` was added to or removed from a
board keeps the old `TAV_VAAPI` decision, because the target dir survives the
rsync. Fix: `cargo:rerun-if-env-changed=` for `PKG_CONFIG_PATH`,
`PKG_CONFIG_LIBDIR`, `PKG_CONFIG_SYSROOT_DIR`, `CC` and `CFLAGS`, plus
`rerun-if-changed` on the `va/va.h` it found. This is a correctness fix, and it
is also what makes the caching in B3 safe.

### B. Image and CI builds

**B1. Exclude `src/fuzz` from Buildroot's rsync (trivial).** `--exclude src/target`
doesn't match `src/fuzz/target`. Once `cargo fuzz` has run, every board's build
copies 1.6 GB of fuzz artifacts plus an 18 MB corpus, twice per (re)build
(the Buildroot rsync, then `MATTE_RSYNC_DELETE`). Add `--exclude src/fuzz` to
`MATTE_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS`.
**M:** 1.92 GB / 13,661 files → 7.9 MB / 764 files per board. That is
~13 GB of disk for 7 boards, and seconds to minutes per `image` /
`image-userspace` depending on the disk. CI checkouts don't have the fuzz
tree, so this is a local win only.

**B2. Drop `aws-lc-sys`: one crypto backend (`ring`).** `oci-client`'s default
`rustls-tls` enables `reqwest/rustls`, which pulls `aws-lc-rs`. The rest of the
tree (`ureq`, `matte-store`) already uses `ring`. Use
`oci-client = { …, features = ["rustls-tls-no-provider"] }` and install
`rustls::crypto::ring::default_provider()` once in `matte-oci`. Then check
`cargo tree -i aws-lc-sys` is empty.
**M:** removes the slowest unit in the graph (148 s CPU in release, 81 s in
debug), a C build that cross-compiles inside Buildroot, and a second crypto
library in `appd`, `appctl` and `updated`. **E:** 30–90 s wall per clean build.
The upper end applies to 4-vCPU CI runners, where it sits on the critical
path.

**B3. Cache Rust in CI board builds (sccache).** Today each of the 7 board jobs
compiles ~750 Rust units cold (2995 s CPU at image settings, so **E:** ~12–15
min wall on a 4-vCPU runner). Export `RUSTC_WRAPPER=sccache` with the GitHub
Actions backend (`SCCACHE_GHA_ENABLED=true`, `mozilla-actions/sccache-action`)
in the build job. Buildroot's environment passes it through to cargo.
Incremental compilation is already off in Buildroot, as sccache requires.
The four x86_64 boards share a target triple and rustflags, and so do the
three aarch64 ones, so third-party crates hit across boards. Only build scripts
that read the sysroot (A2) and linking run again.
**E:** Rust drops from ~12–15 min to ~3–5 min per board job, for 7 jobs per
run. Locally, the same wrapper makes a second board's first build reuse the
first board's crates.

**B4. `apps.yml`: cache cargo and stop compiling tools.**
- Add `Swatinem/rust-cache@v2` (`workspaces: src`) to the test job. Its 10
  crates pull `oci-client`, `tokio`, `rustls` and `aws-lc`.
- Replace `cargo install --locked cargo-audit` / `cargo-fuzz` with prebuilt
  binaries (`taiki-e/install-action` with `tool: cargo-audit,cargo-fuzz`),
  or use `rustsec/audit-check`.
**E:** several minutes per job, per PR push. Each `cargo install` of these
tools is a release build of a few hundred crates.

**B5. Parallel Buildroot packages (`BR2_PER_PACKAGE_DIRECTORIES=y`).** Without
it, the top-level make is serial: the kernel, FFmpeg, Mesa, linux-firmware
and the Rust build run one after another, and the cores idle during each
package's configure and install phases. With it, `make -C output/<board> -jN`
overlaps packages. Cap cargo with `CARGO_BUILD_JOBS` (or rely on its
jobserver support) to avoid oversubscription. It is flagged experimental, but
widely used. **E:** 20–40 % off a clean image on a many-core machine, less on
4-vCPU CI runners. Check with one full build before adopting.

### C. Local development loop

**C1. Move the generated Slint code out of the binary crates.** The shell's
3.8 MB of generated Rust is compiled as part of `matte-shell` (bin), and
likewise for every app. Any edit to the shell's own Rust recompiles it (25 s
measured). Put the UI in its own crate per program (`matte-shell-ui`, holding
`build.rs` and `include_modules!`, re-exporting the components). Then a Rust
edit recompiles a small crate, and the UI crate only rebuilds when a `.slint`
file changes. **E:** shell edit-to-binary 25 s → ~5–10 s. Similar for
settings (1.1 MB generated) and store.

**C2. Lighter debug info for dependencies.** `target/debug` is 11 GB after one
workspace build, and debug info dominates link time and disk use.
```toml
[profile.dev]
debug = "line-tables-only"   # backtraces keep file:line
split-debuginfo = "unpacked"
[profile.dev.package."*"]
debug = false
```
Anyone who needs full debug info for a session can set
`CARGO_PROFILE_DEV_DEBUG=2`. **E:** `target/debug` 11 GB → ~3–5 GB, and
faster incremental links across the 18 binaries plus 14+ test binaries.

**C3. Make the desktop backend opt-in.** `matte-shell`'s default `desktop`
feature pulls winit, x11rb and wayland (~100 s CPU, cold) into every
`just build` and `just test`, while only `just run-desktop` needs a window.
Make `default = []`, and have `run-desktop` build with `--features desktop`.
Headless screenshots and tests already use `--backend headless`. **E:** ~10–15
% off a clean debug build. Clean builds are rarer than incremental ones, so
this is low priority.

**C4. Optional: optimize the hot dependencies in dev builds.** On a TV UI with a
software renderer, debug builds of `i-slint-renderer-software`, `image`,
`zune-jpeg` and `femtovg` are slow at runtime.
`[profile.dev.package.<crate>] opt-level = 2` for those few makes
`run-desktop` and screenshots faster, for a one-off cost in the dependency
cache (they rarely change). Measure `just screenshots` before and after.

**C5. Know what `just test` builds.** `--workspace` builds every member's test
harness, each integration test as its own binary, and doctests one by one
under edition 2021. When editing one crate, `just test -p matte-<crate>` is the
fast path: AGENTS.md already says so, so this is a reminder. Moving to edition
2024 (allowed by `rust-version = 1.85`) merges doctests into one binary per
crate. That is small here (11 files contain doctests).

### D. Binary size and runtime loading

**D1. A multi-call binary for the shell and the system apps (largest structural
win).** The shell and the six apps each statically link the same Slint,
femtovg, image and font stack: 87–94 MB for 7 binaries. A single
`matte-ui` binary dispatching on `argv[0]` (busybox style), installed as
`/usr/bin/matte-shell`, `matte-files`, and so on as hard links, would bring:
- **Build:** one link, or one LTO pass, instead of seven. With fat LTO, that is
  most of the 356 s. With image settings, it removes 6 large links.
- **Image:** the squashfs holds the UI stack once. **E:** 87–94 MB → ~20–30 MB.
- **Runtime:** the shell and a running app map the same file, so its code
  pages are shared and already resident when an app starts. That lowers RAM
  use and cold-start time on low-end boards (rpi3).
App manifests keep `exec = "matte-files"`. Out of scope: App Store apps, which
bring their own binaries in their OCI images. Needs an ADR (it changes
how the system apps are packaged, ADR 0022).

**D2. Native libraries: no change needed.** The player links FFmpeg & co. once,
at boot, as a long-running service. GL and libva are `dlopen`ed lazily, and
FFmpeg is already trimmed. If boot time matters later, measure with
`LD_DEBUG=statistics` on the box before changing linker flags
(`-z now`, prelinking). Not worth it before then.

**D3. Daemons' `opt-level = "s"`.** Only meaningful once A1 is settled: with no
LTO it shrinks only each daemon's own crate. After A1, check the sizes of
`netd`, `btd`, `audiod` and `updated` again.

## Expected improvements

| # | Change | Effort | Who benefits | Expected gain |
|---|---|---|---|---|
| B1 | rsync excludes `src/fuzz` | 1 line | local images | **M:** 1.92 GB → 7.9 MB copied per board (×2 rsyncs); ~13 GB disk for 7 boards |
| B2 | ring only, no aws-lc | small | everyone | **M:** −148 s CPU (release) / −81 s (debug); **E:** −30–90 s wall per clean build; smaller `appd`/`appctl`/`updated` |
| B4 | rust-cache + prebuilt tools in `apps.yml` | small | every PR | **E:** several minutes per run |
| A2 | `av` build script rerun triggers | small | correctness | stale VA-API detection can't happen; required for B3 |
| C2 | dev debug info | small | local | **E:** `target/debug` 11 → 3–5 GB; faster incremental links |
| B3 | sccache in board builds | medium | CI, multi-board local | **E:** Rust ~12–15 → ~3–5 min per board job ×7 |
| C1 | Slint UI in its own crate | medium | local | **E:** shell edit 25 s → 5–10 s |
| C3 | `desktop` feature opt-in | small | local clean builds | **E:** −10–15 % clean debug build |
| A1 | dedicated image profile | small (+ decision) | images | fat LTO: **M:** −12 % binary size for 5× rebuild time; thin/no LTO for CI keeps today's ~70 s |
| B5 | per-package directories | medium | clean images | **E:** −20–40 % clean image on many cores |
| D1 | multi-call UI binary | large (+ ADR) | build, image, RAM | **E:** GUI binaries 87–94 → ~20–30 MB; 6 fewer large links; shared code pages between the shell and apps |

Taken together, B1, B2, B4, A2 and C2 are about a day's work with no
architectural decision. On their own they make every CI run several minutes
shorter and local image rebuilds much lighter. B3 and C1 are the next tier and
bring the biggest repeated time savings. A1 and D1 need a decision first.

### How to verify

- `cargo build --workspace --timings` (and `--release` with Buildroot's
  `CARGO_PROFILE_RELEASE_*` values) before and after. Compare the total time
  and the "CPU sum" in `target/cargo-timings/cargo-timing.html`.
- Incremental checks: `touch lib/ipc/src/lib.rs` (worst case),
  `touch bin/shell/src/main.rs` (C1).
- `cargo tree -i aws-lc-sys --workspace` is empty after B2.
- CI: compare the "Build" step time of a board job before and after B3, and
  check `sccache --show-stats` in the log.
- Sizes: `ls -l output/<board>/target/usr/bin/matte-*`, and the size of
  `rootfs.squashfs`.

## Results

Same machine as the baseline, clean target dirs.

| Item | Result |
|---|---|
| B1 | `--exclude src/fuzz` in `matte.mk`. |
| B2 | `cargo tree -i aws-lc-sys` is empty; `matte-oci` installs ring's provider. **M:** clean release (image settings) 271 → 258 s wall, CPU sum 2995 → 2954 s (run-to-run noise hides part of aws-lc's 148 s). The gain is larger where cores are few. ring's `default_provider` is deprecated since rustls 0.23.48 (no post-quantum key exchange), like the system's other TLS client. |
| A2 | `pkg-config`'s environment, the `va/va.h` found and pkg-config's `.pc` directories are rerun triggers. **M:** a no-op build stays fresh; a changed `PKG_CONFIG_PATH` reruns the script. |
| B3 | sccache with an on-disk cache, saved and restored per board like ccache (`sccache-<board>-<run>`, 2 GB), not the GitHub backend, whose thousands of entries would sit outside the cache keys `build.yml` manages. `matte.mk` passes `RUSTC_WRAPPER` to cargo. Not measured yet: compare a board job's Build step on the second run after it lands. |
| B4 | `Swatinem/rust-cache` for the tests and the fuzz job; cargo-audit and cargo-fuzz from `taiki-e/install-action` (cargo-fuzz through its cargo-binstall fallback). |
| C2 | **M:** clean debug build 159 → 106 s; `target/debug` 11 → 4.3 GB. |
| C1 | Dropped. **M:** with C2, a one-line edit to the shell's Rust rebuilds `matte-shell` in ~3 s (incremental reuses the generated code's codegen units), already below the 5–10 s target. The 25 s was a bare `touch` right after a clean build. |
| C3 | Dropped. Feature unification would build Slint and every crate using it once without winit (`just build`, `just test`) and once with it (`just run-desktop`): worse for the usual edit, test, run loop than the ~100 s CPU it saves on a clean build. |
| C4, C5 | Not done: C4 is a runtime change to measure with `just screenshots`; C5's edition 2024 is a separate migration. |
