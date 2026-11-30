include $(sort $(wildcard $(BR2_EXTERNAL_TVOS_PATH)/package/*/*.mk))

# Kernels that build firmware in (CONFIG_EXTRA_FIRMWARE) read it from the
# target's /lib/firmware, which linux-firmware fills first (amdgpu, i915,
# Intel Wi-Fi and Bluetooth). A board's own firmware/ directory (QEMU: the
# simulated TV's EDID) is copied there before the kernel builds; without
# linux-firmware, the kernel reads that directory directly.
TVOS_BOARD_DIR = $(patsubst %/,%,$(dir $(call qstrip,$(BR2_LINUX_KERNEL_CUSTOM_CONFIG_FILE))))
ifeq ($(BR2_PACKAGE_LINUX_FIRMWARE),y)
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
else ifneq ($(wildcard $(TVOS_BOARD_DIR)/firmware),)
define TVOS_LINUX_EXTRA_FIRMWARE_DIR
	$(call KCONFIG_SET_OPT,CONFIG_EXTRA_FIRMWARE_DIR,"$(TVOS_BOARD_DIR)/firmware")
endef
LINUX_KCONFIG_FIXUP_CMDS += $(TVOS_LINUX_EXTRA_FIRMWARE_DIR)
endif
