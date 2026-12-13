# Matte

Matte, a minimal Linux OS for the TV: Buildroot image + a Rust userspace (no systemd, no udev, no PipeWire).
Internal names follow the brand too: `matte-*` crates, `@matte`, `org.matte.*`, `/etc/matte` (decision 0047). The brand is in `docs/brand.md`.
Apps are installed from the App Store (Catalogue); the base image stays minimal.
~95k lines of Rust/Slint in 46 crates. Docs and ADRs are in English.

## Layout

`src/` is the Cargo workspace (run cargo from there). Crate `src/*/<dir>` is package `matte-<dir>`; its `Cargo.toml` `description` says more.

- `bin/` daemons + UI:
  - `init`: PID 1, starts the listed services.
  - `shell`: UI, owns the display (16k lines, the biggest).
  - `player`: thin wrapper over `lib/playback`.
  - `appd` / `appctl`: install and run OCI apps.
  - `audiod`, `btd` (BlueZ), `cecd`, `devd` (hotplug, USB), `netd` (links, DHCP, time, VPN), `storaged` (drives for apps).
  - `updated`: A/B system updates, trial boots, rollback (ADR 0054).
- `lib/` shared crates:
  - IPC and APIs: `ipc` (internal messages and socket), `api` (varlink, ADR 0039), `sdk` (client for sandboxed apps).
  - App system: `app` (app SDK, Slint on the shell's screen), `app-build`, `app-manifest`, `app-trust` (cosign), `appstore`, `oci`, `sandbox` (crun).
  - Media: `playback` (Video Playback API), `av` (FFmpeg / VA-API / ALSA), `media` (clock, pacing, probing), `alsa`, `disc`, `live`, `picture`.
  - Platform: `display` (KMS, EDID, mode policy), `input` (evdev), `http` (incl. HLS, timeshift), `storage`, `settings`, `policy`, `dbus`, `watch`, `wireguard`, `disk` (GPT/MBR edits), `release` (versions, update channels).
- `apps/` first-party apps: `files`, `settings` (8k), `store` (4k), `discs`, `tv`, `iptv`.
- `ui/` shell Slint files.

Elsewhere:

- `api/*.varlink`: interface definitions.
- `policy/`: what the box supports.
- `external/`: Buildroot external tree. Boards: qemu, amd, intel, rpi3, rpi4, rpi5, plus `*-dev` variants.
- `tools/`: dev scripts, every one with `--help`.
- `tests/`: app and hardware tests.
- `docs/architecture.md`: the overview.
- `docs/decisions/NNNN-*.md`: ADRs. List titles with `grep -m1 '^#' docs/decisions/*.md`, then read only the one you need.
- `docs/restructure.md` and `docs/legacy-app-system.md` are long and historical: read them only when asked.

## Never read or search

`buildroot/` (submodule), `output/`, `dl/`, `src/target/`, `target-data/`, `shots/`: build trees and downloads, gigabytes of them.
`.ignore` keeps them out of ripgrep (and tools built on it), and `.claude/settings.json` denies reading the build trees.

## Commands

With `MATTE_AGENT=true` in the environment, `just` recipes print a compact summary: a status line, compiler errors, deduplicated warnings, each failing test's output and the names of the failing tests. The full output goes to a log whose path is printed. Claude Code gets the variable from `.claude/settings.json`; other agents prefix their commands with `MATTE_AGENT=true` or export it once.

```sh
just test                      # whole workspace + EDID check
just test -p matte-playback     # one crate (packages are matte-<dir>); args go to cargo test
just build [-p matte-<crate>]
just screenshots               # render the UI into shots/
just image [board]             # Buildroot image: slow, only when asked
just smoke                     # headless QEMU smoke test of the image
tools/agent-run.sh log [name] [regex]  # grep the last log (names: cargo-test, cargo-build, make...) instead of rerunning
tools/agent-run.sh cargo clippy -p matte-<crate>   # the same summary for any other command
```

`just run-desktop` and `just run-qemu` are interactive: leave them to the user.

Before a PR: `just test`, plus `just smoke` if boot or services changed. A change to a documented behaviour updates its decision record too.

## Big files (read by range only)

Over 1.1k lines:

- `lib/av/src/lib.rs` (2.2k)
- `apps/store/src/main.rs` (1.7k)
- `lib/playback/src/engine/pipeline.rs`
- `lib/display/src/kms.rs`
- `bin/shell/src/app/mod.rs`
- `apps/settings/src/vpn.rs`
- `bin/netd/src/vpn.rs`
- `bin/shell/src/apps/sandbox.rs`
- `lib/input/src/evdev.rs`
- `bin/shell/src/app/{live_view,player}.rs`
- `apps/tv/src/main.rs`
- `lib/alsa/src/lib.rs`

Locate symbols first: `grep -n 'fn \|struct \|enum \|impl ' FILE`, then read a range.
Many other files are 700 to 1,000 lines: check `wc -l` before reading a whole file.

## Keeping context small

- Search before reading: `rg -n PATTERN src/` (it honours `.ignore`), or `grep -rn PATTERN src/ --include='*.rs' --exclude-dir=target`.
- Diffs: `git diff --stat` first, then the files that matter.
- Pipe other noisy output (CI logs, scripts) through `tail -n 40` or `grep -E 'error|warning|FAILED|panicked'`.
