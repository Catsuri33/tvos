# TV OS

A Linux TV operating system where every behaviour of the box is a decision
written down in this repository: the kernel config, the policy files, the
init, and a small set of services in Rust. Nothing is configured by
defaults we did not choose; plugging in something we did not decide to
support does nothing (and says so).

The UI follows the **TV OS design system** (dark, one accent, white focus,
built for a D-pad at three metres) and is drawn with Slint as a renderer
only: the shell owns the display through KMS and reads input from evdev.

![The TV OS home screen: a featured film full screen, the apps row below](docs/home.png)

## Layout

```
buildroot/   Buildroot, pinned (2026.08.2), never edited
external/    BR2_EXTERNAL: defconfigs, boards (kernel configs, images), tvos package
src/         Rust workspace
  bin/       init, shell, player, netd, btd, devd, audiod, cecd
  lib/       display, media, av, alsa, input, ipc, policy, settings
  ui/        .slint files: theme tokens, components, screens
policy/      what the box supports, as data
assets/      fonts (Inter, Space Grotesk; OFL)
docs/        architecture.md, decisions/
tools/       configure.sh, kernel-config.sh, qemu-smoke.py, efi-boot-test.py,
             make-edid.py, make-test-drive.sh, flash.sh, dev configs
tests/       media.toml (clip expectations), hardware/ test plans
justfile     build, test, run, image, smoke
```

## Use it

```sh
just test            # unit tests (Rust workspace)
just run-desktop     # all services on this PC; shell in a window, daemons observe-only
just screenshots     # headless UI renders into shots/
just image           # Buildroot image for QEMU (output/qemu/images)
just run-qemu        # boot it in a window (arrows, Enter, Esc, Home, Menu)
just libvirt         # same image as a 'tvos' VM in virt-manager (qemu:///system)
just smoke           # boot headless, drive it with keys, check it
just image amd       # disk image for an AMD Ryzen mini PC
just image intel     # disk image for Intel iGPU PCs/laptops (external/board/intel/README.md)
just efi-test intel  # boot it under UEFI in QEMU (no GPU there)
just flash intel /dev/sdX   # write it to a USB stick
```

The QEMU image and the development builds (`just image intel-dev`,
`amd-dev`) have a root shell on the serial port: the terminal `just run-qemu`
runs in, or `ttyS0` at 115200 on a PC. Release images have no shell at all.

Pushing a tag builds the release images of every board on GitHub Actions
(`.github/workflows/release.yml`) and attaches them to a release named after
the tag: `tvos-<tag>-intel.img.xz` and `tvos-<tag>-amd.img.xz` (decompress
with `xz -d`, then `tools/flash.sh <img> /dev/sdX`), and
`tvos-<tag>-qemu.tar.zst` (unpack, then `run-qemu.sh`), each with a
`.sha256`.

Keyboard keys (desktop, the QEMU window, any USB or Bluetooth keyboard):
arrows, Enter = OK, Esc/Backspace = Back, H = Home, M = Menu (quick
settings; in the player, audio & subtitles), Space = play/pause, P = power,
I = playback information, T = audio & subtitles.

Choose the physical keyboard layout in Settings > Bluetooth & accessories:
US QWERTY (default), French AZERTY or German QWERTZ. The desktop window
uses the host's layout. Remotes use their navigation and media buttons,
and controllers can navigate with the D-pad, hat or left stick. A TV
remote that uses HDMI-CEC needs CEC enabled on the TV and a CEC adapter
on the box, such as a Pulse-Eight USB adapter.

## State

Working:

- boot straight into the UI with nothing else drawn; Home, All apps, Quick
  settings, Settings and the player from the design system; D-pad
  navigation; settings on the data partition; supervised services; clean
  power off and reboot;
- input: any USB keyboard, remote or game controller (no allowlist), and
  Bluetooth controllers, keyboards and remotes paired from Settings
  (docs/decisions/0005-usb-devices.md, 0011-bluetooth.md, 0018-input-devices.md); CEC remote keys
  and One Touch Play where the kernel exposes a CEC device;
- display: the TV's modes, refresh-rate matching for content, VRR where the
  GPU drives it (docs/decisions/0004-refresh-rate.md);
- playback: one player for everything (videos and music from Files),
  FFmpeg with VA-API on Intel GPUs, our own clock and A/V sync
  (docs/decisions/0003-player.md);
- audio outputs: HDMI (by ELD), analog, USB headsets and DACs, Bluetooth
  headphones and speakers, each with its own settings
  (docs/decisions/0010-audio-per-device.md); the volume of outputs that
  get PCM only, from the volume keys
  (docs/decisions/0015-volume.md);
- network: Ethernet (DHCP) and Wi-Fi (WPA2/WPA3 Personal through iwd, with
  an on-screen keyboard for the password; docs/decisions/0009-wifi.md);
- Files: USB drives (FAT32, exFAT, NTFS, ext4) mounted read-only by devd;
  the system's own partitions are never shown
  (docs/decisions/0008-user-drives.md);
- Home: featured films and series full screen, taking turns, with the
  apps along the bottom (docs/decisions/0016-home-featured.md; a fixed
  stand-in list for now);
- notifications with a history in Quick settings (unread count on Home);
  Settings > Diagnostics with what the TV and audio devices report (EDID,
  ELD, USB and codec descriptors).

The only apps are Files and Settings. Not yet: a media library (no recently
played or continue watching on Home), search, profiles, HDR output
and tone mapping, audio passthrough to receivers, picture subtitle files
(.sup), a photo viewer, Enterprise Wi-Fi, Bluetooth headset microphones and codecs beyond
SBC, UI sounds, updates, Raspberry Pi 5.
See [docs/architecture.md](docs/architecture.md) and
[docs/decisions/](docs/decisions/).
