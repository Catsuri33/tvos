# 0017: Video decoded on the GPU goes on a display plane

**Decision.** A frame the GPU decoded (VA-API) is never copied: the
decoder's surface goes to the screen on a KMS plane, which scales it and
converts it from YCbCr to RGB, with the UI on a plane above it. One atomic
commit per refresh changes both. Frames converted by the CPU (decision
0003) remain for everything that can't go on a plane.

**Why.** A 4K HDR10 frame costs about 30 ms of the CPU to reach the screen
the other way (measured on Meteor Lake: 18 ms just to copy the P010 frame
out of GPU memory, uncached; swscale to 10-bit RGB on top; then the shell
copies it again under the UI), and converting on the GPU first is slower
still (85 ms: reading RGB back costs more). Decoding alone takes 4 ms of
the GPU. Over 8 s of 4K HDR10, the player used 9.6 s of CPU converting
frames, 0.4 s on planes.

**How.**

- *Player.* Each decoder surface is exported once as a DMA-BUF
  (`vaExportSurfaceHandle`, composed layers: P010 or NV12, with its
  modifier), listed in the frame ring's surface table. A slot of a plane
  ring (`tvos_media::video::Kind::Planes`) holds no pixels: the surface's
  index, the picture's rectangle in it, where it goes on the screen
  (letterboxed), its YCbCr matrix and range. The player keeps the frame
  referenced until the slot is free again, so the decoder never writes
  into a surface the screen shows; the pool has room for that
  (`extra_hw_frames`).
- *Hand-off.* The shell takes the DMA-BUFs from the player's process with
  `pidfd_getfd`; the player names the shell (its socket's peer) as allowed
  to, for kernels with Yama. Each becomes a framebuffer once.
- *Shell.* At start it asks for atomic modesetting and looks for the
  primary plane taking YCbCr and an overlay plane above it taking
  ARGB8888. While a plane ring plays, the frame due goes on the primary
  plane (`COLOR_ENCODING`, `COLOR_RANGE` from the frame), the UI on the
  overlay: premultiplied ARGB8888, in the TV's HDR signal while in HDR,
  redrawn only on the rows that changed, the plane off when the UI shows
  nothing. A frame stays the screen's until the flip past it.
- *Safety.* Each new kind of picture (format, size, place) is tried with a
  test-only commit first. If the display refuses it (a scaler limit, a
  format), or anything else fails, the shell says so and the player makes
  frames on the CPU for the rest of the title. Worst case, playback is as
  before.

**Which path.** Planes when the shell offers them (a real GPU, the atomic
API, the two planes) and the frame was decoded on the GPU, no subtitles
are drawn into it, and it needs no tone mapping (SDR video, or HDR video in
the TV's own HDR signal). Otherwise the CPU, and the information panel
says why ("subtitles are drawn into the picture", "HDR tone-mapped for an
SDR screen", "decoded in software", or what the display refused).

**Not done yet.** Subtitles over plane frames (they belong on the UI
plane, drawn by the shell). HDR tone mapping for SDR TVs on the GPU. The
QEMU board has neither VA-API nor planes and stays on the CPU path.
