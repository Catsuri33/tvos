#!/bin/sh
# Raspberry Pi 5: the boot partition (common.txt, config.txt, slot A's
# folder; the firmware is in the EEPROM), two squashfs roots and the ext4
# data partition, assembled by genimage into disk.img
# (board/rpi5/genimage.cfg).
exec "$BR2_EXTERNAL_MATTE_PATH/board/common/rpi/post-image.sh" rpi5 vc4-kms-v3d-pi5.dtbo \
    bcm2712-rpi-5-b.dtb bcm2712d0-rpi-5-b.dtb bcm2712-rpi-500.dtb \
    bcm2712-rpi-cm5-cm5io.dtb bcm2712-rpi-cm5l-cm5io.dtb
