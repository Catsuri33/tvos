################################################################################
#
# noto-sans-cjk
#
# The font the UI falls back to for characters its own don't have
# (matte_app::fonts loads it). One file of the project's, not its release
# archives, which carry every weight.
#
################################################################################

NOTO_SANS_CJK_VERSION = 2.004
NOTO_SANS_CJK_SOURCE = NotoSansCJKsc-Medium.otf
NOTO_SANS_CJK_SITE = https://raw.githubusercontent.com/notofonts/noto-cjk/Sans$(NOTO_SANS_CJK_VERSION)/Sans/OTF/SimplifiedChinese
NOTO_SANS_CJK_EXTRA_DOWNLOADS = https://raw.githubusercontent.com/notofonts/noto-cjk/Sans$(NOTO_SANS_CJK_VERSION)/LICENSE
NOTO_SANS_CJK_LICENSE = OFL-1.1
NOTO_SANS_CJK_LICENSE_FILES = LICENSE

define NOTO_SANS_CJK_EXTRACT_CMDS
	cp $(NOTO_SANS_CJK_DL_DIR)/$(NOTO_SANS_CJK_SOURCE) $(NOTO_SANS_CJK_DL_DIR)/LICENSE $(@D)/
endef

define NOTO_SANS_CJK_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0644 $(@D)/$(NOTO_SANS_CJK_SOURCE) $(TARGET_DIR)/usr/share/matte/fonts/$(NOTO_SANS_CJK_SOURCE)
	$(INSTALL) -D -m 0644 $(@D)/LICENSE $(TARGET_DIR)/usr/share/matte/fonts/NotoSansCJK-LICENSE.txt
endef

$(eval $(generic-package))
