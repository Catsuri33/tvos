#!/bin/sh
# Regenerate external/board/<board>/linux.config from tinyconfig + the
# board's linux.fragment, and report any fragment option the kernel did not
# accept (renamed, or blocked by a missing dependency).
#
# usage: tools/kernel-config.sh <board> <kernel-source-dir> [arch]
set -eu
BOARD="$1"
KSRC="$2"
ARCH="${3:-x86_64}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FRAG="$ROOT/external/board/$BOARD/linux.fragment"
OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT

make -s -C "$KSRC" O="$OUT" ARCH="$ARCH" tinyconfig >/dev/null
"$KSRC/scripts/kconfig/merge_config.sh" -m -O "$OUT" "$OUT/.config" "$FRAG" >/dev/null
make -s -C "$KSRC" O="$OUT" ARCH="$ARCH" olddefconfig >/dev/null

status=0
grep -E '^(CONFIG_[A-Z0-9_]+=.*|# CONFIG_[A-Z0-9_]+ is not set)' "$FRAG" | while read -r line; do
    if ! grep -qxF "$line" "$OUT/.config"; then
        case "$line" in
            "# "*) sym="${line#\# }"; sym="${sym%% *}"; grep -q "^$sym=" "$OUT/.config" && echo "still enabled: $line" ;;
            *) echo "not applied: $line" ;;
        esac
    fi
done

cp "$OUT/.config" "$ROOT/external/board/$BOARD/linux.config"
echo "wrote external/board/$BOARD/linux.config ($(grep -c '=y' "$ROOT/external/board/$BOARD/linux.config") options enabled)"
exit $status
