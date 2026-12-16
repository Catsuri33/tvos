# Architecture

Matte is a normal Linux base, configured deliberately, with a small core of
our own code where display, video timing, input and audio decisions happen.
Rule: use software that does work when told and exposes its decisions as
settings we control; own the code wherever policy lives.

## Layers

| Layer | What | Who decides |
|---|---|---|
| Firmware / boot | UEFI boots the kernel's EFI stub directly (no menu); QEMU boots `-kernel` | board config |
| Kernel | tinyconfig + shared and per-board fragments, no modules; firmware built in | `external/board/{common,*}/linux.fragment`, `firmware.list` |
| PID 1 | `matte-init`: mounts, ordered start, supervision, shutdown | `/etc/matte/services.toml` |
| Policy | display modes, audio formats, storage, keymaps | `policy/*.toml` |
| Services | `shell`, `player`, `netd`, `btd`, `devd`, `audiod`, `cecd`, `updated` | our code |
| Apps | Files, Live TV, CD/DVD/Blu-ray, IPTV, Settings, the App Store, installed apps: processes the shell starts, each drawing its own UI | `/usr/share/matte/apps`, `/data/apps`, `policy/apps.toml` |
| Third-party daemons | `dbus-daemon`, `iwd` (Wi-Fi), `bluetoothd` (BlueZ), `bluealsa` (A2DP) | started and supervised by init; driven by netd, btd and audiod |
| UI | Slint, used only as a renderer; we own KMS and evdev | `src/ui/*.slint` |

## Processes

```
                          matte-init (PID 1)
   ┌─────────┬─────────┬─────────┼─────────┬─────────┬─────────┐
 shell     player    netd      btd       devd     audiod     cecd
 KMS+evdev FFmpeg,   DHCPv4,   pairing,  netlink, outputs,  /dev/cec*
 Slint UI  clock,    Wi-Fi     agent     USB,     ELD,      remote
 present   ALSA      (iwd),    (BlueZ)   drives   bluealsa  keys
                     WireGuard
   ▲  ▲       │         │         │         │        │         │
   │  └───────┴─────────┴─────────┴─────────┴────────┴─────────┘
   │        JSON lines over Unix sockets in /run/matte
   ├── evdev (/dev/input) for remotes, keyboards and controllers
   └── video frames from the player (memory-mapped frame ring)

 netd, btd and audiod talk D-Bus to iwd, bluetoothd and bluealsa.
```

* Every process owns one socket, `/run/matte/<name>.sock`. Messages are the
  enums in `src/lib/ipc/src/proto/` (a module per service), one JSON
  document per line.
* Apps (decision 0022) are started by the shell, not init, while they are
  on screen: each gets a socket pair (fd 3) and shared memory to draw in
  (fd 4). They draw their own UI with Slint; the shell shows it under its
  overlays and gives them the remote's actions. Files, Live TV and IPTV
  (decision 0034), CD/DVD/Blu-ray (decision 0033), Settings and the App Store
  are the system's apps; channel providers publish channels the shell keeps
  (`/data/live`) and may be started without a screen to answer it; the others (Jellyfin) are
  sandboxed OCI apps from repositories, which an app store asks appd to install (decisions 0028, 0060). Their API, `matte-app`, is
  documented in [docs/apps](apps/). Apps keep data in LocalStorage
  (`/data/app-data/<id>`) and CacheStorage (`/data/app-cache/<id>`), which
  the shell empties when the data partition runs short (decision 0031).
* The shell owns the display (decision 0002). The player decodes into a
  shared frame ring and sends position and stream info; the shell shows
  each frame when it is due and decides display mode changes (decisions
  0003, 0004, 0007).
* updated keeps the system up to date (decision 0054): two systems, A and
  B, on partitions 2 and 3; it writes a signed release from the registry
  to the one not running, restarts into it when nobody is watching, and
  keeps it once Home has been shown, else the old one starts again.
* A service that exits is restarted by init with backoff (100 ms doubling
  to 10 s). The shell is started first so the splash is on screen within a
  second of the kernel handing over.

## Boot, as the user sees it

1. Firmware logo (UEFI, or nothing in QEMU).
2. Kernel draws nothing: no VT, no fbcon, no logo; console on serial.
3. `matte-init` starts the shell before anything else.
4. The shell keeps the firmware's display mode if `display-modes.toml`
   accepts it (no blanking), draws the splash as its first frame, then fades
   into Home after 1.2 s. A box never set up shows setup first: Settings,
   a step at a time, Home kept away until it is done (decision 0045).
5. Panics are drawn by the kernel's DRM panic handler instead of a frozen
   frame.
6. The firmware starts system A or B (decision 0054); the first boot also
   grows the data partition to the end of the disk.

## The UI

`src/lib/app/ui/` holds the design system as Slint, shared by the shell
and every app (imported as `@matte`): `theme.slint` (tokens from the
"TV OS — Launcher & Design System" canvas), `components.slint` (buttons,
tiles, rows, switches, nav items, quick tiles, hints, toasts, dialog
buttons), `types.slint` and `choice.slint`. The shell's own screens are in
`src/ui/` (Home, All apps, Quick settings, the player, the system
keyboard); each app has its own in `src/apps/<app>/ui/`. Everything is
drawn at 1920x1080 and scaled by the window scale factor for 2160p.

All focus and navigation logic is a pure state machine: the shell's in
`src/bin/shell/src/nav/`, each app's in its own code (Settings:
`src/apps/settings/src/nav.rs`); the `.slint` files only render it. That
keeps D-pad behaviour unit-tested and the views dumb.

Backends (`src/bin/shell/src/platform/`):

* `kms`: the device. Opens `/dev/dri/card*`, picks the mode, draws the UI
  with the GPU (`gpu.rs`: FemtoVG on our own EGL and GBM, its buffers
  flipped to as they are; [decision 0044](decisions/0044-rendering.md)) or
  with Slint's software renderer into dumb buffers (page flips on real
  GPUs, damage copies on virtual ones; decision 0007), and reads
  `/dev/input/event*` directly with key repeat at the design system's 8
  steps/s. `video.rs` puts the player's frames under the UI: on a display
  plane when it can (decision 0017), else drawn by the GPU, else composed
  by the CPU. Where the GPU draws, it also makes the UI plane's buffer and,
  while the TV is in HDR, the 10-bit screen (its final pass). `--backend headless --renderer gpu` draws with this
  machine's GPU.
* desktop (in `main.rs`): a Slint window on a development PC; keyboard =
  remote.
* `headless`: renders PNGs from a scripted key sequence with simulated
  time; used for screenshots and UI regression checks.

## Input

The shell watches `/dev/input` for devtmpfs nodes and reads their evdev
capabilities. `matte-input` identifies keyboards by their letter keys,
gamepads by their buttons or hat axes, and remotes by their navigation,
selection and media keys. The type is per node, so a separate media-key
node works even when it has no arrows or Enter. BlueZ and uhid supply
Bluetooth HID nodes. USB devices use the same path.

`policy/keymaps/evdev.toml` maps dedicated navigation and media keys
by name or kernel key code. `gamepad.toml` maps gamepad buttons, including D-pad presses synthesized
from hats and sticks. A controller is also read in full, every button and
axis laid out as the standard gamepad by SDL's controller database or the
kernel's gamepad codes, with a player number and rumble (decision 0064).
Only a keyboard supplies physical keys and its own
modifier state for text entry. The shell uses the saved layout's table
when it handles a key, so changes apply immediately. `keyboard.toml`
maps letter shortcuts in both the device and desktop backends. Missing
or invalid shortcut and gamepad maps are treated as empty. After dropped
events, the shell reads the keyboard's held modifiers and lock state
again. Repeat
belongs to the device and control that started it and stops when the
device goes away or drops events.

HDMI-CEC stays in cecd. It brings up Pulse-Eight serial adapters, reads
`/dev/cec*` and maps received operands through `cec.toml` to the same
shell actions. It sets the Pulse-Eight physical address from the
display's EDID whenever a display is plugged or changes (DRM uevents) and answers Request Active Source while the
box is selected. It tells the shell when the TV goes to standby, switches
to another source or to ours, and reports the box's power state. See
decisions [0018](decisions/0018-input-devices.md) and
[0058](decisions/0058-following-the-tv.md).

## What this build does not do yet

Stated plainly so nothing pretends otherwise:

* **Hardware not yet seen** ([decision 0044](decisions/0044-rendering.md)):
  the `nvidia` board ([decision 0046](decisions/0046-nvidia.md)) and the
  Pis' HEVC decoder ([decision 0045](decisions/0045-raspberry-pi-decoding.md))
  haven't run on their hardware; the Pi 4's H.264 decoder isn't used.

* **Tone mapping on the GPU** needs the shell to draw with the GPU
  (decision 0044): with the software renderer, HDR other than HDR10 with
  the Natural curve on Intel is tone-mapped by the CPU (decisions 0012,
  0017).
* **A media library, search, profiles, a photo viewer.** The system's
  apps are Files, Live TV, CD/DVD/Blu-ray, IPTV, Settings and the App Store, which has the system
  install the apps of repositories (Jellyfin so far), sandboxed (decisions 0022, 0028, 0060).
* **UI sounds.**
* **System updates on hardware.** A/B with automatic rollback, from signed
  OCI releases ([decision 0054](decisions/0054-system-updates.md)), tested
  so far in unit tests only; the Pi 3 has no automatic rollback.
* **Hardware decoding on the Raspberry Pi.** The `rpi4` and `rpi5` boards
  decode HEVC on the SoC's decoder (decision 0045), the `rpi3` board H.264
  on its firmware's (decision 0053); none of the three has run on hardware
  yet.
