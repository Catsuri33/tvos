# Architecture

TV OS is a normal Linux base, configured deliberately, with a small core of
our own code where display, video timing, input and audio decisions happen.
Rule: use software that does work when told and exposes its decisions as
settings we control; own the code wherever policy lives.

## Layers

| Layer | What | Who decides |
|---|---|---|
| Firmware / boot | UEFI boots the kernel's EFI stub directly (no menu); QEMU boots `-kernel` | board config |
| Kernel | tinyconfig + one fragment per board, no modules | `external/board/*/linux.fragment` |
| PID 1 | `tvos-init`: mounts, ordered start, supervision, shutdown | `/etc/tvos/services.toml` |
| Policy | display modes, audio formats, storage, keymaps | `policy/*.toml` |
| Services | `shell`, `netd`, `devd`, `player`, `audiod`, `cecd` | our code |
| UI | Slint, used only as a renderer; we own KMS and evdev | `src/ui/*.slint` |

## Processes

```
                 tvos-init (PID 1)
   ┌──────────┬─────────┼──────────┬──────────┬──────────┐
 shell      netd      devd      player     audiod     cecd
 KMS+evdev  DHCPv4    netlink   clock,     ELD,       /dev/cec*
 Slint UI   links     USB plug  position   passthru   remote keys
   ▲  ▲        │         │         │          │          │
   │  └────────┴─────────┴─────────┴──────────┴──────────┘
   │        JSON lines over Unix sockets in /run/tvos
   └── evdev (/dev/input) for remotes, keyboards and controllers
```

* Every process owns one socket, `/run/tvos/<name>.sock`. Messages are the
  enums in `src/lib/ipc/src/proto.rs`, one JSON document per line.
* The shell owns the display (decision 0002). The player sends position and
  stream info; the shell decides display mode changes.
* A service that exits is restarted by init with backoff (100 ms doubling
  to 10 s). The shell is started first so the splash is on screen within a
  second of the kernel handing over.

## Boot, as the user sees it

1. Firmware logo (UEFI, or nothing in QEMU).
2. Kernel draws nothing: no VT, no fbcon, no logo; console on serial.
3. `tvos-init` starts the shell before anything else.
4. The shell keeps the firmware's display mode if `display-modes.toml`
   accepts it (no blanking), draws the splash as its first frame, then fades
   into Home after 1.2 s.
5. Panics are drawn by the kernel's DRM panic handler instead of a frozen
   frame.

## The UI

`src/ui/` holds the design system as Slint: `theme.slint` (tokens from the
"TV OS — Launcher & Design System" canvas), `components.slint` (buttons,
tiles, rows, switches, nav items, quick tiles, hints, toasts, dialog
buttons) and one file per screen. Everything is drawn at 1920x1080 and
scaled by the window scale factor for 2160p.

All focus and navigation logic is a pure state machine in
`src/bin/shell/src/nav.rs`; the `.slint` files only render it. That keeps
D-pad behaviour unit-tested and the views dumb.

Backends (`src/bin/shell/src/platform/`):

* `kms`: the device. Opens `/dev/dri/card*`, picks the mode, double-buffers
  dumb buffers with page flips, reads `/dev/input/event*` directly with key
  repeat at the design system's 8 steps/s.
* `desktop`: a winit window on a development PC; keyboard = remote.
* `headless`: renders PNGs from a scripted key sequence with simulated
  time; used for screenshots and UI regression checks.

## What this build does not do yet

Stated plainly so nothing pretends otherwise:

* **Video decoding.** The player has the real clock, state machine, IPC and
  display-mode matching, but plays a simulated stream (decision 0003).
* **Wi-Fi and Bluetooth.** Interfaces are reported and kept down.
* **UI sounds.** audiod refuses `PlaySound` instead of dropping it silently.
* **Apps.** The launcher's app list is fixed; apps without an implementation
  say so when opened.
* **Updates** (A/B with RAUC or SWUpdate).
* **Raspberry Pi 5 target.** Only the board notes exist.
