################################################################################
#
# nvidia-vaapi-driver
#
# libva picks it for nvidia-drm by itself (libva maps the kernel driver to
# "nvidia"); its default backend, "direct", talks to the kernel driver.
#
################################################################################

NVIDIA_VAAPI_DRIVER_VERSION = 0.0.18
NVIDIA_VAAPI_DRIVER_SITE = $(call github,elFarto,nvidia-vaapi-driver,v$(NVIDIA_VAAPI_DRIVER_VERSION))
NVIDIA_VAAPI_DRIVER_LICENSE = MIT
NVIDIA_VAAPI_DRIVER_LICENSE_FILES = COPYING
# VP9 needs GStreamer's codec parsers: not built, VP9 decodes on the CPU.
NVIDIA_VAAPI_DRIVER_DEPENDENCIES = libva libdrm libglvnd nv-codec-headers

$(eval $(meson-package))
