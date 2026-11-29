#!/bin/sh
# Write a disk image to a removable drive, after confirmation.
set -eu
IMG="$1"; DEV="$2"
[ -f "$IMG" ] || { echo "no image at $IMG"; exit 1; }
[ -b "$DEV" ] || { echo "$DEV is not a block device"; exit 1; }
lsblk -o NAME,SIZE,MODEL,TRAN "$DEV"
printf 'Overwrite everything on %s with %s? Type the device name to confirm: ' "$DEV" "$IMG"
read -r answer
[ "$answer" = "$DEV" ] || { echo "aborted"; exit 1; }
sudo dd if="$IMG" of="$DEV" bs=4M conv=fsync status=progress
