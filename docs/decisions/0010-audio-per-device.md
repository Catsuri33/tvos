# 0010: Audio settings belong to the output device

**Decision.** Settings has separate Display and Sound categories, and every
audio setting is per output device: a TV or AV receiver on HDMI, a USB
headset, DAC or speaker. Each device keeps its own

- **Surround sound**: Auto (pass through the formats it decodes, decode
  the rest), Decode to PCM (multichannel PCM, never a bitstream), Stereo;
- **passthrough formats**: each format the device advertises (and
  `policy/audio-formats.toml` allows) can be turned off for that device;
- **audio delay** (lip sync), -100 to +300 ms.

Plug the headset in and its settings apply; unplug it and the TV's are
back. Devices are remembered while unplugged (listed as "Not connected",
still editable) until "Forget this device".

**Identity.** A device is keyed by who it is, not where it is plugged:
`hdmi:<EDID manufacturer+product>:<name>` from the ELD, and
`usb:<vendor:product>:<name>` for USB audio. Moving the receiver to
another HDMI port keeps its settings. Two identical devices plugged in at
once get `#2`; two identical headsets used one at a time share settings.

**Which device plays.** Settings > Sound > Audio output: Auto (the device
plugged in last; at boot a USB device counts as plugged in after HDMI) or a
specific device, used whenever it is connected. The shell says "Sound on
<device>" when it changes.

**Who applies it.** audiod reads the settings file on each scan (every 2 s)
and reports per output what will actually happen: `passthrough` (formats
sent as bitstreams with this device's settings), `max_pcm_channels`,
`delay_ms`, next to what the device supports. The player asks audiod and
follows it; `tvos_alsa::decide` makes the per-stream choice from the same
settings (tested). The shell only edits settings and remembers devices.

**Migration.** Files with the former global `surround` and
`audio_delay_ms` still load; the old surround mode becomes the default for
devices seen from then on, and neither key is written again.

**Not done.** The player has no decoder yet, so the per-device decision is
computed and reported but no sound is produced. Analog outputs (laptop
headphone jacks: their codecs aren't built in) and Bluetooth are not
outputs yet.
