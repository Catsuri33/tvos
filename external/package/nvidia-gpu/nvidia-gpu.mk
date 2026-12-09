################################################################################
#
# nvidia-gpu
#
# NVIDIA's driver for Turing and newer (decision 0046), from its .run
# package: the open kernel modules (kernel-open/, the only ones the 620
# series has), the GSP firmware the modules load, and the libraries the box
# uses, installed as NVIDIA ships them. NVIDIA's licence (section 1.1 d)
# allows them to be redistributed with Linux if their binaries aren't
# modified (the board's defconfig keeps them out of Buildroot's stripping,
# BR2_STRIP_EXCLUDE_FILES) and the licence goes with them (installed in
# /usr/share/licenses/nvidia-gpu).
#
################################################################################

NVIDIA_GPU_VERSION = 620.85.02
NVIDIA_GPU_SITE = https://download.nvidia.com/XFree86/Linux-x86_64/$(NVIDIA_GPU_VERSION)
NVIDIA_GPU_SOURCE = NVIDIA-Linux-x86_64-$(NVIDIA_GPU_VERSION)-no-compat32.run
NVIDIA_GPU_LICENSE = NVIDIA Software License (libraries, firmware), MIT or GPL-2.0 (kernel modules)
NVIDIA_GPU_LICENSE_FILES = LICENSE
# The .run itself isn't put in legal-info (its licence says how it may be
# passed on; the image carries the files it needs, unmodified).
NVIDIA_GPU_REDISTRIBUTE = NO
NVIDIA_GPU_EXTRACT_DEPENDENCIES = host-zstd
# libglvnd: the EGL and GLES dispatch NVIDIA's vendor libraries plug into;
# Mesa: libgbm, which loads NVIDIA's GBM backend.
NVIDIA_GPU_DEPENDENCIES = libglvnd libdrm mesa3d

# The .run is a makeself archive: a shell script, then a zstd tar from the
# line its `skip=` names. Unpacked as data, not run.
define NVIDIA_GPU_EXTRACT_CMDS
	skip=$$(sed -n '1,20s/^skip=//p' $(NVIDIA_GPU_DL_DIR)/$(NVIDIA_GPU_SOURCE)); \
	tail -n +$$skip $(NVIDIA_GPU_DL_DIR)/$(NVIDIA_GPU_SOURCE) | \
		$(HOST_DIR)/bin/zstd -dc | $(TAR) -x -C $(@D)
endef

# The kernel modules, from source (kernel-open/: MIT or GPL-2.0). NVIDIA's
# Kbuild reads these instead of the usual kernel build variables. Buildroot
# runs Kbuild directly, not kernel-open/Makefile, so what that Makefile
# passes is given here: NV_SPECTRE_V2 its default, 0 (an empty value
# doesn't compile, nv-retpoline.h tests it with #if).
NVIDIA_GPU_MODULES = nvidia nvidia-modeset nvidia-drm nvidia-uvm
NVIDIA_GPU_MODULE_SUBDIRS = kernel-open
NVIDIA_GPU_MODULE_MAKE_OPTS = \
	IGNORE_CC_MISMATCH=1 \
	NV_SPECTRE_V2=0 \
	NV_KERNEL_SOURCES="$(LINUX_DIR)" \
	NV_KERNEL_OUTPUT="$(LINUX_DIR)" \
	NV_KERNEL_MODULES="$(NVIDIA_GPU_MODULES)"

# What the box uses, and nothing else: EGL and OpenGL ES 2/3 (the vendor
# libraries libglvnd dispatches to, and their cores: gpucomp is the shader
# compiler), the GBM backend (egl-gbm for EGL, the allocator for libgbm),
# CUDA and NVDEC (nvidia-vaapi-driver decodes with them). CUDA's JIT
# compilers (ptxjitcompiler, nvvm: 115 MB) aren't: VA-API decoding loads
# no CUDA code, only its video processing would.
NVIDIA_GPU_EGL_GBM_VERSION = 1.1.3
NVIDIA_GPU_LIBS = \
	libEGL_nvidia.so.$(NVIDIA_GPU_VERSION) \
	libGLESv2_nvidia.so.$(NVIDIA_GPU_VERSION) \
	libnvidia-eglcore.so.$(NVIDIA_GPU_VERSION) \
	libnvidia-glsi.so.$(NVIDIA_GPU_VERSION) \
	libnvidia-gpucomp.so.$(NVIDIA_GPU_VERSION) \
	libnvidia-tls.so.$(NVIDIA_GPU_VERSION) \
	libnvidia-egl-gbm.so.$(NVIDIA_GPU_EGL_GBM_VERSION) \
	libnvidia-allocator.so.$(NVIDIA_GPU_VERSION) \
	libcuda.so.$(NVIDIA_GPU_VERSION) \
	libnvcuvid.so.$(NVIDIA_GPU_VERSION)

# A library as it is, with the links to its soname and its plain .so.
define NVIDIA_GPU_INSTALL_LIB
	$(INSTALL) -D -m 0644 $(@D)/$(1) $(TARGET_DIR)/usr/lib/$(1)
	soname="$$($(TARGET_READELF) -d $(@D)/$(1) | sed -n 's/.*(SONAME).*\[\(.*\)\]/\1/p')"; \
	if [ -n "$$soname" ] && [ "$$soname" != "$(1)" ]; then \
		ln -sf $(1) $(TARGET_DIR)/usr/lib/$$soname; \
	fi
	ln -sf $(1) $(TARGET_DIR)/usr/lib/$(firstword $(subst .so,$(space),$(1))).so
endef

define NVIDIA_GPU_INSTALL_TARGET_CMDS
	$(foreach lib,$(NVIDIA_GPU_LIBS),$(call NVIDIA_GPU_INSTALL_LIB,$(lib))$(sep))
	# libglvnd finds the EGL vendor library here.
	$(INSTALL) -D -m 0644 $(@D)/10_nvidia.json \
		$(TARGET_DIR)/usr/share/glvnd/egl_vendor.d/10_nvidia.json
	# NVIDIA's EGL finds its GBM platform here.
	$(INSTALL) -D -m 0644 $(@D)/15_nvidia_gbm.json \
		$(TARGET_DIR)/usr/share/egl/egl_external_platform.d/15_nvidia_gbm.json
	# libgbm loads the backend named after the kernel driver (nvidia-drm).
	mkdir -p $(TARGET_DIR)/usr/lib/gbm
	ln -sf ../libnvidia-allocator.so.1 $(TARGET_DIR)/usr/lib/gbm/nvidia-drm_gbm.so
	# The GPU System Processor's firmware, loaded by the nvidia module from
	# /lib/firmware/nvidia/<version>/ (kept in the image: post-fakeroot.sh).
	$(INSTALL) -D -m 0644 $(@D)/firmware/gsp_tu10x.bin \
		$(TARGET_DIR)/lib/firmware/nvidia/$(NVIDIA_GPU_VERSION)/gsp_tu10x.bin
	$(INSTALL) -D -m 0644 $(@D)/firmware/gsp_ga10x.bin \
		$(TARGET_DIR)/lib/firmware/nvidia/$(NVIDIA_GPU_VERSION)/gsp_ga10x.bin
	# The licence goes to everyone who gets the libraries (its 1.1 d).
	$(INSTALL) -D -m 0644 $(@D)/LICENSE \
		$(TARGET_DIR)/usr/share/licenses/nvidia-gpu/LICENSE
endef

$(eval $(kernel-module))
$(eval $(generic-package))
