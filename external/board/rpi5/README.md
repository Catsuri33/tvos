# Raspberry Pi 5 (not built yet)

Same userspace; different kernel and boot:

* Kernel: the Raspberry Pi fork (`raspberrypi/linux`), RP1 I/O drivers,
  `vc4` + `v3d` for display, `rpi-hevc-dec` for HEVC, `cec` through vc4's
  HDMI ports (`/dev/cec0`, `/dev/cec1`), `snd-soc-hdmi-codec`.
* Firmware: `config.txt` with `disable_splash=1` and `hdmi_enable_4kp60=1`,
  kernel command line in `cmdline.txt`.
* Write `linux.fragment` here and generate `linux.config` with
  `tools/kernel-config.sh rpi5 <kernel-src> arm64`.
