# NVIDIA board

For PCs with an NVIDIA graphics card, Turing (GTX 16xx, RTX 20xx) and
newer, on an Intel or AMD CPU ([decision 0046](../../../docs/decisions/0046-nvidia.md)).
Booted straight from UEFI; no bootloader. Older NVIDIA cards (Pascal and
before) aren't supported: the driver's kernel modules need Turing's GSP.

```sh
just image nvidia                # output/nvidia/images/disk.img
just flash nvidia /dev/sdX       # write it to a USB stick (asks to confirm)
```

`just efi-test nvidia` boots it under QEMU, which has no NVIDIA GPU: the
modules don't load and the shell finds no display. It only shows the image
boots.

## NVIDIA's driver

The image carries NVIDIA's driver 620.85.02 (`external/package/nvidia-gpu`):

- the open kernel modules (MIT or GPL-2.0), built against the board's
  kernel, which is pinned (7.3.7) and is the only one with loadable
  modules. matte-init loads them before the shell and makes their device
  files (`etc/matte/services.d/nvidia.toml` in the overlay);
- the GSP firmware, in `/lib/firmware/nvidia/620.85.02/`;
- NVIDIA's libraries for EGL and OpenGL ES (through libglvnd), the GBM
  backend, CUDA and NVDEC, unmodified.

**Licence.** NVIDIA's Driver License Agreement (section 1.1 d) allows
distributing these files with Linux if their binaries aren't modified and
the Agreement goes to each recipient. Buildroot doesn't strip them
(`BR2_STRIP_EXCLUDE_FILES` in the defconfig), the Agreement is in the image
(`/usr/share/licenses/nvidia-gpu/LICENSE`), and the release puts it next to
the image (`matte-<tag>-nvidia-NVIDIA-LICENSE.txt`). Section 2.1 limits the
firmware to NVIDIA's hardware, the only place it loads.

Updating the driver: `NVIDIA_GPU_VERSION` (and the egl-gbm version) in the
package, the hash, the firmware path in `post-fakeroot.sh`'s comment, and a
kernel the new driver builds against.

## What works, and what to check

| | |
| --- | --- |
| Display | `nvidia-drm` (atomic KMS): resolution, refresh rate, HDR metadata, VRR as on the other PCs. Not yet seen on hardware. |
| UI | Drawn by the GPU through NVIDIA's OpenGL ES; the CPU draws if it can't. |
| Video decoding | On the GPU (NVDEC through nvidia-vaapi-driver): H.264, HEVC, VP8, MPEG-2, VC-1, and AV1 from Ampere (RTX 30xx) on. Frames go on a display plane or are drawn by the GPU. On the CPU: VP9 (the driver's VP9 needs GStreamer's codec parsers, which the image doesn't build) and AV1 on Turing (its NVDEC has none). Not yet seen on hardware. |
| Audio | HDMI through the card's HD-Audio controller. |
| Wi-Fi, Bluetooth | Intel AX200/AX201/AX210/AX211, as the `intel` board. |

On a first boot with an NVIDIA card, check (development image: logs on the
data partition):

- `init.log`: the four modules load; the kernel log: the GSP firmware loads;
- Settings > Diagnostics: the UI drawn by NVIDIA's GPU;
- a 4K HDR10 film: the information panel shows VA-API decoding, the plane
  or the GPU in use, HDR on the TV; on an SDR TV, tone-mapped;
- frame times and page flips (`nvidia-drm`'s `vblank` option is off by
  default), VRR.
