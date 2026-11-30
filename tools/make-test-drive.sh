#!/bin/sh
# Build a USB-stick image for testing Files: MBR with a FAT32 partition
# labelled MOVIES (folders and small sample files) and an empty exFAT
# partition labelled TRIP. No root needed (mtools writes into the image).
#   tools/make-test-drive.sh <out.img>
set -eu
OUT="$1"
rm -f "$OUT"
truncate -s 240M "$OUT"
# 1 MiB alignment; p1 FAT32 (0x0c) 160 MiB, p2 exFAT (0x07) the rest.
printf 'label: dos\nstart=2048, size=327680, type=c\nstart=329728, type=7\n' | sfdisk -q "$OUT"
P1=$((2048 * 512))
P2=$((329728 * 512))
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

truncate -s $((327680 * 512)) "$TMP/p1"
mkfs.vfat -F 32 -n MOVIES "$TMP/p1" >/dev/null
export MTOOLS_SKIP_CHECK=1
mmd -i "$TMP/p1" ::Movies "::Movies/Copper Coast" "::TV Shows" "::TV Shows/Night Shift" "::TV Shows/Night Shift/Season 2" ::Photos "::System Volume Information"
# A real clip for the player: 4 s, 1280x720 at 30000/1001, H.264 + AAC.
# The other "videos" are random bytes: the player must refuse them.
ffmpeg -v error -f lavfi -i "testsrc2=size=1280x720:rate=30000/1001:duration=4" \
    -f lavfi -i "sine=frequency=330:beep_factor=2:duration=4" \
    -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 2 -shortest "$TMP/clip.mkv"
mcopy -i "$TMP/p1" "$TMP/clip.mkv" "::Movies/Arrival at Dawn.mkv"
for f in "Movies/Copper Coast/Copper Coast.mp4" "Movies/Copper Coast/Copper Coast.en.srt" "Photos/IMG_2001.jpg" "README.txt"; do
    head -c 4096 /dev/urandom > "$TMP/f"
    mcopy -i "$TMP/p1" "$TMP/f" "::$f"
done
for i in 01 02 03 04 05 06 07 08 09 10 11 12; do
    head -c 2048 /dev/urandom > "$TMP/f"
    mcopy -i "$TMP/p1" "$TMP/f" "::TV Shows/Night Shift/Season 2/Night Shift S02E$i.mkv"
done
dd if="$TMP/p1" of="$OUT" bs=1M seek=$((P1 / 1048576)) conv=notrunc,sparse status=none

truncate -s $((240 * 1048576 - P2)) "$TMP/p2"
mkfs.exfat -q -L TRIP "$TMP/p2" >/dev/null 2>&1 || mkfs.exfat -L TRIP "$TMP/p2" >/dev/null
dd if="$TMP/p2" of="$OUT" bs=512 seek=329728 conv=notrunc,sparse status=none
