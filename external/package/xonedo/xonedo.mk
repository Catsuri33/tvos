################################################################################
#
# xonedo
#
# The driver of the Xbox Wireless Adapter (USB dongle, Microsoft's GIP
# protocol over its own radio), OpenGamingCollective's successor to xone.
# Only its sources: linux/linux-ext-xonedo.mk builds them into the kernel.
#
################################################################################

XONEDO_VERSION = 36a2a87d9d3604a8ee61f50d846cdb72d96c9f7a
XONEDO_SITE = $(call github,OpenGamingCollective,xonedo,$(XONEDO_VERSION))
XONEDO_LICENSE = GPL-2.0+
XONEDO_LICENSE_FILES = LICENSE

$(eval $(generic-package))
