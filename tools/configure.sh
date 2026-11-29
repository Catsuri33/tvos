#!/bin/sh
# Configure output/<board> from external/configs/tvos_<board>_defconfig.
# `<board>-dev` (amd-dev, intel-dev) is the development variant: the same
# defconfig plus external/configs/dev.fragment (boot logs on screen and on
# the data partition), built in its own output/<board>-dev.
#   tools/configure.sh <board>
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BOARD="$1"
BASE="${BOARD%-dev}"
OUT="$ROOT/output/$BOARD"
DEFCONFIG="$ROOT/external/configs/tvos_${BASE}_defconfig"
[ -f "$DEFCONFIG" ] || { echo "no board '$BASE' (external/configs/tvos_${BASE}_defconfig)"; exit 1; }
mkdir -p "$OUT"
if [ "$BOARD" != "$BASE" ]; then
    [ "$BASE" = qemu ] && { echo "qemu has no -dev variant: its serial console already shows everything (just run-qemu)"; exit 1; }
    cat "$DEFCONFIG" "$ROOT/external/configs/dev.fragment" > "$OUT/tvos.defconfig"
    DEFCONFIG="$OUT/tvos.defconfig"
fi
exec make -C "$ROOT/buildroot" BR2_EXTERNAL="$ROOT/external" O="$OUT" BR2_DEFCONFIG="$DEFCONFIG" defconfig
