#!/bin/sh
# Raspberry Pi 3: the boot partition (bootcode.bin and the firmware, config.txt,
# Image, device trees, the KMS overlay), squashfs root and ext4 data partition,
# assembled by genimage into disk.img (board/rpi3/genimage.cfg).
set -eu
BINARIES_DIR="${BINARIES_DIR:?}"
if [ ! -f "$BINARIES_DIR/data.ext4" ]; then
    dd if=/dev/zero of="$BINARIES_DIR/data.ext4" bs=1M count=256 status=none
    "$HOST_DIR/sbin/mkfs.ext4" -q -L data -b 4096 -O verity,quota,project "$BINARIES_DIR/data.ext4"
fi
# Post-image scripts run from Buildroot's top directory.
exec support/scripts/genimage.sh -c "$BR2_EXTERNAL_MATTE_PATH/board/rpi3/genimage.cfg"
