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

TVOS_VERSION = 0.2.0
TVOS_SITE = $(BR2_EXTERNAL_TVOS_PATH)/..
TVOS_SITE_METHOD = local
TVOS_LICENSE = GPL-3.0+
TVOS_LICENSE_FILES = LICENSE
TVOS_DEPENDENCIES = host-rustc ffmpeg alsa-lib libass libdvdread-nocss libbluray
# VA-API: GPU frames go on a display plane where the board has it (tav.c
# is built with it only if its headers are there).
ifeq ($(BR2_PACKAGE_LIBVA),y)
TVOS_DEPENDENCIES += libva
endif
TVOS_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude buildroot --exclude output --exclude 'output-*' \
	--exclude src/target --exclude .git --exclude docs --exclude tests \
	--exclude dl --exclude shots --exclude target-data --exclude tools \
	--exclude examples

# Buildroot copies the tree with rsync but without --delete: a file deleted
# or renamed in it since the last build stays in the build's copy (a crate
# taken out of the workspace once broke a build there until a dirclean).
# The same copy again, deleting what the tree no longer has. What it
# excludes (cargo's target/) and Buildroot's own files there (.stamp_*,
# .files-list*) are kept.
define TVOS_RSYNC_DELETE
	rsync -a --delete --chmod=u=rwX,go=rX \
		$(TVOS_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS) $(RSYNC_VCS_EXCLUSIONS) \
		--filter='P /.stamp_*' --filter='P /.files-list*' --filter='P /.applied_patches_list' \
		$(TVOS_SITE)/ $(@D)
endef
TVOS_POST_RSYNC_HOOKS += TVOS_RSYNC_DELETE

# appd, storaged: sandboxed apps (decisions 0037 to 0039); appctl is their
# command line (install, list, launch, logs; no signing on the box).
TVOS_BINS = init shell player netd btd devd audiod cecd files settings store discs tv iptv appd storaged appctl

# The system's apps (decision 0022): each app's manifest, in its own
# folder under /usr/share/tvos/apps; their programs are in /usr/bin. The
# others (Jellyfin, ...) are installed from the App Store into /data/apps
# (decision 0028).
TVOS_APPS = files settings store discs tv iptv
# Files of theirs next to the manifest (their banner and icon), from
# src/apps.
TVOS_APP_FILES = $(foreach a,$(TVOS_APPS),$(a)/banner.png $(a)/icon.png)

define TVOS_BUILD_CMDS
	cd $(@D)/src && \
	$(TARGET_MAKE_ENV) \
		$(TARGET_CONFIGURE_OPTS) \
		$(PKG_CARGO_ENV) \
		cargo build --release --locked --workspace --no-default-features
endef

# The player draws text subtitles in the UI's font (the shell has it built
# in). What this package installed before goes first (Buildroot never
# removes files from the target): a service renamed or a policy file
# deleted would otherwise stay in the image.
define TVOS_INSTALL_TARGET_CMDS
	rm -f $(TARGET_DIR)/usr/bin/tvos-*
	rm -rf $(TARGET_DIR)/usr/share/tvos/apps $(TARGET_DIR)/usr/share/tvos/featured \
		$(TARGET_DIR)/etc/tvos/policy
	$(INSTALL) -D -m 0644 $(@D)/assets/fonts/Inter-Variable.ttf $(TARGET_DIR)/usr/share/tvos/fonts/Inter-Variable.ttf
	$(INSTALL) -D -m 0644 $(@D)/assets/fonts/OFL.txt $(TARGET_DIR)/usr/share/tvos/fonts/OFL.txt
	$(foreach b,$(TVOS_BINS),\
		$(INSTALL) -D -m 0755 $(@D)/src/target/$(RUSTC_TARGET_NAME)/release/tvos-$(b) \
			$(TARGET_DIR)/usr/bin/tvos-$(b)$(sep))
	ln -sf ../usr/bin/tvos-init $(TARGET_DIR)/sbin/init
	$(foreach a,$(TVOS_APPS),\
		$(INSTALL) -D -m 0644 $(@D)/src/apps/$(a)/app.toml \
			$(TARGET_DIR)/usr/share/tvos/apps/$(a)/app.toml$(sep))
	$(foreach f,$(TVOS_APP_FILES),\
		$(INSTALL) -D -m 0644 $(@D)/src/apps/$(f) \
			$(TARGET_DIR)/usr/share/tvos/apps/$(f)$(sep))
	mkdir -p $(TARGET_DIR)/etc/tvos/policy/keymaps
	$(INSTALL) -m 0644 $(@D)/policy/*.toml $(TARGET_DIR)/etc/tvos/policy/
	$(INSTALL) -m 0644 $(@D)/policy/keymaps/*.toml $(TARGET_DIR)/etc/tvos/policy/keymaps/
	# Home's featured titles (stand-ins until the online catalogue): the
	# list and whichever of its pictures are in the tree (not in git).
	mkdir -p $(TARGET_DIR)/usr/share/tvos/featured
	$(INSTALL) -m 0644 $(@D)/assets/featured/featured.toml $(TARGET_DIR)/usr/share/tvos/featured/
	for f in $(@D)/assets/featured/*.webp; do \
		[ -e "$$f" ] && $(INSTALL) -m 0644 "$$f" $(TARGET_DIR)/usr/share/tvos/featured/ || true; \
	done
endef

$(eval $(generic-package))
