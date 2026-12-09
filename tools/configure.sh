#!/bin/sh
# Configure output/<board>: external/configs/common.fragment, then the
# architecture's fragment (aarch64.fragment when the board's defconfig says
# BR2_aarch64=y, x86.fragment otherwise), then tvos_<board>_defconfig,
# assembled into output/<board>/tvos.defconfig.
# `<board>-dev` (amd-dev, intel-dev, rpi4-dev, rpi5-dev) is the development
# variant: the same plus external/configs/dev.fragment (boot logs on screen
# and on the data partition, a root shell on the serial port) and the
# board's own tvos_<board>_dev.fragment if it has one, built in its own
# output/<board>-dev. TVOS_OUT overrides the output directory.
# TVOS_FRAGMENTS adds fragments of its own, last (space-separated paths,
# relative to the repository): CI sets external/configs/ccache.fragment.
#   tools/configure.sh <board>
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BOARD="$1"
BASE="${BOARD%-dev}"
OUT="${TVOS_OUT:-$ROOT/output/$BOARD}"
CONFIGS="$ROOT/external/configs"
DEFCONFIG="$CONFIGS/tvos_${BASE}_defconfig"
[ -f "$DEFCONFIG" ] || { echo "no board '$BASE' (external/configs/tvos_${BASE}_defconfig)"; exit 1; }
ARCH_FRAGMENT="$CONFIGS/x86.fragment"
grep -qx 'BR2_aarch64=y' "$DEFCONFIG" && ARCH_FRAGMENT="$CONFIGS/aarch64.fragment"
DEV=""
if [ "$BOARD" != "$BASE" ]; then
    [ "$BASE" = qemu ] && { echo "qemu has no -dev variant: it already has a serial shell and shows everything there (just run-qemu)"; exit 1; }
    DEV="$CONFIGS/dev.fragment"
    if [ -f "$CONFIGS/tvos_${BASE}_dev.fragment" ]; then
        DEV="$DEV $CONFIGS/tvos_${BASE}_dev.fragment"
    fi
fi
EXTRA=""
for f in ${TVOS_FRAGMENTS:-}; do
    [ -f "$ROOT/$f" ] || { echo "no fragment '$f'"; exit 1; }
    EXTRA="$EXTRA $ROOT/$f"
done
mkdir -p "$OUT"
# shellcheck disable=SC2086
cat "$CONFIGS/common.fragment" "$ARCH_FRAGMENT" "$DEFCONFIG" $DEV $EXTRA > "$OUT/tvos.defconfig"
exec make -C "$ROOT/buildroot" BR2_EXTERNAL="$ROOT/external" O="$OUT" BR2_DEFCONFIG="$OUT/tvos.defconfig" defconfig
