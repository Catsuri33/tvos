#!/bin/sh
# Runs on the copy of the target tree each filesystem image is made from
# (output/<board>/target stays as it is, so the kernel can be rebuilt).
set -eu
TARGET_DIR="$1"

# Firmware: the kernel has no modules and builds in the files it needs
# (board/<board>/firmware.list, CONFIG_EXTRA_FIRMWARE, read from
# target/lib/firmware at kernel build time). linux-firmware installs whole
# families (every iwlwifi API version, all of amdgpu, every Intel Bluetooth
# chip): over 100 MB the image would carry for nothing. Firmware for a
# device not in the lists can't load either way.
rm -rf "$TARGET_DIR/lib/firmware"
