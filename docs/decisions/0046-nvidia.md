# 0046: An NVIDIA board, with NVIDIA's open kernel modules and its libraries

**Decision.** Matte has an `nvidia` board: PCs with an NVIDIA graphics
card, Turing (GTX 16xx, RTX 20xx) and newer, on an Intel or AMD CPU. Its
image carries NVIDIA's driver 620.85.02: the open kernel modules, built
from source against the board's kernel and loaded by matte-init; the GSP
firmware; and NVIDIA's closed userspace libraries, unmodified. The UI is
drawn by NVIDIA's OpenGL ES (through libglvnd); video is decoded by NVDEC
through nvidia-vaapi-driver, so the player's VA-API path works as on the
other PCs.

## The choices

- **Ship NVIDIA's libraries in the image**, published release images
  included. NVIDIA's Driver License Agreement (`LICENSE` in the driver
  package, section 1.1 d) allows distributing the software for use with an
  OSI-licensed kernel such as Linux, provided that (i) its binary files
  aren't modified and (ii) the Agreement goes to each recipient. So the
  board's defconfig keeps the libraries out of Buildroot's stripping
  (`BR2_STRIP_EXCLUDE_FILES`), they are installed byte for byte, and the
  Agreement is in the image (`/usr/share/licenses/nvidia-gpu/LICENSE`); a
  release of the image should carry it next to the download too. Its 2.1
  limits the firmware to NVIDIA's own hardware, which is the only place it
  loads. The `.run` itself isn't put in legal-info. The kernel modules are MIT or
  GPL-2.0 (NVIDIA's open-gpu-kernel-modules), built here.
- **Turing and newer only.** The 620 series has only the open kernel
  modules, which need a GSP (Turing's GPU System Processor). Older cards
  aren't supported by this image; no nouveau variant.
- **libglvnd on this board only.** NVIDIA's EGL and GLES libraries are
  vendor libraries behind libglvnd's dispatch; there is no other way to
  use them. Decision 0044 said "no libglvnd": that stands for the other
  boards. Mesa is still built, for `libgbm` (NVIDIA ships only a backend
  for it, `libnvidia-allocator`, as `gbm/nvidia-drm_gbm.so`), with the
  small softpipe driver because Mesa builds no GBM without a driver; the
  shell refuses an OpenGL on the CPU, so it never draws with it.
- **nvidia-vaapi-driver for decoding**, not FFmpeg's CUDA hwaccel: frames
  stay DMA-BUFs (display planes, the shader, no copy), and nothing in the
  player is NVIDIA's own. It exports each plane as a layer of its own;
  `tav.c` puts NV12 (R8 + GR88) and P010 (R16 + GR1616) back together.
  HDR to SDR is the shell's shader's (the driver has no tone mapping).

## How it works

- **Kernel** (`board/nvidia/linux.fragment`): the only board with
  `CONFIG_MODULES`; nothing in-tree is a module. Pinned to 7.3.7 in the
  defconfig: a kernel bump waits for a driver that builds with it. The
  KMS helpers `nvidia-drm` needs are only turned on by in-tree drivers:
  DisplayLink's (`DRM_UDL`) does, and binds to nothing else. simpledrm
  would too, but it keeps the firmware's framebuffer as a second card:
  `nvidia-drm` only takes it over with fbdev, which no board's kernel has.
- **Package** `nvidia-gpu`: the `.run` is unpacked as data (a makeself
  archive: a script, then a zstd tar), never run. Modules: `nvidia`,
  `nvidia-modeset`, `nvidia-drm`, `nvidia-uvm` (CUDA needs it). Libraries:
  EGL, GLES 2/3, their cores and shader compiler, the GBM backend, CUDA
  and NVDEC; not X11, Wayland, Vulkan, OpenCL, CUDA's JIT compilers (115
  MB: decoding loads no CUDA code) nor the tools. About 315 MB
  uncompressed, firmware included.
- **Firmware**: the GSP's (34 MB) in `/lib/firmware/nvidia/620.85.02/`, the
  one `post-fakeroot.sh` keeps: the module asks for it after boot, and it
  is too big to build into the kernel.
- **init** (`[[module]]`, `[[node]]` in `services.d/nvidia.toml`): loads
  the modules in order with `finit_module` before the shell starts, then
  makes `/dev/nvidiactl`, `/dev/nvidia0`, `/dev/nvidia-modeset`,
  `/dev/nvidia-uvm(-tools)`: the driver registers them but makes no device
  (nvidia-modprobe or udev would; decision 0006).
- **libva** picks `nvidia_drv_video.so` for `nvidia-drm` by itself; its
  default backend ("direct") needs nothing set.

## Checked, and not

Built on a PC against the kernel 7.3.7 source, with the board's options
(modules, no amdgpu, `DRM_UDL`): all five modules build, `nvidia-drm` with
atomic modesetting. The player's VA-API code builds and its tests pass
(Intel still exports composed). The board's Buildroot build wasn't run
here, and nothing ran on an NVIDIA card. To check on one:

- the modules load and the GSP firmware is found (`init.log`, the kernel
  log), the UI on the GPU (Settings > Diagnostics: NVIDIA's renderer);
- `present_gpu` flips and page flip events (`nvidia-drm`'s `vblank`
  option is off by default), HDR metadata, VRR;
- VA-API decoding (the information panel), frames on a plane or drawn by
  the shader, HDR10 tone-mapped;
- that leaving out CUDA's JIT compilers is right (decoding at 4K, 10-bit).

`just efi-test nvidia` can't check the display: QEMU has no NVIDIA GPU.
