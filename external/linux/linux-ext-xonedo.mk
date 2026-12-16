################################################################################
#
# xonedo: the Xbox Wireless Adapter's driver, built into the kernel
#
# Its sources come from package/xonedo; Kconfig and Makefile are ours
# (linux/xonedo/): its own Kbuild makes modules only, and the kernel has
# none.
#
################################################################################

LINUX_EXTENSIONS += xonedo

XONEDO_KERNEL_DIR = drivers/input/joystick/xone

define XONEDO_PREPARE_KERNEL
	rm -rf $(LINUX_DIR)/$(XONEDO_KERNEL_DIR)
	mkdir -p $(LINUX_DIR)/$(XONEDO_KERNEL_DIR)
	cp -dpfr $(XONEDO_DIR)/auth $(XONEDO_DIR)/bus $(XONEDO_DIR)/driver \
		$(XONEDO_DIR)/transport $(LINUX_DIR)/$(XONEDO_KERNEL_DIR)/
	cp $(BR2_EXTERNAL_MATTE_PATH)/linux/xonedo/Kconfig \
		$(BR2_EXTERNAL_MATTE_PATH)/linux/xonedo/Makefile \
		$(LINUX_DIR)/$(XONEDO_KERNEL_DIR)/
	grep -q '$(XONEDO_KERNEL_DIR)/Kconfig' $(LINUX_DIR)/drivers/input/joystick/Kconfig || \
		echo 'source "$(XONEDO_KERNEL_DIR)/Kconfig"' >> $(LINUX_DIR)/drivers/input/joystick/Kconfig
	grep -q 'xone/' $(LINUX_DIR)/drivers/input/joystick/Makefile || \
		echo 'obj-$$(CONFIG_JOYSTICK_XONE) += xone/' >> $(LINUX_DIR)/drivers/input/joystick/Makefile
endef
