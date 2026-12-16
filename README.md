<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/lockup-chalk.svg">
  <source media="(prefers-color-scheme: light)" srcset="brand/lockup.svg">
  <img src="brand/lockup.svg" width="340" alt="Matte">
</picture>

**A small Linux operating system that turns a mini PC or a Raspberry Pi into a TV box, and decides for itself what every part of it does.**

[![Latest release](https://img.shields.io/github/v/release/RichardDorian/tvos)](https://github.com/RichardDorian/tvos/releases/latest)
![Status: experimental](https://img.shields.io/badge/status-experimental-orange)
![Platforms: x86-64, arm64](https://img.shields.io/badge/platforms-x86--64%20%7C%20arm64-blue)

[Try it](#try-it-in-a-virtual-machine) · [Install it](#install-it-on-a-pc-or-a-raspberry-pi) · [Features](#what-works) · [How it works](#how-it-works) · [Build it](CONTRIBUTING.md)

![The Matte home screen: a featured film full screen, the apps row below](docs/home.png)

</div>

Plug in a USB drive or put in a disc, pick a film, and the TV switches to
the film's own refresh rate, and to HDR if the film has it. The sound can go
to your receiver bit for bit. There is no desktop underneath: no systemd, no
X11 or Wayland, no PipeWire. A custom kernel, our own init and a handful of
Rust services do the work, in a download of under 80 MB.

> [!WARNING]
> Matte is experimental. It comes with Live TV, Files, CD/DVD/Blu-ray, IPTV, Settings and the App Store;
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

## Install it on a PC or a Raspberry Pi

There is an image for each board: x86-64 PCs (`intel`, `amd`, `nvidia`)
and 64-bit Arm Raspberry Pis (`rpi3`, `rpi4`, `rpi5`).

| Board | Architecture | Hardware | UI drawn by | Video decoding |
| --- | --- | --- | --- | --- |
| `intel` | x86-64 | Intel integrated graphics, Skylake (2015) to Meteor Lake / Arrow Lake | GPU (Mesa iris) | GPU (VA-API) |
| `amd` | x86-64 | Ryzen with a Radeon 780M; other GPUs need their firmware added | GPU (Mesa radeonsi) | GPU (VA-API, Mesa) |
| `nvidia` | x86-64 | NVIDIA graphics card, Turing (GTX 16xx, RTX 20xx) and newer; carries NVIDIA's driver ([notes](external/board/nvidia/README.md)), untested on hardware | GPU (NVIDIA's OpenGL ES) | GPU (NVDEC through VA-API) |
| `rpi3` | arm64 | Raspberry Pi 3 Model B, B+, A+ (SD card or USB drive) | GPU (Mesa vc4, OpenGL ES 2) | H.264 on the firmware's decoder (untested on hardware), the rest on the CPU |
| `rpi4` | arm64 | Raspberry Pi 4, Pi 400, Compute Module 4 (SD card or USB drive) | GPU (Mesa v3d) | HEVC on the SoC's decoder (untested on hardware), H.264 on the CPU |
| `rpi5` | arm64 | Raspberry Pi 5, Pi 500, Compute Module 5 (SD card, USB or NVMe drive) | GPU (Mesa v3d) | HEVC on the SoC's decoder (untested on hardware), H.264 on the CPU |
| `qemu` | x86-64 | Virtual machine | GPU with `--gpu virgl` (Mesa virgl), else CPU | CPU |

The UI is drawn by the GPU with OpenGL ES wherever it can, and by the CPU
when it can't (no driver, EGL failing): `renderer` in
[`policy/display-modes.toml`](policy/display-modes.toml) or
`matte.renderer=software` on the kernel command line choose the CPU, and
Settings > Diagnostics says which draws. The GPU paths have run in QEMU
and on an Intel Meteor Lake PC; the AMD and Raspberry Pi ones haven't run
on hardware yet. The `rpi3` board's GPU has OpenGL ES 2 only: it draws the
UI and composes 8-bit video, and HDR is tone-mapped by the CPU.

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

On a Raspberry Pi, write the `rpi3`, `rpi4` or `rpi5` image the same way to
an SD card (or a USB drive) and boot the Pi from it: its own firmware starts
Matte, there is no boot menu or Secure Boot to change. A Pi 4 whose
bootloader EEPROM has never been updated may need that first (Raspberry Pi
Imager, "Bootloader"); the board notes above have the details.

## What works

![Settings, Display: resolution, refresh rate, HDR, tone mapping and frame rate matching](docs/settings.png)

| | |
| --- | --- |
| **Picture** | Refresh rate matched to the content, VRR where the GPU drives it; HDR10 and HLG output, or tone mapping with four curves on SDR screens; GPU-decoded frames go to a display plane without a copy, or, when no plane takes them, are drawn under the UI by the GPU, HDR tone-mapped there by a shader |
| **Sound** | Dolby Digital, Dolby Digital Plus, TrueHD, DTS and DTS-HD passthrough over HDMI; HDMI, analog, USB and Bluetooth outputs, each with its own settings; volume of outputs that get PCM only, otherwise on the TV or receiver; Bluetooth codecs SBC, AAC, aptX, aptX HD and LDAC, chosen per device |
| **Playback** | One FFmpeg-based player with our own clock and A/V sync; audio and subtitle track choice, text subtitles in the size, colour and background the viewer chooses; seeking moves the playhead first, with the app's trickplay pictures above it |
| **Files** | FAT32, exFAT, NTFS and ext4, on USB and internal drives, mounted read-only |
| **Music** | FLAC, MP3, AAC, Ogg, Opus and more from USB drives, audio CDs, and from apps: every tag, the cover, a queue with shuffle and repeat, no gap between pieces, and it goes on behind the other screens; lyrics in time with the music; names, covers and lyrics that are missing can be looked up online if you turn it on |
| **Discs** | DVDs and Blu-rays without copy protection, from USB or SATA drives: the main title, the others, chapters and track languages from the disc, resumed where they were left; no menus yet |
| **Input** | Remotes, keyboards and game controllers over USB or Bluetooth; the TV's own remote through HDMI-CEC; battery levels, with a warning when one runs low |
| **Network** | Ethernet, and, on the `intel` board, Wi-Fi with WPA2/WPA3 Personal; WireGuard VPN, from a file on a USB drive or typed in, with a kill switch; the clock set from the network, in the time zone chosen |
| **Interface** | Drawn by the GPU (Slint's FemtoVG on OpenGL ES), by the CPU where the GPU can't; made for a D-pad at three metres; Home, Quick settings with notifications and a sleep timer, and Diagnostics showing what the TV and audio devices report |
| **Live TV** | A guide of every channel channel providers publish, as Google TV's Live tab: what is on now, filters, favourites, channels down and time across; the focused channel playing muted in a corner; zapping, a now/next banner and a channel list over the picture; pausing live TV, rewinding and going back to live (kept in memory, or on disk by policy); the Live tab of Home, beside Home's own and Apps. IPTV, the first provider, reads M3U playlists (an address or a USB drive) and their XMLTV guide; MPEG-TS over HTTP and HLS (AES-128 too) play ([docs/apps/live-tv.md](docs/apps/live-tv.md)) |
| **Apps** | Each app its own process drawing its own UI, on the GPU when the shell does (its buffers shown as they are, no copy), with the system's player, rows on Home and links between apps; Files, DVD/Blu-ray, IPTV, Settings and the App Store come with the system, the others live in their own repositories; data kept in LocalStorage and CacheStorage, emptied when the disk runs short ([docs/apps](docs/apps/)) |
| **App Store** | Installs, updates and removes apps from repositories: [matte-repo.toml](matte-repo.toml), the official one, and those the viewer adds; each app from its latest GitHub release, checked with its SHA-256 |
| **Jellyfin** | From the App Store: films and shows from a Jellyfin server, played directly by the system's player and resumed where they were left ([DimMarr/matte-jellyfin](https://github.com/DimMarr/matte-jellyfin)) |
| **Encore** | From the App Store: Spotify on the TV, made for the remote (Home, search, your library, albums, artists, playlists, podcasts, Now Playing and Up Next), or the TV as a Spotify Connect speaker, with Spotify's own Soloist player; apps can play sound they make themselves while they stay on screen ([GhadiSaab/tvos-encore](https://github.com/GhadiSaab/tvos-encore)) |

### Not yet

- **Apps and content:** streaming apps, a media library, search, user
  profiles, a photo viewer. Home's featured titles are a fixed list.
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
| Hold Enter on an app | Its options: move it on Home, take it off Home (it stays in the Apps tab) or put it back |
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
  CPU. Apps draw their own UI, on the
  GPU into buffers the shell shows as they are, or into memory, and get
  actions, never devices.
- **Sound goes straight to ALSA**, with no sound server to resample or
  reroute it; the player resamples only when the output needs it.
- **No kernel modules, no udev, no systemd.** If a driver isn't chosen at
  build time, it isn't there.
- **Policy is data.** Display modes, audio formats, storage, key maps and
  apps are TOML files in [`policy/`](policy/).

[docs/architecture.md](docs/architecture.md) has the whole picture.

## Build it and contribute

Building from source, the development images, the repository layout and how
to send changes are in [CONTRIBUTING.md](CONTRIBUTING.md). Reports from real
hardware are especially welcome: open an
[issue](https://github.com/RichardDorian/tvos/issues).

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
