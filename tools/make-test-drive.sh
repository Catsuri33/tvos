#!/bin/sh
# Build a USB-stick image for testing Files: MBR with a FAT32 partition
# labelled MOVIES (folders, small sample files and a VPN configuration) and
# an empty exFAT partition labelled TRIP. No root needed (mtools writes into
# the image).
#   tools/make-test-drive.sh <out.img>
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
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
mmd -i "$TMP/p1" ::Movies "::Movies/Copper Coast" "::TV Shows" "::TV Shows/Night Shift" "::TV Shows/Night Shift/Season 2" ::Music ::Photos "::System Volume Information"
# A real clip for the player: 12 s, 1280x720 at 24000/1001, H.264, two AAC
# tracks (English, French) and English subtitles (SRT), plus French
# subtitles in a file next to it. The other "videos" are random bytes: the
# player must refuse them.
printf '1\n00:00:00,500 --> 00:00:11,500\nARRIVAL AT DAWN\n\n' > "$TMP/en.srt"
printf '1\n00:00:00,500 --> 00:00:11,500\nARRIVÉE À L AUBE\n\n' > "$TMP/fr.srt"
ffmpeg -v error -f lavfi -i "testsrc2=size=1280x720:rate=24000/1001:duration=12" \
    -f lavfi -i "sine=frequency=330:beep_factor=2:duration=12" \
    -f lavfi -i "sine=frequency=550:beep_factor=2:duration=12" \
    -i "$TMP/en.srt" \
    -map 0 -map 1 -map 2 -map 3 \
    -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 2 -c:s srt -t 12 \
    -metadata:s:a:0 language=eng -metadata:s:a:1 language=fre -metadata:s:s:0 language=eng \
    "$TMP/clip.mkv"
mcopy -i "$TMP/p1" "$TMP/clip.mkv" "::Movies/Arrival at Dawn.mkv"
mcopy -i "$TMP/p1" "$TMP/fr.srt" "::Movies/Arrival at Dawn.fr.srt"
for f in "Movies/Copper Coast/Copper Coast.mp4" "Movies/Copper Coast/Copper Coast.en.srt" "Photos/IMG_2001.jpg" "README.txt"; do
    head -c 4096 /dev/urandom > "$TMP/f"
    mcopy -i "$TMP/p1" "$TMP/f" "::$f"
done
# An album for the music player (decision 0042): three FLAC files of 6 s,
# tagged, with a cover.
ffmpeg -v error -f lavfi -i "testsrc2=size=600x600" -frames:v 1 "$TMP/cover.png"
for i in 1 2 3; do
    ffmpeg -v error -y -f lavfi -i "sine=frequency=$((220 * i)):sample_rate=48000:duration=6" -i "$TMP/cover.png" \
        -map 0 -map 1 -c:a flac -c:v copy -disposition:v attached_pic \
        -metadata title="Tone $i" -metadata artist="The Breakwaters" -metadata album="Test Tones" \
        -metadata track="$i/3" -metadata date=2026 "$TMP/tone.flac"
    mcopy -i "$TMP/p1" "$TMP/tone.flac" "::Music/0$i.flac"
done
# A VPN for Settings to import: the box's end of the QEMU board's test
# server (services.d/vpn-testbed.toml). Test keys, used nowhere else.
mmd -i "$TMP/p1" ::wireguard
cat > "$TMP/vpn.conf" <<'EOF'
[Interface]
PrivateKey = uBhqbiTG+uLb7qVXQXj6ICzir+DYsyYSh/QiPQjNXmI=
Address = 10.99.0.2/32

[Peer]
PublicKey = lcnGnKdjNoL0SGDC70eezCMjT5d7tUhIMBfu3W9kp20=
Endpoint = 127.0.0.1:51820
AllowedIPs = 10.99.0.0/24
EOF
mcopy -i "$TMP/p1" "$TMP/vpn.conf" "::wireguard/Test VPN.conf"
# Live TV: a playlist for IPTV to add from the stick, its channels and
# guide on the host (tools/live-testbed.py; 10.0.2.2 from the QEMU VM).
cat > "$TMP/Channels.m3u" <<'M3U'
#EXTM3U url-tvg="http://10.0.2.2:8099/guide.xml"
#EXTINF:-1 tvg-id="one" tvg-chno="1" tvg-logo="http://10.0.2.2:8099/logo1.png" group-title="General",Test One
http://10.0.2.2:8099/one.ts
#EXTINF:-1 tvg-id="two" tvg-chno="2" tvg-logo="http://10.0.2.2:8099/logo2.png" group-title="News",Test Two
http://10.0.2.2:8099/two.ts
M3U
mcopy -i "$TMP/p1" "$TMP/Channels.m3u" "::Channels.m3u"
for i in 01 02 03 04 05 06 07 08 09 10 11 12; do
    head -c 2048 /dev/urandom > "$TMP/f"
    mcopy -i "$TMP/p1" "$TMP/f" "::TV Shows/Night Shift/Season 2/Night Shift S02E$i.mkv"
done
dd if="$TMP/p1" of="$OUT" bs=1M seek=$((P1 / 1048576)) conv=notrunc,sparse status=none

truncate -s $((240 * 1048576 - P2)) "$TMP/p2"
mkfs.exfat -q -L TRIP "$TMP/p2" >/dev/null 2>&1 || mkfs.exfat -L TRIP "$TMP/p2" >/dev/null
dd if="$TMP/p2" of="$OUT" bs=512 seek=329728 conv=notrunc,sparse status=none
