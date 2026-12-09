#!/bin/sh
# UEFI boards (amd, intel): EFI system partition holding the kernel (EFI
# stub, built-in cmdline), squashfs root, ext4 data partition, assembled by
# genimage into disk.img.
set -eu
BINARIES_DIR="${BINARIES_DIR:?}"
cp "$BINARIES_DIR/bzImage" "$BINARIES_DIR/matte.efi"
if [ ! -f "$BINARIES_DIR/data.ext4" ]; then
    dd if=/dev/zero of="$BINARIES_DIR/data.ext4" bs=1M count=256 status=none
    "$HOST_DIR/sbin/mkfs.ext4" -q -L data -b 4096 -O verity,quota,project "$BINARIES_DIR/data.ext4"
fi
# Post-image scripts run from Buildroot's top directory.
exec support/scripts/genimage.sh -c "$BR2_EXTERNAL_MATTE_PATH/board/common/efi/genimage.cfg"
