#!/bin/sh
# Runs after the target tree is assembled, before the root image is made.
set -eu
TARGET_DIR="$1"

# Writable state lives on /data and /run; the root is read-only squashfs.
mkdir -p "$TARGET_DIR/data" "$TARGET_DIR/run" "$TARGET_DIR/tmp" \
         "$TARGET_DIR/proc" "$TARGET_DIR/sys" "$TARGET_DIR/dev"
ln -sfn ../run/dns/resolv.conf "$TARGET_DIR/etc/resolv.conf"
ln -sfn ../run/localtime "$TARGET_DIR/etc/localtime"
# The same zones counting leap seconds: nothing uses them.
rm -rf "$TARGET_DIR/usr/share/zoneinfo/right"
# /var/run is where D-Bus clients (iwd, netd) look for the system bus.
mkdir -p "$TARGET_DIR/var/lib"
ln -sfn ../run "$TARGET_DIR/var/run"
# bluealsa saves per-device volume and codec under /var/lib/bluealsa
# (compiled-in localstatedir); point it at the writable data partition.
rm -rf "$TARGET_DIR/var/lib/bluealsa"
ln -sfn ../../data/bluealsa "$TARGET_DIR/var/lib/bluealsa"

# Nothing we did not ask for: drop leftovers of the generic skeleton.
rm -f "$TARGET_DIR/etc/inittab" "$TARGET_DIR/etc/init.d/rcS" "$TARGET_DIR/etc/init.d/rcK"
rmdir "$TARGET_DIR/etc/init.d" 2>/dev/null || true

# matte-init must be PID 1.
test -x "$TARGET_DIR/usr/bin/matte-init"
test -L "$TARGET_DIR/sbin/init"

# What system this is, for matte-updated (decision 0054): the board, from
# the kernel configuration the defconfig names, and the version, from CI
# (MATTE_VERSION: a release tag, or X.Y.Z-nightly.YYYYMMDD) or else the
# workspace's.
BOARD=$(sed -n 's|^BR2_LINUX_KERNEL_CUSTOM_CONFIG_FILE=".*/board/\([^/]*\)/linux.config"$|\1|p' "${BR2_CONFIG:?}")
test -n "$BOARD"
VERSION="${MATTE_VERSION:-$(sed -n 's/^version = "\(.*\)"$/\1/p' "$BR2_EXTERNAL_MATTE_PATH/../src/Cargo.toml" | head -n1)}"
test -n "$VERSION"
mkdir -p "$TARGET_DIR/etc/matte"
printf '%s\n' "$BOARD" > "$TARGET_DIR/etc/matte/board"
printf '%s\n' "$VERSION" > "$TARGET_DIR/etc/matte/version"
