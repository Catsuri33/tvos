################################################################################
#
# tvos
#
# Builds the Rust workspace in src/ with Buildroot's Rust toolchain and the
# target cross compiler. Buildroot's cargo-package infrastructure vendors
# dependencies at download time, which it can't do for a local tree, so this
# is a generic package driving cargo with the same environment
# (PKG_CARGO_ENV) and letting cargo fetch crates into Buildroot's cargo home.
#
################################################################################

TVOS_VERSION = 0.1.0
TVOS_SITE = $(BR2_EXTERNAL_TVOS_PATH)/..
TVOS_SITE_METHOD = local
TVOS_LICENSE = MIT
TVOS_DEPENDENCIES = host-rustc ffmpeg alsa-lib
TVOS_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude buildroot --exclude output --exclude 'output-*' \
	--exclude src/target --exclude .git --exclude docs --exclude tests \
	--exclude dl --exclude shots --exclude target-data --exclude tools

TVOS_BINS = init shell player netd btd devd audiod cecd

define TVOS_BUILD_CMDS
	cd $(@D)/src && \
	$(TARGET_MAKE_ENV) \
		$(TARGET_CONFIGURE_OPTS) \
		$(PKG_CARGO_ENV) \
		cargo build --release --locked --workspace --no-default-features
endef

define TVOS_INSTALL_TARGET_CMDS
	$(foreach b,$(TVOS_BINS),\
		$(INSTALL) -D -m 0755 $(@D)/src/target/$(RUSTC_TARGET_NAME)/release/tvos-$(b) \
			$(TARGET_DIR)/usr/bin/tvos-$(b)$(sep))
	ln -sf ../usr/bin/tvos-init $(TARGET_DIR)/sbin/init
	mkdir -p $(TARGET_DIR)/etc/tvos/policy/keymaps
	$(INSTALL) -m 0644 $(@D)/policy/*.toml $(TARGET_DIR)/etc/tvos/policy/
	$(INSTALL) -m 0644 $(@D)/policy/keymaps/*.toml $(TARGET_DIR)/etc/tvos/policy/keymaps/
endef

$(eval $(generic-package))
