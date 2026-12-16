#!/bin/sh
# Make share/clip.h264, the pictures examples/realtime-stream-sandboxed
# streams: 10 s of FFmpeg's test pattern, 1280x720 at 60 fps, encoded the
# way a game streaming host does (x264 zerolatency: no B-frames, a key frame
# every second), in Annex B with an access unit delimiter before each
# picture, which is how the app finds where one ends.
#
#   examples/realtime-stream-sandboxed/make-clip.sh
#
# Needs the ffmpeg command with libx264. tools/make-oci-sample.sh runs it
# and puts share/ in the app's payload (/app/share).
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$DIR/share"
ffmpeg -loglevel error -y -f lavfi -i testsrc2=size=1280x720:rate=60 -t 10 \
    -c:v libx264 -preset veryfast -tune zerolatency -profile:v high \
    -pix_fmt yuv420p -g 60 -b:v 8M -x264-params aud=1 \
    -bsf:v h264_mp4toannexb -f h264 "$DIR/share/clip.h264"
