#!/bin/sh
# Boot the TV OS image in QEMU.
#   run-qemu.sh            window (GTK/SDL), serial console on stdio
#   run-qemu.sh headless   no window; QMP socket for screenshots and keys
set -eu
DIR="$(cd "$(dirname "$0")" && pwd)"
MODE="${1:-window}"
QMP="${QMP_SOCKET:-$DIR/qmp.sock}"

case "$MODE" in
    headless) DISPLAY_OPTS="-display none" ;;
    *)        DISPLAY_OPTS="-display gtk,zoom-to-fit=on" ;;
esac

ACCEL="-accel tcg"
[ -w /dev/kvm ] && ACCEL="-accel kvm -cpu host"

exec qemu-system-x86_64 \
    -machine q35 $ACCEL -smp 2 -m 1024 \
    -kernel "$DIR/bzImage" \
    -append "root=/dev/vda ro rootfstype=squashfs console=ttyS0 quiet loglevel=3 init=/sbin/init drm.edid_firmware=Virtual-1:edid/tvos-tv.bin" \
    -drive file="$DIR/rootfs.squashfs",if=virtio,format=raw,readonly=on \
    -drive file="$DIR/data.ext4",if=virtio,format=raw \
    -vga none -device virtio-gpu-pci,xres=1920,yres=1080,edid=on \
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0 \
    -device qemu-xhci \
    -audiodev none,id=snd0 \
    -device ich9-intel-hda -device hda-output,audiodev=snd0 \
    $DISPLAY_OPTS \
    -qmp unix:"$QMP",server=on,wait=off \
    -serial stdio -monitor none -no-reboot
