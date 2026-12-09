#!/bin/sh
# Copy a built QEMU image into libvirt's storage and (re)define the "matte"
# domain so it shows up in virt-manager.
#   tools/libvirt-install.sh [images-dir]   (default: output/qemu/images)
# The copy keeps libvirt from chowning files in the build tree. The data
# partition is kept across reinstalls; delete it to reset settings.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${1:-$ROOT/output/qemu/images}"
DST=/var/lib/libvirt/images/matte
URI=qemu:///system

sudo mkdir -p "$DST"
sudo install -m 644 "$SRC/bzImage" "$SRC/rootfs.squashfs" "$DST/"
[ -e "$DST/data.ext4" ] || sudo install -m 644 "$SRC/data.ext4" "$DST/"

virsh -c "$URI" net-info default >/dev/null
virsh -c "$URI" net-info default | grep -q 'Active: *yes' || virsh -c "$URI" net-start default

if virsh -c "$URI" domstate matte >/dev/null 2>&1; then
    virsh -c "$URI" destroy matte >/dev/null 2>&1 || true
    virsh -c "$URI" undefine matte >/dev/null
fi
sed "s|@IMAGES@|$DST|g" "$ROOT/external/board/qemu/libvirt.xml" > "${TMPDIR:-/tmp}/matte-domain.xml"
virsh -c "$URI" define "${TMPDIR:-/tmp}/matte-domain.xml"
echo "Defined 'matte' on $URI. Start it from virt-manager, or: virsh -c $URI start matte"
