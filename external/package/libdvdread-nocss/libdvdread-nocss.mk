################################################################################
#
# libdvdread-nocss
#
# libdvdread without libdvdcss linked in (Buildroot's libdvdread selects
# and links it). Built so, libdvdread dlopen()s libdvdcss.so.2 when a DVD
# needs it: nothing here changes the day it is on the system.
#
################################################################################

LIBDVDREAD_NOCSS_VERSION = 7.1.1
LIBDVDREAD_NOCSS_SOURCE = libdvdread-$(LIBDVDREAD_NOCSS_VERSION).tar.xz
LIBDVDREAD_NOCSS_SITE = https://download.videolan.org/pub/videolan/libdvdread/$(LIBDVDREAD_NOCSS_VERSION)
LIBDVDREAD_NOCSS_INSTALL_STAGING = YES
LIBDVDREAD_NOCSS_LICENSE = GPL-2.0+
LIBDVDREAD_NOCSS_LICENSE_FILES = COPYING
LIBDVDREAD_NOCSS_DEPENDENCIES = host-pkgconf
LIBDVDREAD_NOCSS_CONF_OPTS = -Dlibdvdcss=disabled -Denable_docs=false

$(eval $(meson-package))
