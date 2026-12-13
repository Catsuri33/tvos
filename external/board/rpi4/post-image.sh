#!/bin/sh
# Raspberry Pi 4: the boot partition (firmware, common.txt, config.txt,
# slot A's folder), two squashfs roots and the ext4 data partition,
# assembled by genimage into disk.img (board/rpi4/genimage.cfg).
exec "$BR2_EXTERNAL_MATTE_PATH/board/common/rpi/post-image.sh" rpi4 vc4-kms-v3d-pi4.dtbo \
    bcm2711-rpi-4-b.dtb bcm2711-rpi-400.dtb bcm2711-rpi-cm4.dtb
