################################################################################
#
# nv-codec-headers
#
################################################################################

NV_CODEC_HEADERS_VERSION = n13.1.15.0
NV_CODEC_HEADERS_SITE = $(call github,FFmpeg,nv-codec-headers,$(NV_CODEC_HEADERS_VERSION))
NV_CODEC_HEADERS_LICENSE = MIT
NV_CODEC_HEADERS_LICENSE_FILES = include/ffnvcodec/dynlink_loader.h
NV_CODEC_HEADERS_INSTALL_STAGING = YES
# Headers only: nothing goes on the box.
NV_CODEC_HEADERS_INSTALL_TARGET = NO

define NV_CODEC_HEADERS_BUILD_CMDS
	$(MAKE) -C $(@D) PREFIX=/usr
endef

define NV_CODEC_HEADERS_INSTALL_STAGING_CMDS
	$(MAKE) -C $(@D) PREFIX=/usr DESTDIR=$(STAGING_DIR) install
endef

$(eval $(generic-package))
