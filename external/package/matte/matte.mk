################################################################################
#
# matte
#
# Builds the Rust workspace in src/ with Buildroot's Rust toolchain and the
# target cross compiler. Buildroot's cargo-package infrastructure vendors
# dependencies at download time, which it can't do for a local tree, so this
# is a generic package driving cargo with the same environment
# (PKG_CARGO_ENV) and letting cargo fetch crates into Buildroot's cargo home.
#
################################################################################

# The system's version, from src/Cargo.toml (tools/version.sh): CI sets it
# to the release's before building.
MATTE_VERSION := $(shell $(BR2_EXTERNAL_MATTE_PATH)/../tools/version.sh)
MATTE_SITE = $(BR2_EXTERNAL_MATTE_PATH)/..
MATTE_SITE_METHOD = local
MATTE_LICENSE = GPL-3.0+
MATTE_LICENSE_FILES = LICENSE
MATTE_DEPENDENCIES = host-rustc ffmpeg alsa-lib libass libdvdread-nocss libbluray
# VA-API: GPU frames go on a display plane where the board has it (tav.c
# is built with it only if its headers are there).
ifeq ($(BR2_PACKAGE_LIBVA),y)
MATTE_DEPENDENCIES += libva
endif
# src/fuzz isn't in the workspace, and once cargo fuzz has run its target/
# and corpus weigh gigabytes (src/target doesn't match src/fuzz/target).
MATTE_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude buildroot --exclude output --exclude 'output-*' \
	--exclude src/target --exclude .git --exclude docs --exclude tests \
	--exclude dl --exclude shots --exclude target-data --exclude tools \
	--exclude examples --exclude src/fuzz

# Buildroot copies the tree with rsync but without --delete: a file deleted
# or renamed in it since the last build stays in the build's copy (a crate
# taken out of the workspace once broke a build there until a dirclean).
# The same copy again, deleting what the tree no longer has. What it
# excludes (cargo's target/) and Buildroot's own files there (.stamp_*,
# .files-list*) are kept.
define MATTE_RSYNC_DELETE
	rsync -a --delete --chmod=u=rwX,go=rX \
		$(MATTE_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS) $(RSYNC_VCS_EXCLUSIONS) \
		--filter='P /.stamp_*' --filter='P /.files-list*' --filter='P /.applied_patches_list' \
		$(MATTE_SITE)/ $(@D)
endef
MATTE_POST_RSYNC_HOOKS += MATTE_RSYNC_DELETE

# appd, storaged: sandboxed apps (decisions 0037 to 0039); appctl is their
# command line (install, list, launch, logs; no signing on the box).
# updated: system updates (decision 0054).
MATTE_BINS = init shell player netd btd devd audiod cecd files settings store discs iptv appd storaged appctl updated

# The debug bridge (decision 0065): development builds only. Its computer
# side, matte-bridge, is never installed.
ifeq ($(BR2_PACKAGE_MATTE_DEBUG_BRIDGE),y)
MATTE_BINS += bridged
endif

# The system's apps (decision 0022): each app's manifest, in its own
# folder under /usr/share/matte/apps; their programs are in /usr/bin. The
# others (Jellyfin, ...) are installed from the App Store into /data/apps
# (decision 0028).
MATTE_APPS = files settings store discs iptv
# Files of theirs next to the manifest (their banner and icon), from
# src/apps.
MATTE_APP_FILES = $(foreach a,$(MATTE_APPS),$(a)/banner.png $(a)/icon.png)

# RUSTC_WRAPPER from the environment (sccache: CI's board builds, or
# `RUSTC_WRAPPER=sccache just image`) goes to cargo: crates compiled for a
# board are reused by its next build, and by other boards of the same
# architecture where nothing in their command line differs.
define MATTE_BUILD_CMDS
	cd $(@D)/src && \
	$(TARGET_MAKE_ENV) \
		$(TARGET_CONFIGURE_OPTS) \
		$(PKG_CARGO_ENV) \
		$(if $(RUSTC_WRAPPER),RUSTC_WRAPPER="$(RUSTC_WRAPPER)") \
		cargo build --release --locked --workspace --no-default-features
endef

# The player draws text subtitles in the UI's font (the shell has it built
# in). What this package installed before goes first (Buildroot never
# removes files from the target): a service renamed or a policy file
# deleted would otherwise stay in the image.
define MATTE_INSTALL_TARGET_CMDS
	rm -f $(TARGET_DIR)/usr/bin/matte-*
	rm -rf $(TARGET_DIR)/usr/share/matte/apps $(TARGET_DIR)/usr/share/matte/featured \
		$(TARGET_DIR)/etc/matte/policy
	$(INSTALL) -D -m 0644 $(@D)/assets/fonts/Inter-Variable.ttf $(TARGET_DIR)/usr/share/matte/fonts/Inter-Variable.ttf
	$(INSTALL) -D -m 0644 $(@D)/assets/fonts/OFL.txt $(TARGET_DIR)/usr/share/matte/fonts/OFL.txt
	$(foreach b,$(MATTE_BINS),\
		$(INSTALL) -D -m 0755 $(@D)/src/target/$(RUSTC_TARGET_NAME)/release/matte-$(b) \
			$(TARGET_DIR)/usr/bin/matte-$(b)$(sep))
	ln -sf ../usr/bin/matte-init $(TARGET_DIR)/sbin/init
	$(foreach a,$(MATTE_APPS),\
		$(INSTALL) -D -m 0644 $(@D)/src/apps/$(a)/app.toml \
			$(TARGET_DIR)/usr/share/matte/apps/$(a)/app.toml$(sep))
	$(foreach f,$(MATTE_APP_FILES),\
		$(INSTALL) -D -m 0644 $(@D)/src/apps/$(f) \
			$(TARGET_DIR)/usr/share/matte/apps/$(f)$(sep))
	mkdir -p $(TARGET_DIR)/etc/matte/policy/keymaps
	$(INSTALL) -m 0644 $(@D)/policy/*.toml $(TARGET_DIR)/etc/matte/policy/
	$(INSTALL) -m 0644 $(@D)/policy/keymaps/*.toml $(TARGET_DIR)/etc/matte/policy/keymaps/
	# Home's featured titles (stand-ins until the online catalogue): the
	# list and whichever of its pictures are in the tree (not in git).
	mkdir -p $(TARGET_DIR)/usr/share/matte/featured
	$(INSTALL) -m 0644 $(@D)/assets/featured/featured.toml $(TARGET_DIR)/usr/share/matte/featured/
	for f in $(@D)/assets/featured/*.webp; do \
		[ -e "$$f" ] && $(INSTALL) -m 0644 "$$f" $(TARGET_DIR)/usr/share/matte/featured/ || true; \
	done
endef

$(eval $(generic-package))
