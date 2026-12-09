# 0021: Bluetooth codecs and profiles

**Decision.** bluez-alsa is built with every A2DP codec it can have here,
and `policy/bluetooth.toml` decides which ones run, the order Auto prefers
them in, LDAC's bit rate, and the profiles offered. Each device can then
choose its codec (Settings > Sound > the device > Codec) and switch off the
profiles it offers (Settings > Remotes & devices > the device > Profiles).

**Codecs.** Built: SBC (always on: every A2DP device takes it), AAC
(fdk-aac), aptX and aptX HD (libopenaptx), LDAC (libldac, our package:
`external/package/libldac`, from ldacBT's release, Apache-2.0), FastStream
(no library), Opus. Buildroot's bluez-alsa package has no switch for
LDAC, FastStream or LC3-SWB; `external/external.mk` adds them and orders
bluez-alsa's configure after the libraries. fdk-aac's license isn't
GPL-compatible; it only links into bluealsa (MIT), never into Matte code.

The default order is LDAC, aptX HD, aptX, AAC, SBC, then FastStream (low
latency at about SBC's quality: only by choice, Auto never picks it). Opus
is built but off: few headphones take it.

**Choosing.** audiod reads each Bluetooth output's codecs (bluez-alsa's
`GetCodecs`: what the device and the box both take), lists them in the
policy's order, and asks for the device's Codec setting, or Auto's pick,
with `SelectCodec`. It asks once per device and codec: a device that
refuses keeps what it has, and isn't asked again until the setting changes
or it reconnects. A change stops the sound for a moment (bluez-alsa ends
the stream); the player opens it again in the new format.

**LDAC's rate is for the box, not per device.** bluez-alsa sets it for
every LDAC stream at start (`--ldac-quality`, `--ldac-abr`), so it is
`ldac_quality` in the policy: adaptive (the default: 990 kbps, lower when
the link can't keep up), high, standard or mobile.

**Starting bluealsa.** init runs `matte-btd --exec-bluealsa`, which reads
the policy and becomes bluealsa with its flags: init still supervises
bluealsa itself. Arguments after it go to bluealsa as they are (the QEMU
testbed's speaker gives its own profile, and gets the box's codecs).

**Profiles.** `a2dp-source` (the box plays to headphones) is required.
`hfp-ag` is on
for the battery level of headphones (decision 0036); it also offers their
microphone (CVSD; LC3-SWB with liblc3 for wideband), which nothing on the box
uses yet. Off by default:
- `a2dp-sink`: a phone plays to the box. audiod runs `bluealsa-aplay`
  toward the active output, and starts it again when the output changes.
  The output is opened only while the phone plays; while a video plays on
  the same output it is busy, and the phone isn't heard (no mixing).
- `hsp-ag`: the same for older headsets.

Per device, a page lists the profiles the device offers (from its UUIDs):
Audio (A2DP), Calls & microphone (HFP/HSP), Remote control (AVRCP). One
switched off (`bt_profiles_off`) is disconnected by btd each time the
device connects (BlueZ connects everything a device offers), and
connected again when switched back on.

**Volume.** Bluetooth keeps decision 0015: the volume keys scale the sound
in the player, and bluez-alsa stays in soft-volume mode at full level. The
headphones' own buttons still set the headphones' own volume. AVRCP
absolute volume (`--a2dp-volume`) would send the keys to the headphones
instead, with full resolution; it isn't taken because many headphones lack
it (two behaviours for one key), and the level would then live in the
headphones as well as in the settings.

**Diagnostics** shows the codec in use (with its rate, channels and sample
size) and the codecs the device offered. bluez-alsa doesn't report the bit
rate.

**Not done.** LE Audio (LC3 over BAP/CIS: bluez-alsa 4.3.1 has none),
mSBC for calls (spandsp brings libtiff and libjpeg for it), a per-device
LDAC rate.
