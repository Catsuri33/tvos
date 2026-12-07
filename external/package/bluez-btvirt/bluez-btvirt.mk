################################################################################
#
# bluez-btvirt
#
# BlueZ's controller emulator, which BlueZ only builds with --enable-testing
# and never installs. Same tarball as bluez5_utils (its hash file is a
# link to theirs, so it follows Buildroot bumps); only emulator/btvirt is
# built and installed. QEMU board only (the Bluetooth testbed).
#
################################################################################

BLUEZ_BTVIRT_VERSION = $(BLUEZ5_UTILS_VERSION)
BLUEZ_BTVIRT_SOURCE = $(BLUEZ5_UTILS_SOURCE)
BLUEZ_BTVIRT_SITE = $(BLUEZ5_UTILS_SITE)
BLUEZ_BTVIRT_DL_SUBDIR = bluez5_utils
BLUEZ_BTVIRT_LICENSE = GPL-2.0+
BLUEZ_BTVIRT_LICENSE_FILES = COPYING
BLUEZ_BTVIRT_DEPENDENCIES = dbus libglib2

BLUEZ_BTVIRT_CONF_OPTS = \
	--enable-testing \
	--disable-library \
	--disable-tools \
	--disable-client \
	--disable-monitor \
	--disable-obex \
	--disable-cups \
	--disable-manpages \
	--disable-udev \
	--disable-systemd \
	--disable-mesh \
	--disable-midi \
	--disable-asan \
	--disable-lsan \
	--disable-ubsan \
	--disable-pie

define BLUEZ_BTVIRT_BUILD_CMDS
	$(TARGET_MAKE_ENV) $(MAKE) -C $(@D) emulator/btvirt
endef

define BLUEZ_BTVIRT_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/emulator/btvirt $(TARGET_DIR)/usr/bin/btvirt
endef

$(eval $(autotools-package))
