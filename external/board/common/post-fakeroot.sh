#!/bin/sh
# Runs on the copy of the target tree each filesystem image is made from
# (output/<board>/target stays as it is, so the kernel can be rebuilt).
set -eu
TARGET_DIR="$1"

# Firmware: the kernel has no modules and builds in the files it needs
# (board/<board>/firmware.list, CONFIG_EXTRA_FIRMWARE, read from
# target/lib/firmware at kernel build time). linux-firmware installs whole
# families (every iwlwifi API version, all of amdgpu, every Intel Bluetooth
# chip): over 100 MB the image would carry for nothing. Firmware for a
# device not in the lists can't load either way.
# NVIDIA's GSP firmware is the exception (the nvidia board, decision 0046):
# its kernel module, loaded after boot, reads it from
# /lib/firmware/nvidia/<driver version>/ (34 MB, too much to build in).
if [ -d "$TARGET_DIR/lib/firmware/nvidia" ]; then
	find "$TARGET_DIR/lib/firmware" -mindepth 1 -maxdepth 1 ! -name nvidia -exec rm -rf {} +
else
	rm -rf "$TARGET_DIR/lib/firmware"
fi

# Tools the box never runs, installed by the libraries we need (glib for
# BlueZ and bluez-alsa, harfbuzz for libass, pcre2 for glib, dbus,
# FFmpeg's presets). Development images have a shell, but none of these is
# used there either. ffmpeg and ffprobe aren't built (common.fragment): a
# target tree from an earlier configuration may still have them.
for f in ffmpeg ffprobe gio gio-querymodules gsettings gdbus gapplication gresource \
         gi-compile-repository gi-decompile-typelib gi-inspect-typelib \
         hb-info hb-shape hb-subset hb-raster hb-vector \
         pcre2test pcre2grep ssl_server dbus-test-tool; do
	rm -f "$TARGET_DIR/usr/bin/$f"
done
rm -rf "$TARGET_DIR/usr/share/ffmpeg" "$TARGET_DIR/usr/share/gettext" \
       "$TARGET_DIR/usr/share/glib-2.0/dtds" "$TARGET_DIR/usr/share/glib-2.0/valgrind"

# Libraries only those tools linked (and FFmpeg's avdevice and avfilter,
# left over from an earlier configuration): removed if nothing left names
# them (their soname is in the dynamic section of whatever links them).
for lib in libavdevice.so.60 libavfilter.so.9 libharfbuzz-subset.so.0 libharfbuzz-raster.so.0 libharfbuzz-vector.so.0 \
           libharfbuzz-gpu.so.0 libgirepository-2.0.so.0 libpcre2-posix.so.3; do
	users=$(grep -rlsF "$lib" "$TARGET_DIR/usr/bin" "$TARGET_DIR/usr/sbin" \
		"$TARGET_DIR/usr/libexec" "$TARGET_DIR/usr/lib" "$TARGET_DIR/bin" \
		"$TARGET_DIR/sbin" "$TARGET_DIR/lib" | grep -v "/${lib%.so.*}\.so" || true)
	if [ -z "$users" ]; then
		rm -f "$TARGET_DIR/usr/lib/${lib%.so.*}.so"*
	else
		echo "post-fakeroot: keeping $lib, used by: $users"
	fi
done

# Libraries an older version of a package installed that its current
# version doesn't: Buildroot never removes files from the target, so a
# Mesa upgrade left the old libgallium-<version>.so (18 MB) in the image.
# Each package's build directory keeps the list of files its install wrote
# (.files-list.txt), and an older version's directory stays next to the
# current one: a library an older list names, that the package's newest
# list (its current version's) doesn't, and that nothing links, is a
# leftover. Files no list names at all are left alone.
if [ -n "${BUILD_DIR:-}" ] && [ -d "$BUILD_DIR" ]; then
	# shellcheck disable=SC2012
	lists=$(ls -t "$BUILD_DIR"/*/.files-list.txt 2>/dev/null || true)
	if [ -n "$lists" ]; then
		# shellcheck disable=SC2086
		stale=$(awk -F, '
			# Newest list first: the first list a package appears in is its
			# current one.
			{
				if (!($1 in cur)) cur[$1] = FILENAME
				if (FILENAME == cur[$1]) now[$2] = 1; else old[$2] = 1
			}
			END { for (f in old) if (!(f in now)) print f }' $lists |
			grep -E '^\./(usr/)?lib/.*\.so(\.[0-9.]+)?$' || true)
		for f in $stale; do
			path="$TARGET_DIR/${f#./}"
			[ -e "$path" ] || [ -L "$path" ] || continue
			name=$(basename "$f")
			users=$(grep -rlsF "$name" "$TARGET_DIR/usr/bin" "$TARGET_DIR/usr/sbin" \
				"$TARGET_DIR/usr/libexec" "$TARGET_DIR/usr/lib" "$TARGET_DIR/bin" \
				"$TARGET_DIR/sbin" "$TARGET_DIR/lib" | grep -vxF "$path" || true)
			if [ -z "$users" ]; then
				echo "post-fakeroot: removing $f, left by an older version of its package"
				rm -f "$path"
			else
				echo "post-fakeroot: keeping $f (an older version's), used by: $users"
			fi
		done
	fi
fi
