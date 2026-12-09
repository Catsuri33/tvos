# Raspberry Pi 5 board

For the Raspberry Pi 5 Model B (any memory size), the Pi 500 and the Compute
Module 5 on its IO board. Booted by the Pi's EEPROM bootloader from the SD
card, a USB drive or an NVMe drive; no bootloader of ours. Raspberry Pi's
kernel, not mainline, at the same commit as the Pi 4's
([decision 0043](../../../docs/decisions/0043-raspberry-pi-5.md)).

```sh
just image rpi5                  # output/rpi5/images/disk.img
just flash rpi5 /dev/sdX         # write it to an SD card, USB or NVMe drive
```

Development variant, for when something doesn't work:

```sh
just image rpi5-dev              # output/rpi5-dev/images/disk.img
just flash rpi5-dev /dev/sdX
```

It has a root shell on the debug UART (the 3-pin JST connector between the
HDMI ports: `ttyAMA10`, 115200 8N1, 3.3 V, no password; the kernel log goes
there too, also in release images), shows the kernel and every service's log
on screen, and keeps each boot's logs on the card's data partition
(`log/boot-N/`, as on the other boards: `just hw-logs` copies them with the
card plugged into a PC).

## The disk

GPT, three partitions: `boot` (FAT, 64 MiB: [`config.txt`](config.txt), the
kernel `Image`, the device trees of the Pi 5 (C1 and D0 steppings), Pi 500,
CM5 and CM5 Lite, and the `vc4-kms-v3d-pi5` overlay; no VideoCore firmware,
it's in the EEPROM), `rootfs` (squashfs, read-only) and `data` (ext4,
settings and apps).

The kernel's command line is built in (`CONFIG_CMDLINE_FORCE`): there is no
`cmdline.txt`, and what the firmware adds to the command line (among it
`cgroup_disable=memory`, which would break the app sandbox's limits) is
ignored.

Booting from USB or NVMe is the EEPROM's `BOOT_ORDER` (Raspberry Pi Imager,
"Bootloader"). With a power supply other than the official 5 A one, the
firmware limits the USB ports to 600 mA and won't boot from USB unless
`usb_max_current_enable=1` is added to `config.txt`; it isn't set here, as
it's only safe with a supply that can deliver it.

## What works, what doesn't

Built and configured, not yet run on hardware:

| | |
| --- | --- |
| Display | Both HDMI ports through vc4 (KMS), each up to 4Kp60. The UI draws on the GPU (v3d, Mesa; decision 0044), on the CPU if the GPU can't. |
| Sound | HDMI audio (vc4), USB audio, Bluetooth A2DP. The Pi 5 has no analog jack. |
| HDMI-CEC | Built into vc4: `/dev/cec0` (HDMI 0) and `/dev/cec1` (HDMI 1). No adapter needed. |
| Network | Gigabit Ethernet (RP1's Cadence GEM, Broadcom PHY), Wi-Fi (CYW43455, `brcmfmac`), firmware built into the kernel. |
| Bluetooth | The same chip, on the SoC's UART (`hci_uart`, BCM protocol). |
| Storage | The SD card, NVMe on the PCIe connector (M.2 HAT), USB drives (RP1's two USB 3 controllers). |
| Cooling | The Active Cooler or case fan, on RP1's PWM, by the device tree's trip points. |
| Power button | `KEY_POWER`, the same action as a remote's power key. |
| Video decoding | **HEVC on the SoC's decoder, not yet seen on hardware.** `rpi-hevc-dec` (up to 4Kp60, 10-bit) through Raspberry Pi's FFmpeg patches; its frames go on a vc4 plane ([0045](../../../docs/decisions/0045-raspberry-pi-decoding.md)). The Pi 5 has no H.264 decoder: H.264 is decoded on the CPU, which keeps up at 1080p. |

App Store apps are built per architecture: one published for `x86_64` only
(Jellyfin, Encore so far) isn't offered here.

QEMU has no Raspberry Pi 5 machine.

## Kernel

`raspberrypi/linux`, branch `rpi-7.3.y`, pinned to a commit in
[`matte_rpi5_defconfig`](../../configs/matte_rpi5_defconfig), the same as the
Pi 4's. Configured like the other boards: `tinyconfig`, then
[`board/common/linux.fragment`](../common/linux.fragment), then
[`linux.fragment`](linux.fragment), firmware from
[`firmware.list`](firmware.list). After moving the pin (in both Pi
defconfigs):

```sh
just kernel-config rpi5          # regenerates linux.config from the pinned tarball
```
