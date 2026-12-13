#!/bin/sh
# UEFI boards (amd, intel, nvidia): the EFI system partition holding slot
# A's kernel (EFI stub, built-in cmdline) and its fallback copy, two
# squashfs roots (B empty), the ext4 data partition, assembled by genimage
# into disk.img (decision 0054). matte.efi and rootfs.squashfs are also a
# system update's two layers.
set -eu
BINARIES_DIR="${BINARIES_DIR:?}"
cp "$BINARIES_DIR/bzImage" "$BINARIES_DIR/matte.efi"
if [ ! -f "$BINARIES_DIR/data.ext4" ]; then
    dd if=/dev/zero of="$BINARIES_DIR/data.ext4" bs=1M count=256 status=none
    "$HOST_DIR/sbin/mkfs.ext4" -q -L data -b 4096 -O verity,quota,project "$BINARIES_DIR/data.ext4"
fi
# Post-image scripts run from Buildroot's top directory.
exec support/scripts/genimage.sh -c "$BR2_EXTERNAL_MATTE_PATH/board/common/efi/genimage.cfg"
