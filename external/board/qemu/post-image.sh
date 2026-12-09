#!/bin/sh
# Builds the data partition and a launcher script for QEMU.
set -eu
BINARIES_DIR="${BINARIES_DIR:?}"

# 512 MiB ext4 data partition (settings, apps). Only created if missing,
# so settings survive rebuilds; delete it to reset the box. A smaller one
# from an older build is grown in place. Sparse: it takes only what's used.
DATA="$BINARIES_DIR/data.ext4"
DATA_SIZE=512M
if [ ! -f "$DATA" ]; then
    truncate -s "$DATA_SIZE" "$DATA"
    "$HOST_DIR/sbin/mkfs.ext4" -q -L data -b 4096 -O verity,quota,project "$DATA"
elif [ "$(stat -c %s "$DATA")" -lt "$(numfmt --from=iec "$DATA_SIZE")" ]; then
    # Never while a VM has it open: resizing a mounted ext4 from outside
    # corrupts it.
    if find /proc/[0-9]*/fd -lname "$(realpath "$DATA")" 2>/dev/null | grep -q .; then
        echo "post-image: $DATA is in use (a VM is running?): not growing it" >&2
    else
        truncate -s "$DATA_SIZE" "$DATA"
        # 1: errors fixed (a journal replayed), fine; more: stop.
        "$HOST_DIR/sbin/e2fsck" -fp "$DATA" >/dev/null || [ $? -eq 1 ]
        "$HOST_DIR/sbin/resize2fs" "$DATA" >/dev/null 2>&1
    fi
fi

install -m 0755 "$BR2_EXTERNAL_MATTE_PATH/board/qemu/run-qemu.sh" "$BINARIES_DIR/run-qemu.sh"
