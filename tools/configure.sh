#!/bin/sh
# Configure output/<board>: external/configs/common.fragment, then the
# architecture's fragment (aarch64.fragment when the board's defconfig says
# BR2_aarch64=y, x86.fragment otherwise), then matte_<board>_defconfig,
# assembled into output/<board>/matte.defconfig.
# `<board>-dev` (amd-dev, intel-dev, nvidia-dev, rpi3-dev, rpi4-dev, rpi5-dev) is the development
# variant: the same plus external/configs/dev.fragment (boot logs on screen
# and on the data partition, a root shell on the serial port) and the
# board's own matte_<board>_dev.fragment if it has one, built in its own
# output/<board>-dev.
#   tools/configure.sh [--out DIR] [--fragment PATH]... <board>
#   --out DIR         the output directory instead of output/<board>
#   --fragment PATH   adds a fragment of its own, last (relative to the
#                     repository; repeat for more): CI passes
#                     external/configs/ccache.fragment
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
usage() {
    echo "usage: tools/configure.sh [--out DIR] [--fragment PATH]... <board>" >&2
    exit 2
}
BOARD=""
OUT=""
FRAGMENTS=""
while [ $# -gt 0 ]; do
    case "$1" in
        --out)        [ $# -ge 2 ] || usage; OUT="$2"; shift 2 ;;
        --out=*)      OUT="${1#*=}"; shift ;;
        --fragment)   [ $# -ge 2 ] || usage; FRAGMENTS="$FRAGMENTS $2"; shift 2 ;;
        --fragment=*) FRAGMENTS="$FRAGMENTS ${1#*=}"; shift ;;
        -h|--help)    help ;;
        -*)           echo "tools/configure.sh: unknown option: $1" >&2; usage ;;
        *)            [ -z "$BOARD" ] || usage; BOARD="$1"; shift ;;
    esac
done
[ -n "$BOARD" ] || usage
BASE="${BOARD%-dev}"
OUT="${OUT:-$ROOT/output/$BOARD}"
CONFIGS="$ROOT/external/configs"
DEFCONFIG="$CONFIGS/matte_${BASE}_defconfig"
[ -f "$DEFCONFIG" ] || { echo "no board '$BASE' (external/configs/matte_${BASE}_defconfig)"; exit 1; }
ARCH_FRAGMENT="$CONFIGS/x86.fragment"
grep -qx 'BR2_aarch64=y' "$DEFCONFIG" && ARCH_FRAGMENT="$CONFIGS/aarch64.fragment"
DEV=""
if [ "$BOARD" != "$BASE" ]; then
    [ "$BASE" = qemu ] && { echo "qemu has no -dev variant: it already has a serial shell and shows everything there (just run-qemu)"; exit 1; }
    DEV="$CONFIGS/dev.fragment"
    if [ -f "$CONFIGS/matte_${BASE}_dev.fragment" ]; then
        DEV="$DEV $CONFIGS/matte_${BASE}_dev.fragment"
    fi
fi
EXTRA=""
for f in $FRAGMENTS; do
    [ -f "$ROOT/$f" ] || { echo "no fragment '$f'"; exit 1; }
    EXTRA="$EXTRA $ROOT/$f"
done
mkdir -p "$OUT"
# make runs from buildroot/: a relative --out must not be read from there.
OUT="$(cd "$OUT" && pwd)"
# shellcheck disable=SC2086
cat "$CONFIGS/common.fragment" "$ARCH_FRAGMENT" "$DEFCONFIG" $DEV $EXTRA > "$OUT/matte.defconfig"
exec make -C "$ROOT/buildroot" BR2_EXTERNAL="$ROOT/external" O="$OUT" BR2_DEFCONFIG="$OUT/matte.defconfig" defconfig
