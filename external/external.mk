include $(sort $(wildcard $(BR2_EXTERNAL_TVOS_PATH)/package/*/*.mk))

# The kernel builds its firmware in (CONFIG_EXTRA_FIRMWARE, generated from
# board/<board>/firmware.list by tools/kernel-config.sh) from the target's
# /lib/firmware, which linux-firmware fills first (every board selects it,
# configs/common.fragment). A board's own firmware/ directory (QEMU: the
# simulated TV's EDID) is copied there before the kernel builds. The image
# itself leaves /lib/firmware out (board/common/post-fakeroot.sh).
TVOS_BOARD_DIR = $(patsubst %/,%,$(dir $(call qstrip,$(BR2_LINUX_KERNEL_CUSTOM_CONFIG_FILE))))
define TVOS_LINUX_EXTRA_FIRMWARE_DIR
	$(call KCONFIG_SET_OPT,CONFIG_EXTRA_FIRMWARE_DIR,"$(TARGET_DIR)/lib/firmware")
endef
LINUX_KCONFIG_FIXUP_CMDS += $(TVOS_LINUX_EXTRA_FIRMWARE_DIR)
ifneq ($(wildcard $(TVOS_BOARD_DIR)/firmware),)
define TVOS_LINUX_BOARD_FIRMWARE
	mkdir -p $(TARGET_DIR)/lib/firmware
	cp -r $(TVOS_BOARD_DIR)/firmware/. $(TARGET_DIR)/lib/firmware/
endef
LINUX_PRE_BUILD_HOOKS += TVOS_LINUX_BOARD_FIRMWARE
endif
