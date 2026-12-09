#!/bin/sh
# Regenerate external/board/<board>/linux.config from tinyconfig and the
# board's fragments:
#   board/common/linux.fragment        every board
#   board/common/x86/linux.fragment    the x86 boards
#   board/common/efi/linux.fragment    the PC boards (their defconfig uses
#                                      board/common/efi)
#   board/<board>/linux.fragment       the board itself
#   board/<board>/firmware.list        becomes CONFIG_EXTRA_FIRMWARE
# Reports any fragment option the kernel did not accept (renamed, or
# blocked by a missing dependency) and then exits with status 1.
#
# The kernel's architecture comes from the board's defconfig (arm64 when it
# says BR2_aarch64=y, x86_64 otherwise); a third argument overrides it.
#
# usage: tools/kernel-config.sh <board> <clean-kernel-source-dir> [arch]
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
BOARD="$1"
KSRC="$2"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEFCONFIG="$ROOT/external/configs/matte_${BOARD}_defconfig"
if grep -qx 'BR2_aarch64=y' "$DEFCONFIG"; then ARCH="${3:-arm64}"; else ARCH="${3:-x86_64}"; fi
B="$ROOT/external/board"
OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT

FRAGS="$B/common/linux.fragment"
if [ "$ARCH" = x86_64 ]; then
    FRAGS="$FRAGS $B/common/x86/linux.fragment"
fi
if grep -q 'board/common/efi' "$DEFCONFIG"; then
    FRAGS="$FRAGS $B/common/efi/linux.fragment"
fi
FRAGS="$FRAGS $B/$BOARD/linux.fragment"
if [ -f "$B/$BOARD/firmware.list" ]; then
    fw=$(grep -v '^[[:space:]]*#' "$B/$BOARD/firmware.list" | grep -v '^[[:space:]]*$' | tr '\n' ' ' | sed 's/ $//')
    printf 'CONFIG_EXTRA_FIRMWARE="%s"\n' "$fw" > "$OUT/firmware.fragment"
    FRAGS="$FRAGS $OUT/firmware.fragment"
fi

make -s -C "$KSRC" O="$OUT/build" ARCH="$ARCH" tinyconfig >/dev/null
# shellcheck disable=SC2086
"$KSRC/scripts/kconfig/merge_config.sh" -m -O "$OUT/build" "$OUT/build/.config" $FRAGS >/dev/null
make -s -C "$KSRC" O="$OUT/build" ARCH="$ARCH" olddefconfig >/dev/null

# What the fragments ask for: the last setting of each option (a board's
# fragment may override a common one: the nvidia board turns modules on).
# shellcheck disable=SC2086
cat $FRAGS | grep -E '^(CONFIG_[A-Z0-9_]+=.*|# CONFIG_[A-Z0-9_]+ is not set)' |
    awk '{ s = $0; sub(/^# /, "", s); sub(/[= ].*/, "", s); last[s] = $0; order[s] = NR }
         END { for (s in last) print order[s] "\t" last[s] }' |
    sort -n | cut -f2- > "$OUT/wanted"
: > "$OUT/missing"
while read -r line; do
    if ! grep -qxF "$line" "$OUT/build/.config"; then
        case "$line" in
            "# "*) sym="${line#\# }"; sym="${sym%% *}"
                   if grep -q "^$sym=" "$OUT/build/.config"; then echo "still enabled: $line" >> "$OUT/missing"; fi ;;
            *) echo "not applied: $line" >> "$OUT/missing" ;;
        esac
    fi
done < "$OUT/wanted"

cp "$OUT/build/.config" "$B/$BOARD/linux.config"
echo "wrote external/board/$BOARD/linux.config ($(grep -c '=y' "$B/$BOARD/linux.config") options enabled)"
if [ -s "$OUT/missing" ]; then
    cat "$OUT/missing"
    exit 1
fi
