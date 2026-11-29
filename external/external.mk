include $(sort $(wildcard $(BR2_EXTERNAL_TVOS_PATH)/package/*/*.mk))

# Kernels that build firmware in (CONFIG_EXTRA_FIRMWARE) read it from the
# board's firmware/ directory if it has one (QEMU: the simulated TV's EDID),
# otherwise from the target's /lib/firmware, which linux-firmware fills first
# (AMD: amdgpu).
TVOS_BOARD_DIR = $(patsubst %/,%,$(dir $(call qstrip,$(BR2_LINUX_KERNEL_CUSTOM_CONFIG_FILE))))
ifneq ($(wildcard $(TVOS_BOARD_DIR)/firmware),)
define TVOS_LINUX_EXTRA_FIRMWARE_DIR
	$(call KCONFIG_SET_OPT,CONFIG_EXTRA_FIRMWARE_DIR,"$(TVOS_BOARD_DIR)/firmware")
endef
LINUX_KCONFIG_FIXUP_CMDS += $(TVOS_LINUX_EXTRA_FIRMWARE_DIR)
else ifeq ($(BR2_PACKAGE_LINUX_FIRMWARE),y)
define TVOS_LINUX_EXTRA_FIRMWARE_DIR
	$(call KCONFIG_SET_OPT,CONFIG_EXTRA_FIRMWARE_DIR,"$(TARGET_DIR)/lib/firmware")
endef
LINUX_KCONFIG_FIXUP_CMDS += $(TVOS_LINUX_EXTRA_FIRMWARE_DIR)
endif
