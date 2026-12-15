#!/bin/sh
# Write a disk image to a removable drive, after confirmation.
#   tools/flash.sh <image> <device>     (just flash <board> /dev/sdX)
# Shows the device and asks for its name again before overwriting it.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
[ $# -eq 2 ] || { echo "usage: tools/flash.sh <image> <device>" >&2; exit 2; }
IMG="$1"; DEV="$2"
[ -f "$IMG" ] || { echo "no image at $IMG"; exit 1; }
[ -b "$DEV" ] || { echo "$DEV is not a block device"; exit 1; }
lsblk -o NAME,SIZE,MODEL,TRAN "$DEV"
printf 'Overwrite everything on %s with %s? Type the device name to confirm: ' "$DEV" "$IMG"
read -r answer
[ "$answer" = "$DEV" ] || { echo "aborted"; exit 1; }
# conv=sparse skips the all-zero blocks (the empty slot B, free space): about
# 125M written instead of the image's full size. Those areas keep the drive's
# old bytes, which nothing reads: slot B is only booted after updated writes
# it, and the filesystems' free space is unused.
# oflag=direct bypasses the page cache, so the progress counter tracks what the
# drive has written instead of racing ahead and then waiting silently in fsync.
sudo dd if="$IMG" of="$DEV" bs=4M iflag=fullblock oflag=direct conv=sparse,fsync status=progress
