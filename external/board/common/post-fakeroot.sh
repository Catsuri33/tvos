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
