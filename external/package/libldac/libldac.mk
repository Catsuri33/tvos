################################################################################
#
# libldac
#
# AOSP's LDAC encoder and its adaptive bit rate module, from ldacBT's
# release tarball (it bundles libldac and adds the CMake build and the
# pkg-config files bluez-alsa looks for: ldacBT-enc, ldacBT-abr).
#
################################################################################

LIBLDAC_VERSION = 2.0.2.3
LIBLDAC_SOURCE = ldacBT-$(LIBLDAC_VERSION).tar.gz
LIBLDAC_SITE = https://github.com/EHfive/ldacBT/releases/download/v$(LIBLDAC_VERSION)
LIBLDAC_LICENSE = Apache-2.0
LIBLDAC_LICENSE_FILES = LICENSE libldac/NOTICE
LIBLDAC_INSTALL_STAGING = YES
# CMakeLists.txt asks for CMake 3.0, which CMake 4 refuses unless told.
LIBLDAC_CONF_OPTS = \
	-DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
	-DINSTALL_LIBDIR=/usr/lib \
	-DINSTALL_INCLUDEDIR=/usr/include

$(eval $(cmake-package))
