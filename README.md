<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/lockup-chalk.svg">
  <source media="(prefers-color-scheme: light)" srcset="brand/lockup.svg">
  <img src="brand/lockup.svg" width="340" alt="Matte">
</picture>

**A small Linux operating system that turns a mini PC into a TV box, and decides for itself what every part of it does.**

[![Latest release](https://img.shields.io/github/v/release/RichardDorian/tvos)](https://github.com/RichardDorian/tvos/releases/latest)
![Status: experimental](https://img.shields.io/badge/status-experimental-orange)
![Platform: x86-64](https://img.shields.io/badge/platform-x86--64-blue)

[Try it](#try-it-in-a-virtual-machine) · [Install it](#install-it-on-a-pc) · [Features](#what-works) · [How it works](#how-it-works) · [Build it](#build-it)

![The Matte home screen: a featured film full screen, the apps row below](docs/home.png)

</div>

Plug in a USB drive or put in a disc, pick a film, and the TV switches to
the film's own refresh rate, and to HDR if the film has it. The sound can go
to your receiver bit for bit. There is no desktop underneath: no systemd, no
X11 or Wayland, no PipeWire. A custom kernel, our own init and a handful of
Rust services do the work, in a download of under 80 MB.

Every behaviour of the box is a decision written down in this repository,
with its reasons: see the [decision records](docs/decisions/).

> [!WARNING]
> Matte is experimental. It comes with Files, Live TV, DVD/Blu-ray, IPTV, Settings and the App Store;
> the App Store installs the other apps, so far
> [Jellyfin](https://github.com/DimMarr/matte-jellyfin) (your own server's
> films and shows). There are no streaming services' apps yet (apps can be
> written: see [docs/apps](docs/apps/)), no media library of the box's own
> and no automatic updates. See [what's missing](#not-yet).

## Try it in a virtual machine

You need an x86-64 Linux PC with QEMU (`qemu-system-x86_64`, with its GTK
display), zstd and write access to `/dev/kvm`: without KVM the VM is very slow
and may not start. Nothing is installed on the host. Download the QEMU
archive and its `.sha256` from the
[latest release](https://github.com/RichardDorian/tvos/releases/latest), then:

```sh
sha256sum -c matte-*-qemu.tar.zst.sha256
tar --zstd -xf matte-*-qemu.tar.zst
cd matte-*-qemu/
./run-qemu.sh
```

Use the arrows, Enter and Esc ([all keys](#controls)). `./run-qemu.sh
--gpu virgl` gives the VM a 3D GPU (drawn by the host's OpenGL), so the UI
is drawn by the GPU as on a box; without it the CPU draws. The virtual
machine has no GPU decoding, so judge playback on a real PC. Its sound goes
through PipeWire (`./run-qemu.sh --audio pa` for PulseAudio). Release images
don't include the artwork shown above: Home has a plain background.

## Install it on a PC

| Board | Hardware | UI drawn by | Video decoding |
| --- | --- | --- | --- |
| `intel` | Intel integrated graphics, Skylake (2015) to Meteor Lake / Arrow Lake | GPU (Mesa iris) | GPU (VA-API) |
| `amd` | Ryzen with a Radeon 780M; other GPUs need their firmware added | GPU (Mesa radeonsi) | GPU (VA-API, Mesa) |
| `nvidia` | NVIDIA graphics card, Turing (GTX 16xx, RTX 20xx) and newer; carries NVIDIA's driver ([notes](external/board/nvidia/README.md)), untested on hardware | GPU (NVIDIA's OpenGL ES) | GPU (NVDEC through VA-API) |
| `rpi3` | Raspberry Pi 3 Model B, B+, A+ (SD card or USB drive) | GPU (Mesa vc4, OpenGL ES 2) | H.264 on the firmware's decoder (untested on hardware), the rest on the CPU |
| `rpi4` | Raspberry Pi 4, Pi 400, Compute Module 4 (SD card or USB drive) | GPU (Mesa v3d) | HEVC on the SoC's decoder (untested on hardware), H.264 on the CPU |
| `rpi5` | Raspberry Pi 5, Pi 500, Compute Module 5 (SD card, USB or NVMe drive) | GPU (Mesa v3d) | HEVC on the SoC's decoder (untested on hardware), H.264 on the CPU |
| `qemu` | Virtual machine | GPU with `--gpu virgl` (Mesa virgl), else CPU | CPU |

The UI is drawn by the GPU with OpenGL ES wherever it can, and by the CPU
when it can't (no driver, EGL failing): `renderer` in
[`policy/display-modes.toml`](policy/display-modes.toml) or
`matte.renderer=software` on the kernel command line choose the CPU, and
Settings > Diagnostics says which draws
([0044](docs/decisions/0044-rendering.md)). The GPU paths have run in QEMU
and on an Intel Meteor Lake PC; the AMD and Raspberry Pi ones haven't run
on hardware yet. The `rpi3` board's GPU has OpenGL ES 2 only: it draws the
UI and composes 8-bit video, and HDR is tone-mapped by the CPU
([0053](docs/decisions/0053-raspberry-pi-3.md)).

Wi-Fi works only on the `intel` board, with an Intel AX200, AX201, AX210 or
AX211 card; so does that card's Bluetooth. The `amd` board has no Wi-Fi driver
and no built-in Bluetooth firmware: use Ethernet.
The [Intel board notes](external/board/intel/README.md) list what is and
isn't covered. The `rpi4` board has Wi-Fi, Bluetooth and HDMI-CEC built in
but hasn't run on hardware yet; the player decodes HEVC with the Pi's
decoder through Raspberry Pi's FFmpeg patches, H.264 on the CPU
([notes](external/board/rpi4/README.md)). The same goes for the `rpi5`
board, whose only hardware decoder is HEVC
([notes](external/board/rpi5/README.md)). The `rpi3` board decodes H.264
up to 1080p with the firmware's decoder, which its CPU can't, and has
Wi-Fi, Bluetooth and HDMI-CEC built in; it hasn't run on hardware either
([notes](external/board/rpi3/README.md)).

Matte runs from the USB stick and installs nothing on the PC's internal disk,
but it mounts the partitions it can read there, read-only, and shows them in
Files. Mounting an ext4 partition that wasn't cleanly unmounted can still
replay its journal, so don't boot the stick on a PC whose Linux is hibernated.

Download the image for your board from the
[latest release](https://github.com/RichardDorian/tvos/releases/latest), then
write it to a stick:

```sh
lsblk                                # find the stick; check its size and name
sudo umount /dev/sdX*                # if any of its partitions are mounted
xz -dc matte-*-intel.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync status=progress
```

> [!CAUTION]
> This erases everything on `/dev/sdX`. Check the device name twice.

Turn Secure Boot off (the kernel isn't signed) and choose the stick in the
PC's boot menu, often F12, F10 or Esc.

## What works

![Settings, Display: resolution, refresh rate, HDR, tone mapping and frame rate matching](docs/settings.png)

| | |
| --- | --- |
| **Picture** | Refresh rate matched to the content, VRR where the GPU drives it ([0004](docs/decisions/0004-refresh-rate.md)); HDR10 and HLG output ([0013](docs/decisions/0013-hdr-output.md)), or tone mapping with four curves on SDR screens ([0012](docs/decisions/0012-tone-mapping.md)); GPU-decoded frames go to a display plane without a copy ([0017](docs/decisions/0017-video-planes.md)), or, when no plane takes them, are drawn under the UI by the GPU, HDR tone-mapped there by a shader ([0044](docs/decisions/0044-rendering.md)) |
| **Sound** | Dolby Digital, Dolby Digital Plus, TrueHD, DTS and DTS-HD passthrough over HDMI ([0014](docs/decisions/0014-audio-passthrough.md)); HDMI, analog, USB and Bluetooth outputs, each with its own settings ([0010](docs/decisions/0010-audio-per-device.md)); volume of outputs that get PCM only ([0015](docs/decisions/0015-volume.md)), otherwise on the TV or receiver; Bluetooth codecs SBC, AAC, aptX, aptX HD and LDAC, chosen per device ([0021](docs/decisions/0021-bluetooth-codecs-profiles.md)) |
| **Playback** | One FFmpeg-based player with our own clock and A/V sync; audio and subtitle track choice ([0003](docs/decisions/0003-player.md)), text subtitles in the size, colour and background the viewer chooses ([0050](docs/decisions/0050-subtitle-style.md)); seeking moves the playhead first, with the app's trickplay pictures above it ([0030](docs/decisions/0030-seeking-and-trickplay.md)) |
| **Files** | FAT32, exFAT, NTFS and ext4, on USB and internal drives, mounted read-only ([0008](docs/decisions/0008-user-drives.md)) |
| **Discs** | DVDs and Blu-rays without copy protection, from USB or SATA drives: the main title, the others, chapters and track languages from the disc, resumed where they were left; no menus yet ([0033](docs/decisions/0033-discs.md)) |
| **Input** | Remotes, keyboards and game controllers over USB ([0005](docs/decisions/0005-usb-devices.md), [0018](docs/decisions/0018-input-devices.md)) or Bluetooth ([0011](docs/decisions/0011-bluetooth.md)); the TV's own remote through HDMI-CEC; battery levels, with a warning when one runs low ([0036](docs/decisions/0036-device-batteries.md)) |
| **Network** | Ethernet, and, on the `intel` board, Wi-Fi with WPA2/WPA3 Personal ([0009](docs/decisions/0009-wifi.md)); WireGuard VPN, from a file on a USB drive or typed in, with a kill switch ([0032](docs/decisions/0032-wireguard.md)); the clock set from the network, in the time zone chosen ([0035](docs/decisions/0035-network-time.md)) |
| **Interface** | Drawn by the GPU (Slint's FemtoVG on OpenGL ES), by the CPU where the GPU can't ([0044](docs/decisions/0044-rendering.md)); made for a D-pad at three metres; Home, Quick settings with notifications and a sleep timer ([0049](docs/decisions/0049-sleep-timer.md)), and Diagnostics showing what the TV and audio devices report |
| **Live TV** | A guide of every channel channel providers publish, as Google TV's Live tab: what is on now, filters, favourites, channels down and time across; the focused channel playing muted in a corner; zapping, a now/next banner and a channel list over the picture; pausing live TV, rewinding and going back to live (kept in memory, or on disk by policy); On now on Home. IPTV, the first provider, reads M3U playlists (an address or a USB drive) and their XMLTV guide; MPEG-TS over HTTP and HLS (AES-128 too) play ([0034](docs/decisions/0034-live-tv.md), [docs/apps/live-tv.md](docs/apps/live-tv.md)) |
| **Apps** | Each app its own process drawing its own UI, on the GPU when the shell does (its buffers shown as they are, no copy), with the system's player, rows on Home and links between apps; Files, Live TV, DVD/Blu-ray, IPTV, Settings and the App Store come with the system, the others live in their own repositories; data kept in LocalStorage and CacheStorage, emptied when the disk runs short ([0022](docs/decisions/0022-apps.md), [0031](docs/decisions/0031-app-storage.md), [docs/apps](docs/apps/)) |
| **App Store** | Installs, updates and removes apps from repositories: [matte-repo.toml](matte-repo.toml), the official one, and those the viewer adds; each app from its latest GitHub release, checked with its SHA-256 ([0028](docs/decisions/0028-app-store-repositories.md), [0029](docs/decisions/0029-app-packages.md)) |
| **Jellyfin** | From the App Store: films and shows from a Jellyfin server, played directly by the system's player and resumed where they were left ([0024](docs/decisions/0024-jellyfin.md), [DimMarr/matte-jellyfin](https://github.com/DimMarr/matte-jellyfin)) |
| **Encore** | From the App Store: Spotify on the TV, made for the remote (Home, search, your library, albums, artists, playlists, podcasts, Now Playing and Up Next), or the TV as a Spotify Connect speaker, with Spotify's own Soloist player; apps can play sound they make themselves while they stay on screen ([0041](docs/decisions/0041-encore.md), [GhadiSaab/tvos-encore](https://github.com/GhadiSaab/tvos-encore)) |

### Not yet

- **Apps and content:** streaming apps, a media library, search, user
  profiles, a photo viewer. Home's featured titles are a fixed list
  ([0016](docs/decisions/0016-home-featured.md)).
- **Playback:** picture subtitles in separate files (`.sup`, `.idx`/`.sub`);
  disc menus, and copy-protected discs (no descrambler is shipped).
- **Live TV:** DASH, HLS sound in separate renditions, DVB tuners,
  reminders and recordings.
- **Connectivity:** IPv6, OpenVPN, Tailscale, Enterprise Wi-Fi, anything
  that uses a Bluetooth headset's microphone (the profile is there, off),
  Bluetooth LE Audio.
- **System:** updates, UI sounds.

## Controls

| Key | Action |
| --- | --- |
| Arrows, Enter | Move, OK |
| Hold Enter on an app | Its options: move it on Home, take it off Home (it stays in All apps) or put it back ([0023](docs/decisions/0023-home-apps-arranged.md)) |
| Esc or Backspace | Back |
| H | Home |
| M | Quick settings; audio and subtitles in the player |
| Space | Play or pause (live TV too: it plays on from where it was paused) |
| Left, Right in the player | 10 s back, 30 s on; in live TV, within what was kept since the pause, past the end back to live |
| T | Audio and subtitles |
| I | Playback information |
| P | Power |
| Page Up, Page Down | Next and previous channel in live TV |
| G | Live TV's channel list |
| Volume and mute keys | Volume, here or on the TV or receiver over CEC |

Remotes use their navigation and media buttons. Controllers use the D-pad,
hat or left stick. A TV remote needs CEC enabled on the TV and a CEC adapter
on the box, such as a Pulse-Eight USB adapter. The physical
keyboard layout (US QWERTY, French AZERTY or German QWERTZ) is chosen in
Settings > Remotes & devices.

## How it works

```mermaid
flowchart TD
    init["matte-init (PID 1): starts and supervises every service"]
    init --> shell["shell: display, input, UI"]
    init --> player["player: FFmpeg, clock, A/V sync"]
    init --> audiod["audiod: audio outputs"]
    init --> netd["netd: Ethernet, Wi-Fi, VPN"]
    init --> btd["btd: Bluetooth"]
    init --> devd["devd: USB, drives, discs"]
    init --> cecd["cecd: HDMI-CEC"]
    player -. "video frames" .-> shell
```

- **The shell owns the screen.** It drives KMS and reads evdev directly;
  Slint only renders, with the GPU through our own EGL and GBM, or with the
  CPU ([0002](docs/decisions/0002-shell-owns-display.md),
  [0044](docs/decisions/0044-rendering.md)). Apps draw their own UI, on the
  GPU into buffers the shell shows as they are, or into memory, and get
  actions, never devices ([0022](docs/decisions/0022-apps.md)).
- **Sound goes straight to ALSA**, with no sound server to resample or
  reroute it; the player resamples only when the output needs it ([0001](docs/decisions/0001-no-pipewire.md)).
- **No kernel modules, no udev, no systemd.** If a driver isn't chosen at
  build time, it isn't there ([0006](docs/decisions/0006-no-udev-no-systemd.md)).
- **Policy is data.** Display modes, audio formats, storage, key maps and
  apps are TOML files in [`policy/`](policy/).

[docs/architecture.md](docs/architecture.md) has the whole picture.

## Build it

Clone with the pinned Buildroot submodule and install
[just](https://github.com/casey/just):

```sh
git clone --recurse-submodules https://github.com/RichardDorian/tvos.git
cd matte
just            # list every task
```

**On your PC.** Needs Rust 1.95 or newer, a C compiler, and the development
headers of FFmpeg, libass, alsa-lib, libbluray and libdvdread (libva is
optional).

```sh
just test         # unit tests
just run-desktop  # every service on this PC, the shell in a window
just screenshots  # render the UI into shots/
```

**Images.** Needs [Buildroot's host packages](https://buildroot.org/downloads/manual/manual.html#requirement)
and 15 to 20 GB of disk per board. The first build is long.

```sh
just image              # QEMU image
just run-qemu           # boot it in a window (--gpu virgl: with a 3D GPU)
just smoke              # boot it headless, drive it with keys, check it,
                        # without 3D and with virgl
just libvirt            # install it as a VM in virt-manager

just image intel        # or amd, rpi3, rpi4, rpi5
just efi-test intel     # boot it under UEFI in QEMU (no GPU there)
just flash intel /dev/sdX
```

Every script and recipe takes options, not environment variables, and
`--help` says which: `just run-qemu --cpus 4 --mem 4G`, `--net bridge`,
`--audio pa`, `--data other.ext4`... While the VM runs,
`tools/vm-top.py` in another terminal shows its CPU, memory and disks
live. On the box itself, Settings > Diagnostics > Show system stats puts
CPU, memory, load and temperature in a corner of the screen:

![Settings, Diagnostics: Show system stats on, its figures in the top left corner](docs/diagnostics.png)

![Home with Show UI frame rate and Show system stats on, both in the top left corner](docs/system-stats.png)

`just image intel-dev`, `amd-dev`, `rpi3-dev`, `rpi4-dev` and `rpi5-dev` build development variants,
with logs on screen and kept on the stick. They and the QEMU image have a
root shell on the serial port; the release images have no shell at all.

Pushing a tag builds every board's image and attaches it to a
[release](.github/workflows/release.yml).

<details>
<summary>Repository layout</summary>

```
buildroot/   Buildroot, pinned, never edited
external/    BR2_EXTERNAL: defconfigs, boards (kernel configs, images), packages
src/         Rust workspace
  bin/       init, shell, player, netd, btd, devd, audiod, cecd
  apps/      the system's apps: files, tv, discs, iptv, settings, store
  lib/       display, media, av, playback, disc, live, alsa, dbus, input, ipc,
             http, policy, settings, storage, picture, watch, wireguard,
             app (the app SDK, with the design system's .slint files), app-build
  ui/        the shell's .slint screens
examples/    an app built outside the workspace
policy/      what the box supports, as data
assets/      fonts, featured titles
docs/        architecture, decision records, the app API (docs/apps)
tools/       configure, flash, test and development scripts
tests/       media expectations, hardware test plans
```

</details>

## Contributing

[Issues](https://github.com/RichardDorian/tvos/issues) and pull requests are
welcome. Reports from real hardware are especially useful: say which board
image, PC, GPU and TV or receiver you use, and what Settings > Diagnostics
shows. Before a pull request, run `just test`, and `just smoke` if it changes
what the box does. A change to a documented behaviour updates its decision
record too.

## License

Matte is free software under the [GNU General Public License, version 3
or later](LICENSE) (`GPL-3.0-or-later`): you may use, change and share it,
and anyone who ships it, changed or not, must offer its source under the
same license. The shell's UI toolkit, [Slint](https://slint.dev), is free
on devices only under the GPL 3.0, which is one reason for this choice.

The bundled Inter and Space Grotesk fonts are under the
[SIL Open Font License](assets/fonts/OFL.txt). Images also contain
third-party software (Linux, FFmpeg, BlueZ and others) under their own
licenses.
