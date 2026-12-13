#!/bin/sh
# Raspberry Pi 3: the boot partition (bootcode.bin and the firmware,
# common.txt, config.txt, slot A's folder), two squashfs roots and the
# ext4 data partition, assembled by genimage into disk.img
# (board/rpi3/genimage.cfg).
exec "$BR2_EXTERNAL_MATTE_PATH/board/common/rpi/post-image.sh" rpi3 vc4-kms-v3d.dtbo \
    bcm2710-rpi-3-b.dtb bcm2710-rpi-3-b-plus.dtb
